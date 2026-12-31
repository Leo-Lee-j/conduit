//! Project tasks, explicit session presets and bounded conversation handoffs.
use crate::{
    domain::{PermissionLevel, Provider, SessionRecord},
    providers::{ModelChannel, ReasoningEffort},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_CONTEXT_BYTES: usize = 128 * 1024;
const MAX_ITEMS: usize = 500;

mod handoff;
pub mod lessons;
pub mod trials;
pub use handoff::{HandoffState, handoff, recovery};

fn error(key: &'static str) -> String {
    conduit::i18n::text(key)
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum TaskStatus {
    #[default]
    Planned,
    Active,
    Review,
    Done,
}
impl TaskStatus {
    pub const ALL: [Self; 4] = [Self::Planned, Self::Active, Self::Review, Self::Done];
    pub fn label(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::Planned => "workflow.planned",
            Self::Active => "workflow.active",
            Self::Review => "workflow.review",
            Self::Done => "workflow.done",
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Criterion {
    pub text: String,
    pub done: bool,
    #[serde(default)]
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_at: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AcceptanceRevision {
    pub revision: u64,
    pub goal: String,
    pub criteria: Vec<Criterion>,
    pub sessions: Vec<u64>,
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkItem {
    pub id: u64,
    pub workspace: PathBuf,
    pub title: String,
    pub goal: String,
    pub branch: Option<String>,
    pub sessions: Vec<u64>,
    pub criteria: Vec<Criterion>,
    pub status: TaskStatus,
    pub archived: bool,
    pub created_at: u64,
    #[serde(default)]
    pub origin: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_source: Option<crate::github::checks::CheckSource>,
    #[serde(default)]
    pub acceptance_revision: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub acceptance_history: Vec<AcceptanceRevision>,
}

impl WorkItem {
    pub fn set_status(&mut self, status: TaskStatus) -> Result<(), String> {
        if status == TaskStatus::Done && self.criteria.iter().any(|c| !c.done) {
            return Err(error("workflow.criteria_incomplete"));
        }
        self.status = status;
        Ok(())
    }

    pub fn prompt(&self) -> String {
        let mut prompt = conduit::i18n::format(
            "workflow.task_prompt",
            &[
                ("title", self.title.clone()),
                ("goal", self.goal.clone()),
                ("workspace", self.workspace.display().to_string()),
            ],
        );
        for criterion in &self.criteria {
            prompt.push_str(&format!(
                "\n- [{}] {}",
                if criterion.done { "x" } else { " " },
                criterion.text
            ));
        }
        prompt
    }
}

pub const MAX_PRESET_EXTENSIONS: usize = 32;
pub const MAX_PRESET_EXTENSION_BYTES: usize = 128;
const EXTENSION_SEPARATORS: [char; 5] = [',', '，', '\n', ';', '；'];

pub fn valid_extension_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PRESET_EXTENSION_BYTES
        && !name
            .chars()
            .any(|c| c.is_control() || EXTENSION_SEPARATORS.contains(&c))
}

pub fn parse_extension_names(raw: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    raw.split(EXTENSION_SEPARATORS)
        .map(str::trim)
        .filter(|name| !name.is_empty() && seen.insert(*name))
        .take(MAX_PRESET_EXTENSIONS + 1)
        .map(str::to_owned)
        .collect()
}

fn clean_extension_names(items: Vec<String>) -> Result<Vec<String>, String> {
    let mut cleaned = Vec::new();
    for item in items {
        let name = item.trim();
        if name.is_empty() {
            continue;
        }
        if !valid_extension_name(name) {
            return Err(error("workflow.preset_extension_limit"));
        }
        if !cleaned.iter().any(|existing| existing == name) {
            if cleaned.len() == MAX_PRESET_EXTENSIONS {
                return Err(error("workflow.preset_extension_limit"));
            }
            cleaned.push(name.to_owned());
        }
    }
    Ok(cleaned)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionAvailability {
    Active,
    Disabled,
    Missing,
}

/// No credentials or native conversation IDs are copied into a reusable preset.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Preset {
    pub id: u64,
    pub workspace: PathBuf,
    pub name: String,
    pub prompt: String,
    pub provider: Provider,
    pub channel: ModelChannel,
    pub model: Option<String>,
    pub effort: ReasoningEffort,
    #[serde(default)]
    pub acp_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<String>,
    pub permission: PermissionLevel,
    pub archived: bool,
}
impl Preset {
    pub fn apply(&self, session: &mut SessionRecord) {
        session.provider = self.provider;
        session.channel = self.channel.clone();
        session.model = self.model.clone();
        session.reasoning_effort = self.effort;
        session.permission = self.permission;
        // Dynamic ACP options and composer variants belong to their original session.
        session.opencode = Default::default();
        session.opencode.variant = self.acp_variant.clone();
    }

    pub fn validate_extensions(&mut self) -> Result<(), String> {
        let skills = clean_extension_names(self.skills.clone())?;
        self.mcp_servers = clean_extension_names(self.mcp_servers.clone())?;
        self.skills = skills;
        Ok(())
    }

    pub fn has_extensions(&self) -> bool {
        !self.skills.is_empty() || !self.mcp_servers.is_empty()
    }

    pub fn composed_prompt(&self, include_mcp: bool) -> String {
        let mcp = if include_mcp {
            self.mcp_servers.as_slice()
        } else {
            &[]
        };
        if self.skills.is_empty() && mcp.is_empty() {
            return self.prompt.clone();
        }
        let mut out = self.prompt.clone();
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
        out.push_str(&conduit::i18n::text("workflow.preset_extensions_prompt"));
        if !self.skills.is_empty() {
            out.push_str("\n- Skills: ");
            out.push_str(&self.skills.join(", "));
        }
        if !mcp.is_empty() {
            out.push_str("\n- MCP: ");
            out.push_str(&mcp.join(", "));
        }
        out
    }

    pub fn inspect_extensions(
        &self,
        catalog: &crate::extensions::Catalog,
    ) -> Vec<(crate::extensions::Kind, String, ExtensionAvailability)> {
        let check = |kind: crate::extensions::Kind, name: &str| {
            let mut saw_disabled = false;
            for entry in &catalog.entries {
                if entry.kind == kind && entry.name == name {
                    if !entry.disabled {
                        return ExtensionAvailability::Active;
                    }
                    saw_disabled = true;
                }
            }
            if saw_disabled {
                ExtensionAvailability::Disabled
            } else {
                ExtensionAvailability::Missing
            }
        };
        let mut statuses = Vec::with_capacity(self.skills.len() + self.mcp_servers.len());
        for skill in &self.skills {
            statuses.push((
                crate::extensions::Kind::Skill,
                skill.clone(),
                check(crate::extensions::Kind::Skill, skill),
            ));
        }
        for server in &self.mcp_servers {
            statuses.push((
                crate::extensions::Kind::Mcp,
                server.clone(),
                check(crate::extensions::Kind::Mcp, server),
            ));
        }
        statuses
    }

    pub fn extension_warning(&self, catalog: &crate::extensions::Catalog) -> Option<String> {
        if matches!(self.provider, Provider::Gemini | Provider::Qoder) || !self.has_extensions() {
            return None;
        }
        let issues = self
            .inspect_extensions(catalog)
            .into_iter()
            .filter_map(|(kind, name, availability)| {
                let key = match (kind, availability) {
                    (_, ExtensionAvailability::Active) => return None,
                    (crate::extensions::Kind::Skill, ExtensionAvailability::Disabled) => {
                        "workflow.preset_skill_disabled"
                    }
                    (crate::extensions::Kind::Skill, ExtensionAvailability::Missing) => {
                        "workflow.preset_skill_missing"
                    }
                    (crate::extensions::Kind::Mcp, ExtensionAvailability::Disabled) => {
                        "workflow.preset_mcp_disabled"
                    }
                    (crate::extensions::Kind::Mcp, ExtensionAvailability::Missing) => {
                        "workflow.preset_mcp_missing"
                    }
                };
                Some(conduit::i18n::format(key, &[("name", name)]))
            })
            .collect::<Vec<_>>();
        (!issues.is_empty()).then(|| {
            conduit::i18n::format(
                "workflow.preset_extensions_warning",
                &[
                    ("engine", self.provider.label().to_owned()),
                    ("items", issues.join(", ")),
                ],
            )
        })
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Workflow {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trials: Vec<trials::Trial>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub review_rules: std::collections::BTreeMap<PathBuf, (Provider, u64)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lessons: Vec<lessons::Lesson>,
    pub tasks: Vec<WorkItem>,
    pub presets: Vec<Preset>,
    pub artifacts: Vec<crate::artifacts::Artifact>,
    pub environments: Vec<crate::environments::Environment>,
    pub(crate) run_configs: Vec<crate::run_configs::RunConfig>,
    next_id: u64,
}

impl Workflow {
    pub fn set_reviewer(
        &mut self,
        workspace: &Path,
        provider: Option<Provider>,
    ) -> Result<(), String> {
        if let Some(provider) = provider {
            let revision = self.allocate()?;
            self.review_rules
                .insert(workspace.to_owned(), (provider, revision));
        } else {
            self.review_rules.remove(workspace);
        }
        Ok(())
    }

    fn allocate(&mut self) -> Result<u64, String> {
        let max = self
            .tasks
            .iter()
            .map(|t| t.id)
            .chain(self.presets.iter().map(|p| p.id))
            .chain(self.artifacts.iter().map(|a| a.id))
            .chain(self.environments.iter().map(|e| e.id))
            .chain(self.run_configs.iter().map(|config| config.id))
            .chain(self.lessons.iter().map(|lesson| lesson.id))
            .chain(self.trials.iter().map(|trial| trial.id))
            .chain(self.review_rules.values().map(|(_, revision)| *revision))
            .max()
            .unwrap_or(0)
            .max(self.next_id);
        self.next_id = max.checked_add(1).ok_or_else(|| error("workflow.limit"))?;
        Ok(self.next_id)
    }
    pub fn save_task(&mut self, mut task: WorkItem) -> Result<u64, String> {
        task.title = task.title.trim().to_owned();
        task.goal = task.goal.trim().to_owned();
        if task.title.is_empty()
            || task.title.len() > 256
            || task.goal.len() > 32 * 1024
            || task.criteria.len() > 50
            || task.criteria.iter().any(|c| c.text.len() > 1024)
        {
            return Err(error("workflow.task_limit"));
        }
        if task.id == 0 {
            if self.tasks.len() >= MAX_ITEMS {
                return Err(error("workflow.limit"));
            }
            task.id = self.allocate()?;
            task.acceptance_revision = 1;
            task.acceptance_history.clear();
            for (index, criterion) in task.criteria.iter_mut().enumerate() {
                criterion.id = index as u64 + 1;
            }
            let id = task.id;
            self.tasks.push(task);
            Ok(id)
        } else {
            let previous = self
                .tasks
                .iter_mut()
                .find(|t| t.id == task.id && t.workspace == task.workspace)
                .ok_or_else(|| error("workflow.missing"))?;
            // Assign legacy IDs once and retain evidence by identity, not row order.
            let mut next_id = previous
                .criteria
                .iter()
                .chain(
                    previous
                        .acceptance_history
                        .iter()
                        .flat_map(|revision| &revision.criteria),
                )
                .map(|criterion| criterion.id)
                .max()
                .unwrap_or(0);
            for criterion in &mut previous.criteria {
                if criterion.id == 0 {
                    next_id = next_id
                        .checked_add(1)
                        .ok_or_else(|| error("workflow.limit"))?;
                    criterion.id = next_id;
                }
            }
            let goal_changed = task.goal != previous.goal;
            let mut changed = goal_changed || task.criteria.len() != previous.criteria.len();
            let mut matched = std::collections::HashSet::new();
            for criterion in &mut task.criteria {
                let old = previous.criteria.iter().find(|old| {
                    !matched.contains(&old.id)
                        && if criterion.id == 0 {
                            old.text == criterion.text
                        } else {
                            old.id == criterion.id
                        }
                });
                if let Some(old) = old {
                    matched.insert(old.id);
                    criterion.id = old.id;
                    let unchanged = old.text == criterion.text;
                    changed |= !unchanged;
                    criterion.done = !goal_changed && unchanged && old.done;
                    criterion.accepted_at = criterion.done.then_some(old.accepted_at).flatten();
                } else {
                    changed = true;
                    next_id = next_id
                        .checked_add(1)
                        .ok_or_else(|| error("workflow.limit"))?;
                    criterion.id = next_id;
                    criterion.done = false;
                    criterion.accepted_at = None;
                }
            }
            task.acceptance_revision = previous.acceptance_revision.max(1);
            task.acceptance_history = previous.acceptance_history.clone();
            if changed {
                task.acceptance_history.push(AcceptanceRevision {
                    revision: task.acceptance_revision,
                    goal: previous.goal.clone(),
                    criteria: previous.criteria.clone(),
                    sessions: previous.sessions.clone(),
                    branch: previous.branch.clone(),
                });
                task.acceptance_revision = task.acceptance_revision.saturating_add(1);
                // Keep evidence bounded independently of the current task size.
                while task.acceptance_history.len() > 20
                    || task
                        .acceptance_history
                        .iter()
                        .map(|revision| {
                            revision.goal.len()
                                + revision
                                    .criteria
                                    .iter()
                                    .map(|c| c.text.len())
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
                        > 256 * 1024
                {
                    task.acceptance_history.remove(0);
                }
            }
            if task.status == TaskStatus::Done
                && (goal_changed || task.criteria.iter().any(|c| !c.done))
            {
                task.status = TaskStatus::Review;
            }
            let id = task.id;
            *previous = task;
            Ok(id)
        }
    }
    pub fn save_preset(&mut self, mut preset: Preset) -> Result<u64, String> {
        preset.name = preset.name.trim().to_owned();
        if preset.name.is_empty()
            || preset.name.len() > 256
            || preset.prompt.trim().is_empty()
            || preset.prompt.len() > 32 * 1024
        {
            return Err(error("workflow.preset_limit"));
        }
        preset.validate_extensions()?;
        if preset.id != 0 {
            let existing = self
                .presets
                .iter_mut()
                .find(|p| p.id == preset.id && p.workspace == preset.workspace && !p.archived)
                .ok_or_else(|| error("workflow.missing"))?;
            *existing = preset;
            return Ok(existing.id);
        }
        if self.presets.len() >= MAX_ITEMS {
            return Err(error("workflow.limit"));
        }
        preset.id = self.allocate()?;
        let id = preset.id;
        self.presets.push(preset);
        Ok(id)
    }

    pub fn save_artifact(
        &mut self,
        mut artifact: crate::artifacts::Artifact,
    ) -> Result<u64, String> {
        if self.artifacts.len() >= MAX_ITEMS
            || artifact.title.trim().is_empty()
            || artifact.title.len() > 256
            || artifact.target.len() > 8192
        {
            return Err(error("artifact.invalid"));
        }
        artifact.id = self.allocate()?;
        let id = artifact.id;
        self.artifacts.push(artifact);
        Ok(id)
    }

    pub fn save_run_config(
        &mut self,
        mut config: crate::run_configs::RunConfig,
    ) -> Result<u64, String> {
        config.name = config.name.trim().to_owned();
        config.validate().map_err(|error| error.to_string())?;
        if config.id != 0 {
            let saved = self
                .run_configs
                .iter_mut()
                .find(|saved| saved.id == config.id && saved.workspace == config.workspace)
                .ok_or_else(|| error("workflow.missing"))?;
            let id = config.id;
            *saved = config;
            return Ok(id);
        }
        if self.run_configs.len() >= 50 {
            return Err(error("workflow.limit"));
        }
        config.id = self.allocate()?;
        let id = config.id;
        self.run_configs.push(config);
        Ok(id)
    }

    pub fn delete_run_config(&mut self, workspace: &Path, id: u64) -> bool {
        let Some(index) = self
            .run_configs
            .iter()
            .position(|config| config.id == id && config.workspace == workspace)
        else {
            return false;
        };
        self.run_configs.remove(index);
        true
    }

    pub fn save_environment(
        &mut self,
        mut environment: crate::environments::Environment,
    ) -> Result<u64, String> {
        environment.name = environment.name.trim().to_owned();
        environment.host = environment.host.trim().to_owned();
        environment.validate().map_err(|e| e.to_string())?;
        if environment.id != 0 {
            let previous = self
                .environments
                .iter_mut()
                .find(|e| e.id == environment.id && e.workspace == environment.workspace)
                .ok_or_else(|| error("workflow.missing"))?;
            let id = environment.id;
            *previous = environment;
            return Ok(id);
        }
        if self.environments.len() >= 50 {
            return Err(error("workflow.limit"));
        }
        environment.id = self.allocate()?;
        let id = environment.id;
        self.environments.push(environment);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy_preset() -> Preset {
        serde_json::from_value(serde_json::json!({
            "id": 0, "workspace": "C:/one", "name": " Review ", "prompt": "Review this change",
            "provider": "Codex", "channel": "cli", "model": null, "effort": "default",
            "permission": "read_only", "archived": false,
        }))
        .unwrap()
    }

    #[test]
    fn preset_extensions_round_trip_and_respect_limits() {
        let mut preset = legacy_preset();
        assert!(!preset.has_extensions());
        assert_eq!(preset.composed_prompt(true), preset.prompt);
        assert!(
            !serde_json::to_value(&preset)
                .unwrap()
                .as_object()
                .unwrap()
                .contains_key("skills")
        );
        assert_eq!(
            parse_extension_names(" review, graph，review；docs\n audit "),
            ["review", "graph", "docs", "audit"]
        );
        preset.skills = vec![" review ".into(), " review".into(), "".into()];
        preset.mcp_servers = vec!["dbx".into()];
        let mut workflow = Workflow::default();
        let id = workflow.save_preset(preset).unwrap();
        let json = serde_json::to_string(&workflow).unwrap();
        let restored: Workflow = serde_json::from_str(&json).unwrap();
        let preset = &restored.presets[0];
        assert_eq!(preset.id, id);
        assert_eq!(preset.name, "Review");
        assert_eq!(preset.skills, ["review"]);
        assert_eq!(preset.mcp_servers, ["dbx"]);
        assert!(
            preset
                .composed_prompt(true)
                .ends_with("- Skills: review\n- MCP: dbx")
        );
        assert!(preset.composed_prompt(false).ends_with("- Skills: review"));
        let mut edited = preset.clone();
        edited.skills.clear();
        assert_eq!(edited.composed_prompt(false), edited.prompt);
        edited.mcp_servers = vec!["read-only".into()];
        assert_eq!(workflow.save_preset(edited.clone()).unwrap(), id);
        assert_eq!(workflow.presets.len(), 1);
        assert_eq!(workflow.presets[0].mcp_servers, ["read-only"]);
        for bad in [
            vec!["a\tb".into()],
            vec!["测".repeat(43)],
            (0..=MAX_PRESET_EXTENSIONS)
                .map(|i| format!("skill-{i}"))
                .collect(),
        ] {
            edited.skills = bad;
            assert!(workflow.save_preset(edited.clone()).is_err());
            assert!(workflow.presets[0].skills.is_empty());
        }
        edited.skills.clear();
        edited.workspace = PathBuf::from("C:/two");
        assert!(workflow.save_preset(edited).is_err());
    }

    #[test]
    fn preset_extensions_report_disabled_and_missing_names() {
        use crate::extensions::{Catalog, Entry, Kind};
        use ExtensionAvailability::*;
        let _locale = crate::test_support::scoped("en");
        let mut preset = legacy_preset();
        preset.skills = vec!["review".into(), "missing-skill".into()];
        preset.mcp_servers = vec!["offline-server".into()];
        let entry = |name: &str, kind, disabled| Entry {
            name: name.into(),
            kind,
            disabled,
            description: String::new(),
            path: PathBuf::new(),
            scope: String::new(),
            transport: String::new(),
            target: String::new(),
        };
        let catalog = Catalog {
            entries: vec![
                entry("review", Kind::Skill, true),
                entry("review", Kind::Skill, false),
                entry("offline-server", Kind::Mcp, true),
            ],
            ..Default::default()
        };
        assert_eq!(
            preset.inspect_extensions(&catalog),
            [
                (Kind::Skill, "review".into(), Active),
                (Kind::Skill, "missing-skill".into(), Missing),
                (Kind::Mcp, "offline-server".into(), Disabled),
            ]
        );
        let warning = preset.extension_warning(&catalog).unwrap();
        assert!(warning.contains("missing-skill (not found)"));
        assert!(warning.contains("offline-server (disabled)"));
        for provider in [Provider::Gemini, Provider::Qoder] {
            preset.provider = provider;
            assert!(preset.extension_warning(&catalog).is_none());
        }
    }
    #[test]
    fn handoff_keeps_the_selected_boundary_and_reports_missing_content() {
        let mut session = crate::app::tests::session();
        session.messages = [
            ("User", "first".to_owned()),
            ("Tool", "private tool payload".to_owned()),
            ("Assistant", "answer".to_owned()),
            ("User", "later".to_owned()),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (kind, text))| {
            serde_json::from_value(
                serde_json::json!({"key": format!("message-{i}"), "kind": kind, "text": text}),
            )
            .unwrap()
        })
        .collect();
        let context = handoff(Path::new("C:/project"), &session, 2, &[], "").unwrap();
        assert!(context.contains("first") && context.contains("answer"));
        assert!(!context.contains("private tool payload") && !context.contains("later"));
        session.messages[2].text = "长".repeat(MAX_CONTEXT_BYTES);
        let context = handoff(Path::new("C:/project"), &session, 2, &[], "").unwrap();
        assert!(context.len() <= MAX_CONTEXT_BYTES);
        assert!(context.contains(&conduit::i18n::format(
            "workflow.context_omitted",
            &[("count", "1".into())]
        )));
        session.transcript.loaded = false;
        assert!(handoff(Path::new("C:/project"), &session, 2, &[], "").is_err());
    }

    #[test]
    fn edited_acceptance_is_invalidated_and_workspace_identity_is_preserved() {
        let mut workflow = Workflow::default();
        let item = WorkItem {
            id: 0,
            workspace: PathBuf::from("C:/one"),
            title: "修复".into(),
            goal: "goal".into(),
            branch: None,
            sessions: vec![7],
            criteria: vec![Criterion {
                text: "verified".into(),
                done: false,
                ..Default::default()
            }],
            status: TaskStatus::Review,
            archived: false,
            created_at: 1,
            origin: None,
            check_source: None,
            acceptance_revision: 0,
            acceptance_history: vec![],
        };
        let id = workflow.save_task(item).unwrap();
        assert!(workflow.tasks[0].set_status(TaskStatus::Done).is_err());
        workflow.tasks[0].criteria[0].done = true;
        workflow.tasks[0].criteria[0].accepted_at = Some(123);
        workflow.tasks[0].set_status(TaskStatus::Done).unwrap();
        let original = workflow.tasks[0].criteria[0].id;
        let mut added = workflow.tasks[0].clone();
        added.criteria.push(Criterion {
            text: "another check".into(),
            ..Default::default()
        });
        workflow.save_task(added).unwrap();
        assert!(workflow.tasks[0].criteria[0].done);
        assert_eq!(workflow.tasks[0].criteria[0].accepted_at, Some(123));
        assert!(!workflow.tasks[0].criteria[1].done);
        let revision = workflow.tasks[0].acceptance_revision;
        let mut reordered = workflow.tasks[0].clone();
        reordered.criteria.reverse();
        // The editor submits text without an ID; exact matches remain one-to-one.
        for criterion in &mut reordered.criteria {
            criterion.id = 0;
        }
        workflow.save_task(reordered).unwrap();
        assert_eq!(workflow.tasks[0].acceptance_revision, revision);
        assert_eq!(workflow.tasks[0].criteria[1].id, original);
        assert!(workflow.tasks[0].criteria[1].done);
        let mut duplicate = workflow.tasks[0].clone();
        duplicate.criteria.push(Criterion {
            text: "verified".into(),
            ..Default::default()
        });
        workflow.save_task(duplicate).unwrap();
        assert!(workflow.tasks[0].criteria[1].done);
        assert!(!workflow.tasks[0].criteria[2].done);
        assert_ne!(
            workflow.tasks[0].criteria[1].id,
            workflow.tasks[0].criteria[2].id
        );
        let mut edited = workflow.tasks[0].clone();
        edited.goal = "new goal".into();
        workflow.save_task(edited).unwrap();
        assert_eq!(workflow.tasks[0].id, id);
        assert_eq!(workflow.tasks[0].status, TaskStatus::Review);
        assert!(!workflow.tasks[0].criteria[0].done);
        assert!(
            workflow.tasks[0]
                .criteria
                .iter()
                .all(|c| !c.done && c.accepted_at.is_none())
        );
        let evidence = workflow.tasks[0].acceptance_history.last().unwrap();
        assert_eq!(evidence.goal, "goal");
        assert!(evidence.criteria[1].done);
        assert_eq!(evidence.criteria[1].accepted_at, Some(123));
        assert_eq!(evidence.sessions, [7]);
        let mut alien = workflow.tasks[0].clone();
        alien.workspace = PathBuf::from("C:/two");
        assert!(workflow.save_task(alien).is_err());
        let restored: Workflow =
            serde_json::from_str(&serde_json::to_string(&workflow).unwrap()).unwrap();
        assert_eq!(restored.tasks[0].sessions, vec![7]);
        assert_eq!(restored.tasks[0].criteria[1].id, original);
        assert_eq!(
            restored.tasks[0]
                .acceptance_history
                .last()
                .unwrap()
                .criteria[1]
                .accepted_at,
            Some(123)
        );
        let mut no_criteria = workflow.tasks[0].clone();
        no_criteria.criteria.clear();
        no_criteria.status = TaskStatus::Done;
        workflow.save_task(no_criteria).unwrap();
        let mut changed_goal = workflow.tasks[0].clone();
        changed_goal.goal = "new scope without explicit criteria".into();
        workflow.save_task(changed_goal).unwrap();
        assert_eq!(workflow.tasks[0].status, TaskStatus::Review);

        // Existing stores predate criterion identity and acceptance history.
        let mut legacy = serde_json::to_value(&restored.tasks[0]).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("acceptance_revision");
        legacy.as_object_mut().unwrap().remove("acceptance_history");
        for criterion in legacy["criteria"].as_array_mut().unwrap() {
            criterion.as_object_mut().unwrap().remove("id");
            criterion.as_object_mut().unwrap().remove("accepted_at");
        }
        let legacy: WorkItem = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.acceptance_revision, 0);
        assert!(legacy.acceptance_history.is_empty());
        assert!(legacy.criteria.iter().all(|criterion| criterion.id == 0));
    }
}
