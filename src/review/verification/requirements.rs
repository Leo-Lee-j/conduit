//! Requirements visible when the user requests a run, not a claim of test coverage.
use crate::{
    domain::{Provider, SessionRecord},
    review::evidence::{self, Requirement, Source},
    workflow::WorkItem,
};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path};

// A task can have a 32 KiB goal plus fifty 1 KiB criteria. Keep the
// separate, smaller review transport budget; it omits oversized runs whole.
pub(crate) const MAX_BYTES: usize = 128 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: u64,
    pub created_at: u64,
    pub provider: Provider,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Task {
    pub identity: Requirement,
    pub goal: String,
    pub branch: Option<String>,
    pub criteria: Vec<(u64, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requirements {
    pub session: Option<Session>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    pub tasks: Vec<Task>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Unknown,
    DifferentSource,
    Empty,
    Changed,
    Matches,
}

impl Requirements {
    /// Bind to the user request without persisting another copy of its text.
    pub fn turn_key(session: &SessionRecord) -> Option<String> {
        if !session.transcript.loaded {
            return None;
        }
        let (index, item) = session
            .messages
            .iter()
            .enumerate()
            .rev()
            .find(|(_, item)| item.kind == crate::domain::ItemKind::User)?;
        if item.key.is_empty() || item.key.len() > 512 {
            return None;
        }
        Some(super::digest(
            &serde_json::to_vec(&(
                session.id,
                session.created_at,
                session.provider,
                index,
                &item.key,
                item.created_at,
                crate::review::fingerprint(&item.text),
            ))
            .ok()?,
        ))
    }

    pub fn capture(
        workspace: &Path,
        source: Option<&SessionRecord>,
        tasks: &[WorkItem],
    ) -> Result<Self, String> {
        if source.is_some_and(|s| s.archived) {
            return Err(super::label("review.controlled_requirements_changed"));
        }
        // Task membership uses the same scope as a review. A missing session
        // does not silently expand this to all tasks in the workspace.
        let scope = source.map(|s| Source {
            session: s.id,
            created_at: s.created_at,
            provider: s.provider,
            native_id: None,
            boundary: None,
        });
        let linked = evidence::linked(workspace, scope.as_ref(), tasks);
        let bytes = linked.iter().fold(0usize, |total, task| {
            task.criteria.iter().fold(
                total
                    .saturating_add(task.goal.len())
                    .saturating_add(task.branch.as_ref().map_or(0, String::len)),
                |total, criterion| total.saturating_add(criterion.text.len()),
            )
        });
        if bytes > MAX_BYTES {
            return Err(super::label("review.controlled_requirements_limit"));
        }
        let identities = evidence::requirements(&linked);
        let captured = Self {
            turn: source.and_then(Self::turn_key),
            session: source.map(|s| Session {
                id: s.id,
                created_at: s.created_at,
                provider: s.provider,
            }),
            tasks: linked
                .into_iter()
                .zip(identities)
                .map(|(task, identity)| Task {
                    identity,
                    goal: task.goal.clone(),
                    branch: task.branch.clone(),
                    criteria: task
                        .criteria
                        .iter()
                        .map(|c| (c.id, c.text.clone()))
                        .collect(),
                })
                .collect(),
        };
        captured.validate()?;
        Ok(captured)
    }

    pub fn validate(&self) -> Result<(), String> {
        if !serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= MAX_BYTES) {
            return Err(super::label("review.controlled_requirements_limit"));
        }
        let mut seen = HashSet::new();
        if (self.session.is_none() && !self.tasks.is_empty())
            || self.tasks.iter().any(|task| {
                // Keep the fingerprint format used by evidence::requirements.
                let content = serde_json::json!({"goal":task.goal, "branch":task.branch,
                    "criteria":task.criteria});
                !seen.insert(task.identity.task)
                    || crate::review::fingerprint(&content.to_string()) != task.identity.fingerprint
            })
        {
            return Err(super::label("review.controlled_requirements_unknown"));
        }
        Ok(())
    }

    pub fn status(&self, source: Option<&Source>, requirements: &[Requirement]) -> Status {
        if self.validate().is_err() {
            return Status::Unknown;
        }
        let (Some(before), Some(source)) = (&self.session, source) else {
            return Status::Unknown;
        };
        if before.id != source.session
            || before.created_at != source.created_at
            || before.provider != source.provider
        {
            return Status::DifferentSource;
        }
        if self.tasks.len() != requirements.len()
            || self
                .tasks
                .iter()
                .zip(requirements)
                .any(|(a, b)| &a.identity != b)
        {
            return Status::Changed;
        }
        if self.tasks.is_empty() {
            Status::Empty
        } else {
            Status::Matches
        }
    }

    pub fn details(&self) -> String {
        let mut text = super::label("review.controlled_requirements_title");
        if let Some(session) = &self.session {
            text.push_str(&conduit::i18n::format(
                "review.controlled_requirements_session",
                &[("id", session.id.to_string())],
            ));
        } else {
            text.push_str(&format!("\n{}", Status::Unknown.label()));
        }
        if self.session.is_some() && self.tasks.is_empty() {
            text.push_str(&format!("\n{}", Status::Empty.label()));
        }
        for task in &self.tasks {
            text.push_str(&conduit::i18n::format(
                "review.controlled_requirements_task",
                &[
                    ("id", task.identity.task.to_string()),
                    ("revision", task.identity.revision.to_string()),
                    ("goal", task.goal.clone()),
                    (
                        "branch",
                        task.branch
                            .clone()
                            .unwrap_or_else(|| super::label("review.controlled_unknown_value")),
                    ),
                ],
            ));
            for (_, criterion) in &task.criteria {
                text.push_str(&format!("\n• {criterion}"));
            }
        }
        text.push_str(&format!(
            "\n{}",
            super::label("review.controlled_requirements_hint")
        ));
        text
    }
}

impl Status {
    pub fn label(self) -> String {
        super::label(match self {
            Self::Unknown => "review.controlled_requirements_unknown",
            Self::DifferentSource => "review.controlled_requirements_source",
            Self::Empty => "review.controlled_requirements_empty",
            Self::Changed => "review.controlled_requirements_differ",
            Self::Matches => "review.controlled_requirements_match",
        })
    }
}

#[cfg(test)]
mod tests;
