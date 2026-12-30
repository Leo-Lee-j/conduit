//! Evidence describes the scope of a review, never whether its conclusions are correct.
use super::{Target, fingerprint};
use crate::{
    domain::{ItemKind, Provider, SessionRecord},
    git,
    workflow::WorkItem,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::atomic::AtomicBool};

const MAX_BINDING_BYTES: usize = 16 * 1024;
const MAX_HISTORY_BYTES: usize = 1024 * 1024;

mod prepared;
pub use prepared::PreparedCheck;

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum CodeQuery {
    // Older reports retain WorkingTree and their original full-context fingerprints.
    Automatic,
    WorkingTree {
        scope: git::FileDiffScope,
    },
    Comparison {
        request: git::ComparisonRequest,
        file: git::ChangedFile,
    },
    Commit {
        request: git::CommitDiffRequest,
        file: git::ChangedFile,
    },
}

impl CodeQuery {
    pub fn read(&self, target: &Target, cancel: &AtomicBool) -> Result<String, String> {
        let result = match self {
            Self::Automatic if target.source == "working-tree:All" => {
                git::automatic_review_diff(&target.workspace, &target.path, cancel)
            }
            Self::WorkingTree { scope } if target.source == format!("working-tree:{scope:?}") => {
                git::review_file_diff(&target.workspace, &target.path, *scope, cancel)
            }
            Self::Comparison { request, file }
                if file.path == target.path
                    && target.source
                        == format!(
                            "comparison:{:?}:{}:{}",
                            request.kind,
                            request.selected.oid,
                            request.expected.head.as_deref().unwrap_or("empty")
                        ) =>
            {
                // Status may have changed from untracked to tracked since capture.
                let comparison = git::load_comparison(&target.workspace, request.clone(), cancel)
                    .map_err(|error| error.to_string())?;
                if let Some(current) = comparison.files.iter().find(|f| f.path == target.path) {
                    git::load_comparison_diff(&target.workspace, request, current, cancel)
                } else {
                    Ok(git::FileDiff {
                        patch: String::new(),
                        notes: comparison.notes,
                    })
                }
            }
            Self::Commit { request, file }
                if file.path == target.path
                    && target.source
                        == format!(
                            "commit:{}:{}",
                            request.parent.as_deref().unwrap_or("empty"),
                            request.oid
                        ) =>
            {
                git::load_commit_diff(&target.workspace, request, file, cancel)
            }
            _ => return Err(conduit::i18n::text("review.evidence_unavailable")),
        };
        let diff = result.map_err(|error| error.to_string())?;
        // A truncated/partial view cannot establish that the captured file is unchanged.
        if !diff.notes.is_empty() {
            return Err(conduit::i18n::text("review.evidence_unavailable"));
        }
        Ok(fingerprint(&diff.patch))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Boundary {
    pub through: usize,
    pub last_message: Option<String>,
    /// The local user message identifies a turn without inventing a native turn ID.
    pub user_message: Option<String>,
    pub history: String,
    pub native_turn: Option<crate::branching::ForkRequest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub session: u64,
    pub created_at: u64,
    pub provider: Provider,
    pub native_id: Option<String>,
    pub boundary: Option<Boundary>,
}

impl Source {
    fn capture(session: &SessionRecord) -> Self {
        let mut boundary = boundary(session);
        if let Some(boundary) = &mut boundary {
            boundary.native_turn =
                crate::branching::verified_point_at(session, session.messages.len())
                    .ok()
                    .map(|point| point.request.clone());
        }
        Self {
            session: session.id,
            created_at: session.created_at,
            provider: session.provider,
            native_id: session.native_id.clone(),
            boundary,
        }
    }
}

fn boundary(session: &SessionRecord) -> Option<Boundary> {
    if !session.transcript.loaded {
        return None;
    }
    let mut hash = Sha256::new();
    let mut bytes = 0usize;
    for message in &session.messages {
        // Bind visible conversation text only; do not copy or hash reasoning/tool payloads.
        let kind = match message.kind {
            ItemKind::User => "user",
            ItemKind::Assistant => "assistant",
            _ => continue,
        };
        for value in [kind, &message.key, &message.text] {
            bytes = bytes.checked_add(value.len())?;
            if bytes > MAX_HISTORY_BYTES {
                return None;
            }
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value.as_bytes());
        }
    }
    Some(Boundary {
        through: session.messages.len(),
        last_message: session.messages.last().map(|m| m.key.clone()),
        user_message: session
            .messages
            .iter()
            .rev()
            .find(|m| m.kind == ItemKind::User)
            .map(|m| m.key.clone()),
        history: format!("{:x}", hash.finalize()),
        native_turn: None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requirement {
    pub task: u64,
    pub created_at: u64,
    pub revision: u64,
    pub fingerprint: String,
}

pub(super) fn linked<'a>(
    workspace: &Path,
    source: Option<&Source>,
    tasks: &'a [WorkItem],
) -> Vec<&'a WorkItem> {
    let Some(source) = source else {
        return vec![];
    };
    let mut tasks: Vec<_> = tasks
        .iter()
        .filter(|task| {
            task.workspace == workspace && !task.archived && task.sessions.contains(&source.session)
        })
        .collect();
    tasks.sort_by_key(|task| task.id);
    tasks
}

pub(super) fn requirements(tasks: &[&WorkItem]) -> Vec<Requirement> {
    tasks
        .iter()
        .map(|task| {
            // Acceptance checkmarks and workflow status do not change the requirements.
            let content = serde_json::json!({"goal":task.goal, "branch":task.branch,
            "criteria":task.criteria.iter().map(|c| (c.id, &c.text)).collect::<Vec<_>>()});
            Requirement {
                task: task.id,
                created_at: task.created_at,
                revision: task.acceptance_revision,
                fingerprint: fingerprint(&content.to_string()),
            }
        })
        .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Binding {
    pub target: Target,
    pub patch: String,
    pub captured_at: u64,
    pub source: Option<Source>,
    pub requirements: Vec<Requirement>,
    pub query: Option<CodeQuery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<super::execution::Commands>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controlled: Option<super::verification::evidence::Runs>,
    /// Immutable observation made before sealing this review's model draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepared: Option<PreparedCheck>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Evidence {
    pub binding: Binding,
    pub fingerprint: String,
}

impl Evidence {
    pub fn capture(
        target: Target,
        patch: String,
        source: Option<&SessionRecord>,
        tasks: &[WorkItem],
        query: Option<CodeQuery>,
        captured_at: u64,
        verifications: &super::verification::Ledger,
    ) -> Result<(Self, String), String> {
        let commands = source.map(super::execution::Commands::capture);
        let source = source.map(Source::capture);
        let tasks = linked(&target.workspace, source.as_ref(), tasks);
        let bytes: usize = tasks
            .iter()
            .map(|t| t.goal.len() + t.criteria.iter().map(|c| c.text.len()).sum::<usize>())
            .sum();
        if bytes > super::MAX_FEEDBACK_BYTES {
            return Err(conduit::i18n::text("review.evidence_limit"));
        }
        let binding = Binding {
            controlled: super::verification::evidence::Runs::capture(
                verifications,
                &target.workspace,
            ),
            target,
            patch,
            captured_at,
            source,
            requirements: requirements(&tasks),
            query,
            commands,
            prepared: None,
        };
        let evidence = Self::seal(binding)?;
        let context = evidence.context(&tasks)?;
        Ok((evidence, context))
    }

    fn seal(binding: Binding) -> Result<Self, String> {
        let encoded = serde_json::to_string(&binding).map_err(|error| error.to_string())?;
        if encoded.len() > MAX_BINDING_BYTES {
            return Err(conduit::i18n::text("review.evidence_limit"));
        }
        Ok(Self {
            binding,
            fingerprint: fingerprint(&encoded),
        })
    }

    fn context(&self, tasks: &[&WorkItem]) -> Result<String, String> {
        let requirements = serde_json::to_string_pretty(&tasks.iter().map(|task| serde_json::json!({
            "task":task.id, "revision":task.acceptance_revision, "goal":task.goal,
            "branch":task.branch, "criteria":task.criteria.iter().map(|c| &c.text).collect::<Vec<_>>()
        })).collect::<Vec<_>>()).map_err(|error| error.to_string())?;
        let quote = |text: &str| {
            text.lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>()
        };
        let mut context = conduit::i18n::format(
            "review.evidence_context",
            &[
                (
                    "binding",
                    quote(&serde_json::to_string_pretty(self).map_err(|error| error.to_string())?),
                ),
                ("requirements", quote(&requirements)),
            ],
        );
        if self.binding.commands.is_some() {
            context.push_str("\n\n");
            context.push_str(&conduit::i18n::text("review.commands_hint"));
        }
        if let Some(runs) = &self.binding.controlled {
            context.push_str("\n\n");
            context.push_str(&conduit::i18n::text("review.controlled_binding_hint"));
            for run in &runs.records {
                context.push('\n');
                context.push_str(&quote(&format!(
                    "{}: {}",
                    run.record.name,
                    run.requirements_status(&self.binding).label()
                )));
                if let Some(stage) = run
                    .record
                    .result
                    .as_ref()
                    .and_then(|result| result.failure_stage)
                {
                    context.push('\n');
                    context.push_str(&quote(&format!(
                        "{}: {}",
                        run.record.name,
                        conduit::i18n::format(
                            "review.controlled_failure_stage",
                            &[("stage", stage.label())],
                        )
                    )));
                }
            }
        }
        if let Some(summary) = self.prepared_summary() {
            context.push_str("\n\n");
            context.push_str(&quote(&summary));
            context.push_str(&conduit::i18n::text("review.prepared_hint"));
        }
        if context.len() > super::MAX_FEEDBACK_BYTES {
            return Err(conduit::i18n::text("review.evidence_limit"));
        }
        Ok(context)
    }

    pub fn valid(&self, target: &Target, patch: &str) -> bool {
        &self.binding.target == target
            && self.binding.patch == patch
            && serde_json::to_string(&self.binding).is_ok_and(|value| {
                value.len() <= MAX_BINDING_BYTES && fingerprint(&value) == self.fingerprint
            })
    }

    pub fn context_status(&self, source: Option<&SessionRecord>, tasks: &[WorkItem]) -> Freshness {
        let Some(bound) = &self.binding.source else {
            return Freshness::SourceUnknown;
        };
        let Some(source) = source else {
            return Freshness::SourceChanged;
        };
        if source.id != bound.session
            || source.created_at != bound.created_at
            || source.provider != bound.provider
            || source.native_id != bound.native_id
        {
            return Freshness::SourceChanged;
        }
        let tasks = linked(&self.binding.target.workspace, Some(bound), tasks);
        if tasks.len() != self.binding.requirements.len()
            || requirements(&tasks) != self.binding.requirements
        {
            return Freshness::RequirementsChanged;
        }
        if let Some(before) = &bound.boundary
            && source.transcript.loaded
            && (source.messages.len() != before.through
                || source.messages.last().map(|m| &m.key) != before.last_message.as_ref())
        {
            return Freshness::SourceChanged;
        }
        match (&bound.boundary, boundary(source)) {
            (Some(before), Some(now))
                if before.through == now.through
                    && before.last_message == now.last_message
                    && before.user_message == now.user_message
                    && before.history == now.history =>
            {
                if self
                    .binding
                    .commands
                    .as_ref()
                    .is_some_and(|before| before != &super::execution::Commands::capture(source))
                {
                    Freshness::CommandsChanged
                } else {
                    Freshness::Matches
                }
            }
            (Some(_), Some(_)) => Freshness::SourceChanged,
            _ => Freshness::SourceUnknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freshness {
    Legacy,
    SourceUnknown,
    SourceChanged,
    RequirementsChanged,
    CommandsChanged,
    CodeUnknown,
    CodeChanged,
    Matches,
}

impl Freshness {
    pub fn label(self) -> String {
        conduit::i18n::text(match self {
            Self::Legacy => "review.evidence_legacy",
            Self::SourceUnknown => "review.evidence_source_unknown",
            Self::SourceChanged => "review.evidence_source_changed",
            Self::RequirementsChanged => "review.evidence_requirements_changed",
            Self::CommandsChanged => "review.commands_changed",
            Self::CodeUnknown => "review.evidence_code_unknown",
            Self::CodeChanged => "review.evidence_code_changed",
            Self::Matches => "review.evidence_matches",
        })
    }
}

/// Transient observations are deliberately not restored as current after restarting the app.
#[derive(Clone, Debug, Default)]
pub struct Check {
    pub generation: u64,
    pub running: bool,
    pub result: Option<Result<String, String>>,
    pub worktree: Option<Result<git::observation::Snapshot, String>>,
    pub checked_at: u64,
}

/// Patch and whole-worktree observations share the same asynchronous ticket.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Checked {
    pub patch: Result<String, String>,
    pub worktree: Option<Result<git::observation::Snapshot, String>>,
}

#[cfg(test)]
mod tests;
