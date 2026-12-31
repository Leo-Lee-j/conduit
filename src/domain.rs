use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Snapshot of a history file's metadata, used to skip unchanged files during startup import.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryFileStamp {
    pub len: u64,
    pub modified: Option<u128>,
    pub created: Option<u128>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub enum Provider {
    Claude,
    Codex,
    OpenCode,
    Qoder,
    Gemini,
}

impl Provider {
    pub const ALL: [Self; 5] = [
        Self::Claude,
        Self::Codex,
        Self::OpenCode,
        Self::Qoder,
        Self::Gemini,
    ];
    pub fn label(self) -> &'static str {
        self.descriptor().label
    }

    #[cfg(test)]
    pub fn executable(self) -> Option<PathBuf> {
        crate::cli::resolve(self, &crate::cli::CliSettings::default())
            .ok()
            .map(|cli| cli.path)
    }
}

/// Session permission level. The mapping to each CLI differs: Codex uses
/// `sandbox=read-only | workspace-write | danger-full-access`, Claude uses
/// `--permission-mode default | acceptEdits | bypassPermissions`.
/// Claude read-only uses a restricted tool list and rejects approval requests.
/// Codex keeps MCP approval routing independent of filesystem approval gates.
/// FullAccess uses Claude bypass mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionLevel {
    /// View only: Codex read-only sandbox.
    ReadOnly,
    /// Workspace operations and network access, without filesystem escalation (default).
    #[default]
    WorkspaceWrite,
    /// Unrestricted filesystem/network access; shown with a warning.
    FullAccess,
}

impl PermissionLevel {
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::ReadOnly => conduit::i18n::text_static("domain.read_only"),
            Self::WorkspaceWrite => conduit::i18n::text_static("domain.workspace_write"),
            Self::FullAccess => conduit::i18n::text_static("domain.full_access"),
        }
    }

    pub fn description(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::ReadOnly => "domain.read_only_description",
            Self::WorkspaceWrite => "domain.workspace_write_description",
            Self::FullAccess => "domain.full_access_description",
        })
    }

    pub fn description_for(self, provider: Provider) -> &'static str {
        match (provider, self) {
            (Provider::Codex, Self::ReadOnly) => {
                conduit::i18n::text_static("domain.codex_read_only_description")
            }
            (Provider::Claude, Self::ReadOnly) => {
                conduit::i18n::text_static("domain.claude_read_only_description")
            }
            (Provider::OpenCode, Self::ReadOnly) => {
                conduit::i18n::text_static("domain.opencode_read_only_description")
            }
            (Provider::Qoder, Self::ReadOnly) => {
                conduit::i18n::text_static("qoder.permission_read_only")
            }
            (Provider::Qoder, Self::WorkspaceWrite) => {
                conduit::i18n::text_static("qoder.permission_ask")
            }
            (Provider::Qoder, Self::FullAccess) => {
                conduit::i18n::text_static("qoder.permission_full_access")
            }
            (Provider::Gemini, Self::ReadOnly) => {
                conduit::i18n::text_static("gemini.permission_read_only")
            }
            (Provider::Gemini, Self::WorkspaceWrite) => {
                conduit::i18n::text_static("gemini.permission_ask")
            }
            (Provider::Gemini, Self::FullAccess) => {
                conduit::i18n::text_static("gemini.permission_full_access")
            }
            _ => self.description(),
        }
    }

    pub fn codex_approval_policy(self) -> serde_json::Value {
        // `never` also rejects native MCP confirmations before they reach us.
        // Workspace chat runs freely inside its sandbox; an approval must not
        // turn that workspace grant into unrestricted filesystem access.
        serde_json::json!({"granular": {
            "sandbox_approval": false,
            "rules": false,
            "skill_approval": false,
            "request_permissions": false,
            "mcp_elicitations": true
        }})
    }

    pub fn codex_sandbox(self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::FullAccess => "danger-full-access",
        }
    }

    pub fn claude_permission_mode(self) -> &'static str {
        match self {
            Self::ReadOnly => "default",
            Self::WorkspaceWrite => "acceptEdits",
            Self::FullAccess => "bypassPermissions",
        }
    }
}

/// Token counts for one native request, which need not be a whole user turn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestUsage {
    pub input: Option<u64>,
    pub cached: Option<u64>,
    pub cache_write: Option<u64>,
    pub output: Option<u64>,
}

/// Inclusive input minus both cache categories. Missing or inconsistent counts
/// cannot establish an ordinary-input count, including a known zero.
pub fn ordinary_input_tokens(
    input: Option<u64>,
    cached: Option<u64>,
    cache_write: Option<u64>,
) -> Option<u64> {
    input?.checked_sub(cached?)?.checked_sub(cache_write?)
}

/// Token-weighted cache reads and coverage of reported inclusive input.
/// Missing writes do not prevent a hit rate, but contradictory known writes do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheHitStats {
    known_input: u128,
    eligible_input: u128,
    cached: u128,
    pub has_unknown_input: bool,
}

impl CacheHitStats {
    pub fn add(&mut self, input: Option<u64>, cached: Option<u64>, cache_write: Option<u64>) {
        let Some(input) = input else {
            self.has_unknown_input = true;
            return;
        };
        self.known_input += u128::from(input);
        let Some(cached) = cached else { return };
        let Some(remaining) = input.checked_sub(cached) else {
            return;
        };
        if cache_write.is_some_and(|written| written > remaining) {
            return;
        }
        self.eligible_input += u128::from(input);
        self.cached += u128::from(cached);
    }

    pub fn rate(self) -> Option<f64> {
        (self.eligible_input > 0).then(|| self.cached as f64 * 100. / self.eligible_input as f64)
    }

    pub fn coverage(self) -> Option<f64> {
        (self.known_input > 0).then(|| self.eligible_input as f64 * 100. / self.known_input as f64)
    }
}

/// Cumulative consumption and an independent latest-request context snapshot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    /// Latest request recovered from CLI history. Marks this snapshot as a
    /// historical fallback; live usage replaces it and uses the local ledger.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<RequestUsage>,
    #[serde(default)]
    pub input_tokens_known: bool,
    #[serde(default)]
    pub cached_input_tokens_known: bool,
    #[serde(default)]
    pub output_tokens_known: bool,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    /// Cache writes are included in input; absent when the provider does not report them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_input_tokens: Option<u64>,
    pub output_tokens: u64,
    pub total_tokens: u64,
    /// Model context window; 0 when the CLI has not reported it.
    pub context_window: u64,
    /// Latest reported request size, never cumulative consumption. Missing on
    /// legacy sessions or providers that do not report current context.
    #[serde(default)]
    pub context_tokens: Option<u64>,
    /// Provider-reported output for this user turn, excluding resumed history.
    #[serde(default)]
    pub turn_output_tokens: Option<u64>,
    #[serde(default)]
    pub turn_elapsed_ms: Option<u64>,
    #[serde(default)]
    pub context_window_estimated: bool,
    /// Output and wall time from reliably measured turns in this session.
    #[serde(default)]
    pub session_output_tokens: u64,
    #[serde(default)]
    pub session_elapsed_ms: u64,
}

impl Usage {
    /// Input includes cache reads and writes. A cumulative provider needs a
    /// trustworthy baseline for each component; missing/reset counts stay unknown.
    pub fn turn_usage(self, cumulative_baseline: Option<RequestUsage>) -> RequestUsage {
        if self.turn_elapsed_ms.is_none() {
            return RequestUsage::default();
        }
        let delta = |current: Option<u64>, baseline: Option<u64>| {
            if cumulative_baseline.is_some() {
                current
                    .zip(baseline)
                    .and_then(|(now, before)| now.checked_sub(before))
            } else {
                current
            }
        };
        RequestUsage {
            input: delta(
                self.input_tokens_known.then_some(self.input_tokens),
                cumulative_baseline.and_then(|value| value.input),
            ),
            cached: delta(
                self.cached_input_tokens_known
                    .then_some(self.cached_input_tokens),
                cumulative_baseline.and_then(|value| value.cached),
            ),
            cache_write: delta(
                self.cache_write_input_tokens,
                cumulative_baseline.and_then(|value| value.cache_write),
            ),
            output: self
                .output_tokens_known
                .then_some(self.turn_output_tokens)
                .flatten(),
        }
    }

    /// Missing/reset cumulative baselines cannot produce a trustworthy speed.
    pub fn sample_turn(mut self, output_baseline: Option<u64>, elapsed_ms: u64) -> Self {
        self.turn_output_tokens = self.turn_output_tokens.or_else(|| {
            output_baseline.and_then(|baseline| self.output_tokens.checked_sub(baseline))
        });
        self.turn_elapsed_ms = Some(elapsed_ms);
        self
    }

    pub fn context_ratio(&self) -> Option<f64> {
        self.context_tokens
            .filter(|_| self.context_window > 0)
            .map(|tokens| (tokens as f64 / self.context_window as f64).clamp(0.0, 1.0))
    }

    /// Rebuild the session sample from completed turns plus the current turn.
    /// Repeated usage events replace the current sample rather than adding it twice.
    pub fn with_session_speed(mut self, completed: Usage) -> Self {
        self.session_output_tokens = completed.session_output_tokens;
        self.session_elapsed_ms = completed.session_elapsed_ms;
        if let (Some(output), Some(elapsed)) = (self.turn_output_tokens, self.turn_elapsed_ms)
            && elapsed > 0
        {
            self.session_output_tokens = self.session_output_tokens.saturating_add(output);
            self.session_elapsed_ms = self.session_elapsed_ms.saturating_add(elapsed);
        }
        self
    }

    /// Weighted session wall-clock average, NOT a live model generation rate.
    pub fn average_output_speed(&self) -> Option<u64> {
        let output = self.session_output_tokens;
        let elapsed = self.session_elapsed_ms;
        (output > 0 && elapsed > 0)
            .then(|| (output as f64 * 1_000.0 / elapsed as f64).round() as u64)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionRecord {
    #[serde(
        default,
        skip_serializing_if = "crate::workflow::HandoffState::is_empty"
    )]
    pub handoff: crate::workflow::HandoffState,
    #[serde(
        default,
        skip_serializing_if = "crate::review::execution::observation::Ledger::is_empty"
    )]
    pub command_observations: crate::review::execution::observation::Ledger,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_list: Option<crate::task_list::Snapshot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<crate::subagents::Agent>,
    /// Native child conversations stay available to their parent, outside workspace lists.
    #[serde(default)]
    pub is_subagent: bool,
    pub id: u64,
    pub provider: Provider,
    pub created_at: u64,
    pub exit_code: Option<u32>,
    #[serde(default)]
    pub title: String,
    /// Hidden from the sidebar unless archived sessions are shown.
    #[serde(default)]
    pub archived: bool,
    /// Shown before ordinary sessions without consuming the sidebar limit.
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub native_id: Option<String>,
    #[serde(default)]
    pub branching: crate::branching::Branching,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub channel: crate::providers::ModelChannel,
    #[serde(default)]
    pub reasoning_effort: crate::providers::ReasoningEffort,
    #[serde(default)]
    pub opencode: crate::protocol::AcpSettings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<ChatItem>,
    #[serde(default)]
    pub transcript: crate::transcript::Transcript,
    #[serde(default)]
    pub interrupted: bool,
    /// Permission level applied to the next turn of this session.
    #[serde(default)]
    pub permission: PermissionLevel,
    /// Last reported usage and persisted session speed samples.
    #[serde(default, skip_serializing_if = "crate::domain::usage_is_zero")]
    pub usage: Usage,
}

fn usage_is_zero(usage: &Usage) -> bool {
    *usage == Usage::default()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum ItemKind {
    User,
    Assistant,
    /// Provider-published thinking text or reasoning summary for display.
    Reasoning,
    Tool,
    Notice,
    /// CLI stream error shown as an actionable inline message card.
    Error,
}

/// Shared immutable snapshots; editing a message copies only that message.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ChatItem(std::sync::Arc<ChatItemData>);

impl ChatItem {
    pub(crate) fn identity(&self) -> std::sync::Weak<ChatItemData> {
        std::sync::Arc::downgrade(&self.0)
    }
}

impl From<ChatItemData> for ChatItem {
    fn from(item: ChatItemData) -> Self {
        Self(std::sync::Arc::new(item))
    }
}
impl std::ops::Deref for ChatItem {
    type Target = ChatItemData;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for ChatItem {
    fn deref_mut(&mut self) -> &mut Self::Target {
        std::sync::Arc::make_mut(&mut self.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatItemData {
    /// Whether published reasoning is a summary. None identifies older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_summary: Option<bool>,
    /// Assistant: total CLI turn time. Reasoning: observed thinking phase time,
    /// excluding tool execution and replies. Absent when timing is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_ms: Option<u64>,
    pub key: String,
    /// Unix timestamp for when this visible item first appeared.
    #[serde(default)]
    pub created_at: u64,
    pub kind: ItemKind,
    pub text: String,
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub status: crate::message_status::ToolStatus,
    /// Permission decisions are independent of the tool's execution status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ToolApproval>,
    /// Model that produced this reply; absent for messages written by older
    /// builds or imported without model metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolApproval {
    pub request: String,
    pub status: crate::message_status::ApprovalStatus,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<QuestionRecord>,
}

/// A question and its acknowledged answer, retained with the transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionRecord {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<(String, String)>,
    pub multiple: bool,
    pub secret: bool,
    pub selected: Vec<usize>,
    pub answers: Vec<String>,
}

impl SessionRecord {
    /// Restored transcripts carry activity timestamps even in older stores.
    pub fn last_activity_at(&self) -> u64 {
        if !self.transcript.loaded {
            return self
                .transcript
                .reference
                .as_ref()
                .map_or(self.created_at, |body| {
                    body.last_activity_at.max(self.created_at)
                });
        }
        self.messages
            .iter()
            .rev()
            .find(|message| message.created_at > 0)
            .map_or(self.created_at, |message| {
                message.created_at.max(self.created_at)
            })
    }

    pub fn message_count(&self) -> usize {
        if self.transcript.loaded {
            self.messages.len()
        } else {
            self.transcript
                .reference
                .as_ref()
                .map_or(0, |body| body.message_count)
        }
    }

    pub fn has_user_messages(&self) -> bool {
        if self.transcript.loaded {
            self.messages
                .iter()
                .any(|message| message.kind == ItemKind::User)
        } else {
            self.transcript
                .reference
                .as_ref()
                .is_some_and(|body| body.has_user)
        }
    }

    /// Match exact provider item IDs first, then a matching Claude tool in this
    /// turn. Some permission requests precede the tool-start event, so create a
    /// placeholder with the provider key for the later event to update.
    pub fn record_tool_approval(
        &mut self,
        prefix: &str,
        request: &str,
        title: &str,
        detail: &str,
        status: &str,
    ) {
        let turn = format!("{prefix}-");
        let details = serde_json::from_str::<serde_json::Value>(detail).unwrap_or_default();
        let native_key = ["itemId", "tool_use_id", "toolCallId"]
            .iter()
            .find_map(|key| details[*key].as_str().filter(|id| !id.is_empty()));
        let key = native_key.map(|key| format!("{turn}{key}"));
        let tool_name = title.strip_prefix("请求使用 ").unwrap_or(title);
        let index = self
            .messages
            .iter()
            .position(|item| {
                item.kind == ItemKind::Tool
                    && item.key.starts_with(&turn)
                    && item.approval.as_ref().is_some_and(|a| a.request == request)
            })
            .or_else(|| {
                self.messages
                    .iter()
                    .position(|item| item.kind == ItemKind::Tool && key.as_ref() == Some(&item.key))
            })
            .or_else(|| {
                // Never attach a decision to an unrelated or previous-turn tool.
                if native_key.is_some() {
                    return None;
                }
                self.messages.iter().rposition(|item| {
                    item.kind == ItemKind::Tool
                        && item.key.starts_with(&turn)
                        && item.text == tool_name
                        && item.approval.is_none()
                        && (details["input"].is_null()
                            || item.input.trim().is_empty()
                            || serde_json::from_str::<serde_json::Value>(&item.input)
                                .ok()
                                .as_ref()
                                == Some(&details["input"]))
                })
            })
            .unwrap_or_else(|| {
                self.messages
                    .push(ChatItem::from(crate::domain::ChatItemData {
                        reasoning_summary: None,
                        elapsed_ms: None,
                        key: key.unwrap_or_else(|| format!("{turn}permission-{request}")),
                        created_at: 0,
                        kind: ItemKind::Tool,
                        text: tool_name.into(),
                        input: details
                            .get("input")
                            .or_else(|| details.get("toolInput"))
                            .and_then(|value| serde_json::to_string_pretty(value).ok())
                            .unwrap_or_default(),
                        detail: String::new(),
                        status: Default::default(),
                        approval: None,
                        model: None,
                    }));
                self.messages.len() - 1
            });
        let questions = self.messages[index]
            .approval
            .take()
            .filter(|approval| approval.request == request)
            .map(|approval| approval.questions)
            .unwrap_or_default();
        self.messages[index].approval = Some(ToolApproval {
            request: request.into(),
            status: status.into(),
            questions,
        });
    }

    pub fn record_user_input(
        &mut self,
        prefix: &str,
        request: &str,
        questions: Vec<QuestionRecord>,
    ) {
        let turn = format!("{prefix}-");
        if let Some(approval) = self.messages.iter_mut().rev().find_map(|item| {
            if !item.key.starts_with(&turn) {
                return None;
            }
            item.approval
                .as_mut()
                .filter(|approval| approval.request == request)
        }) {
            approval.questions = questions;
        }
    }

    /// Fold notices written by earlier builds into their tool cards on load.
    pub fn migrate_approval_notices(&mut self) {
        for mut item in std::mem::take(&mut self.messages) {
            let decision = if item.kind == ItemKind::Notice {
                item.text
                    .strip_prefix("已提交允许本次操作：")
                    .map(|title| ("已允许", title))
                    .or_else(|| {
                        item.text
                            .strip_prefix("已提交拒绝本次操作：")
                            .map(|title| ("已拒绝", title))
                    })
            } else {
                None
            };
            if let Some((status, title)) = decision
                && let Some((prefix, _)) = item.key.rsplit_once("-approval-")
            {
                let (prefix, request, title, detail) = (
                    prefix.to_owned(),
                    item.key.clone(),
                    title.to_owned(),
                    item.detail.clone(),
                );
                self.record_tool_approval(&prefix, &request, &title, &detail, status);
            } else {
                if item.kind == ItemKind::Tool
                    && let Some(placeholder) = self
                        .messages
                        .iter_mut()
                        .find(|previous| previous.key == item.key)
                {
                    if item.approval.is_none() {
                        item.approval = placeholder.approval.take();
                    }
                    *placeholder = item;
                } else {
                    self.messages.push(item);
                }
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Workspace {
    pub path: PathBuf,
    pub sessions: Vec<SessionRecord>,
}

impl Workspace {
    pub fn visible_sessions(&self) -> impl Iterator<Item = &SessionRecord> {
        self.sessions.iter().filter(|session| !session.is_subagent)
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;
    #[test]
    fn question_history_survives_status_updates_and_session_reload() {
        let mut session: SessionRecord =
            serde_json::from_str(r#"{"id":1,"provider":"Codex","created_at":0,"exit_code":null}"#)
                .unwrap();
        let legacy: ToolApproval =
            serde_json::from_str(r#"{"request":"old","status":"已回答"}"#).unwrap();
        assert!(legacy.questions.is_empty());
        let questions = vec![QuestionRecord {
            id: "choice".into(),
            header: "方案".into(),
            question: "选择方案？".into(),
            options: vec![("A".into(), "第一项".into()), ("B".into(), "第二项".into())],
            multiple: true,
            secret: false,
            selected: vec![1],
            answers: vec!["B".into(), "补充回答".into()],
        }];
        // Providers may reuse request IDs on later turns.
        session.record_tool_approval("turn-0", "request", "question", "", "已跳过");
        session.record_tool_approval("turn-1", "request", "question", "", "等待中");
        session.record_user_input("turn-1", "request", questions.clone());
        session.record_tool_approval("turn-1", "request", "question", "", "已回答");
        let restored: SessionRecord =
            serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
        assert_eq!(restored.messages.len(), 2);
        assert!(
            restored.messages[0]
                .approval
                .as_ref()
                .unwrap()
                .questions
                .is_empty()
        );
        let approval = restored.messages[1].approval.as_ref().unwrap();
        assert_eq!(approval.status, "已回答");
        assert_eq!(approval.questions, questions);
    }

    #[test]
    fn session_flags_preserve_legacy_defaults_and_roundtrip() {
        let mut session: SessionRecord = serde_json::from_value(serde_json::json!({
            "id":1, "provider":"Codex", "created_at":0, "exit_code":null
        }))
        .unwrap();
        assert!(!session.is_subagent);
        assert!(!session.pinned);
        session.is_subagent = true;
        session.pinned = true;
        let restored: SessionRecord =
            serde_json::from_value(serde_json::to_value(session).unwrap()).unwrap();
        assert!(restored.is_subagent);
        assert!(restored.pinned);
    }

    #[test]
    fn message_snapshots_share_history_and_copy_only_an_edited_message() {
        let _locale = crate::test_support::chinese();
        let mut item: ChatItem =
            serde_json::from_str(r#"{"key":"one","kind":"Assistant","text":"before"}"#).unwrap();
        let snapshot = item.clone();
        assert!(std::sync::Arc::ptr_eq(&item.0, &snapshot.0));
        item.text.push_str(" after");
        assert_eq!(snapshot.text, "before");
        assert_eq!(item.text, "before after");
        assert!(!std::sync::Arc::ptr_eq(&item.0, &snapshot.0));
    }
}

#[cfg(test)]
mod usage_tests {
    use super::{CacheHitStats, RequestUsage, Usage, ordinary_input_tokens};

    #[test]
    fn cache_hit_rejects_contradictory_writes_but_allows_unknown_writes() {
        for (input, cached, written) in [(100, 80, 30), (100, 101, 0), (u64::MAX, u64::MAX, 1)] {
            let mut stats = CacheHitStats::default();
            stats.add(Some(input), Some(cached), Some(written));
            assert_eq!(stats.rate(), None);
            assert_eq!(stats.coverage(), Some(0.));
            stats.add(Some(100), Some(20), None);
            assert_eq!(stats.rate(), Some(20.));
        }
        let mut stats = CacheHitStats::default();
        stats.add(Some(800), Some(500), Some(200));
        assert_eq!(stats.rate(), Some(62.5));
        assert_eq!(stats.coverage(), Some(100.));
        stats.add(Some(200), Some(100), None);
        assert_eq!(stats.rate(), Some(60.));
    }

    #[test]
    fn cache_hit_coverage_tracks_missing_reads_and_unknown_inputs_separately() {
        let mut stats = CacheHitStats::default();
        stats.add(Some(100), Some(80), None);
        stats.add(Some(900), None, Some(0));
        assert_eq!(stats.rate(), Some(80.));
        assert_eq!(stats.coverage(), Some(10.));
        assert!(!stats.has_unknown_input);
        stats.add(None, Some(1_000), None);
        assert_eq!(stats.rate(), Some(80.));
        assert_eq!(stats.coverage(), Some(10.));
        assert!(stats.has_unknown_input);
    }

    #[test]
    fn cache_hit_preserves_zero_unknown_and_large_weighted_totals() {
        let mut stats = CacheHitStats::default();
        assert_eq!(stats.rate(), None);
        assert_eq!(stats.coverage(), None);
        stats.add(Some(0), Some(0), Some(0));
        assert_eq!(stats.rate(), None);
        assert_eq!(stats.coverage(), None);
        stats.add(Some(100), Some(0), None);
        assert_eq!(stats.rate(), Some(0.));
        assert_eq!(stats.coverage(), Some(100.));
        let mut large = CacheHitStats::default();
        large.add(Some(u64::MAX), Some(u64::MAX), Some(0));
        large.add(Some(u64::MAX), Some(0), None);
        large.add(Some(u64::MAX), None, None);
        assert_eq!(large.rate(), Some(50.));
        assert!((large.coverage().unwrap() - 200. / 3.).abs() < 0.0001);
    }

    #[test]
    fn ordinary_input_excludes_both_caches_and_requires_valid_counts() {
        assert_eq!(
            ordinary_input_tokens(Some(800), Some(500), Some(200)),
            Some(100)
        );
        assert_eq!(
            ordinary_input_tokens(Some(700), Some(500), Some(200)),
            Some(0)
        );
        assert_eq!(
            ordinary_input_tokens(Some(100), Some(0), Some(0)),
            Some(100)
        );
        assert_eq!(ordinary_input_tokens(Some(0), Some(0), Some(0)), Some(0));
        for counts in [
            (None, Some(0), Some(0)),
            (Some(100), None, Some(0)),
            (Some(100), Some(0), None),
            (Some(100), Some(101), Some(0)),
            (Some(100), Some(80), Some(30)),
            (Some(u64::MAX), Some(u64::MAX), Some(1)),
        ] {
            assert_eq!(ordinary_input_tokens(counts.0, counts.1, counts.2), None);
        }
    }

    #[test]
    fn turn_usage_differences_all_cumulative_inputs_without_recounting_caches() {
        let usage = Usage {
            input_tokens_known: true,
            cached_input_tokens_known: true,
            output_tokens_known: true,
            input_tokens: 1_500,
            cached_input_tokens: 1_000,
            cache_write_input_tokens: Some(200),
            output_tokens: 100,
            turn_output_tokens: Some(50),
            turn_elapsed_ms: Some(1_000),
            ..Default::default()
        };
        let baseline = RequestUsage {
            input: Some(1_000),
            cached: Some(800),
            cache_write: Some(120),
            output: None,
        };
        assert_eq!(
            usage.turn_usage(Some(baseline)),
            RequestUsage {
                input: Some(500),
                cached: Some(200),
                cache_write: Some(80),
                output: Some(50),
            }
        );
        assert_eq!(
            usage.turn_usage(None),
            RequestUsage {
                input: Some(1_500),
                cached: Some(1_000),
                cache_write: Some(200),
                output: Some(50),
            }
        );
    }

    #[test]
    fn turn_usage_distinguishes_missing_reset_and_zero_cache_writes() {
        let mut usage = Usage {
            input_tokens_known: true,
            cached_input_tokens_known: true,
            cache_write_input_tokens: Some(20),
            turn_elapsed_ms: Some(1_000),
            ..Default::default()
        };
        assert_eq!(
            usage.turn_usage(Some(RequestUsage::default())).cache_write,
            None
        );
        let baseline = |written| {
            Some(RequestUsage {
                input: Some(0),
                cached: Some(0),
                cache_write: Some(written),
                output: None,
            })
        };
        assert_eq!(usage.turn_usage(baseline(30)).cache_write, None);
        assert_eq!(usage.turn_usage(baseline(20)).cache_write, Some(0));
        usage.cache_write_input_tokens = None;
        assert_eq!(usage.turn_usage(baseline(0)).cache_write, None);
        usage.cache_write_input_tokens = Some(0);
        assert_eq!(usage.turn_usage(baseline(0)).cache_write, Some(0));
        usage.turn_elapsed_ms = None;
        assert_eq!(usage.turn_usage(baseline(0)), RequestUsage::default());
    }

    #[test]
    fn speed_counts_only_output_not_input_cache_or_history() {
        let _locale = crate::test_support::chinese();
        let usage = Usage {
            input_tokens: 100_000,
            cached_input_tokens: 95_000,
            output_tokens: 10_000,
            total_tokens: 110_000,
            ..Default::default()
        }
        .sample_turn(Some(9_000), 10_000)
        .with_session_speed(Usage::default());
        assert_eq!(usage.turn_output_tokens, Some(1_000));
        assert_eq!(usage.average_output_speed(), Some(100));
    }

    #[test]
    fn imported_history_or_reset_does_not_manufacture_a_speed() {
        let _locale = crate::test_support::chinese();
        let usage = Usage {
            output_tokens: 900_000,
            ..Default::default()
        };
        assert_eq!(usage.sample_turn(None, 10_000).average_output_speed(), None);
        assert_eq!(
            usage
                .sample_turn(Some(1_000_000), 10_000)
                .average_output_speed(),
            None
        );
        assert_eq!(usage.sample_turn(Some(0), 0).average_output_speed(), None);
    }

    #[test]
    fn provider_turn_output_wins_over_cumulative_baseline() {
        let _locale = crate::test_support::chinese();
        let usage = Usage {
            output_tokens: 20_000,
            turn_output_tokens: Some(500),
            ..Default::default()
        }
        .sample_turn(Some(10_000), 10_000)
        .with_session_speed(Usage::default());
        assert_eq!(usage.average_output_speed(), Some(50));
        // An event sample stays fixed while tools or approvals are pending.
        assert_eq!(usage.average_output_speed(), Some(50));
    }

    #[test]
    fn session_speed_is_weighted_across_turns_and_replaces_stream_updates() {
        let _locale = crate::test_support::chinese();
        let first = Usage {
            turn_output_tokens: Some(100),
            ..Default::default()
        }
        .sample_turn(None, 1_000)
        .with_session_speed(Usage::default());
        let interim = Usage {
            turn_output_tokens: Some(300),
            ..Default::default()
        }
        .sample_turn(None, 3_000)
        .with_session_speed(first);
        assert_eq!(interim.session_output_tokens, 400);
        let final_sample = Usage {
            turn_output_tokens: Some(900),
            ..Default::default()
        }
        .sample_turn(None, 9_000)
        .with_session_speed(first);
        assert_eq!(final_sample.session_output_tokens, 1_000);
        assert_eq!(final_sample.session_elapsed_ms, 10_000);
        assert_eq!(final_sample.average_output_speed(), Some(100));
        let third = Usage {
            turn_output_tokens: Some(100),
            ..Default::default()
        }
        .sample_turn(None, 10_000)
        .with_session_speed(final_sample);
        assert_eq!(third.average_output_speed(), Some(55));
        let missing = Usage::default()
            .sample_turn(None, 90_000)
            .with_session_speed(third);
        assert_eq!(missing.average_output_speed(), Some(55));
        assert_eq!(missing.session_elapsed_ms, 20_000);
        let restored: Usage =
            serde_json::from_str(&serde_json::to_string(&missing).unwrap()).unwrap();
        assert_eq!(restored.average_output_speed(), Some(55));
    }

    #[test]
    fn known_zero_output_turn_counts_time_but_unknown_and_zero_time_do_not() {
        let _locale = crate::test_support::chinese();
        let base = Usage {
            session_output_tokens: 100,
            session_elapsed_ms: 1_000,
            ..Default::default()
        };
        let zero = Usage {
            turn_output_tokens: Some(0),
            ..Default::default()
        }
        .sample_turn(None, 1_000)
        .with_session_speed(base);
        assert_eq!(zero.average_output_speed(), Some(50));
        let unknown = Usage::default()
            .sample_turn(None, 9_000)
            .with_session_speed(base);
        assert_eq!(unknown.average_output_speed(), Some(100));
        let untimed = Usage {
            turn_output_tokens: Some(1_000),
            ..Default::default()
        }
        .sample_turn(None, 0)
        .with_session_speed(base);
        assert_eq!(untimed.average_output_speed(), Some(100));
    }

    #[test]
    fn context_uses_latest_request_and_can_shrink_independently_of_totals() {
        let _locale = crate::test_support::chinese();
        let mut usage = Usage {
            total_tokens: 300_000,
            context_tokens: Some(40_000),
            context_window: 200_000,
            ..Default::default()
        };
        assert_eq!(usage.context_ratio(), Some(0.2));
        usage.total_tokens = 400_000;
        usage.context_tokens = Some(10_000);
        assert_eq!(usage.context_ratio(), Some(0.05));
        usage.context_tokens = Some(300_000);
        assert_eq!(usage.context_ratio(), Some(1.0));
    }

    #[test]
    fn legacy_usage_does_not_treat_total_as_context() {
        let _locale = crate::test_support::chinese();
        let usage: Usage = serde_json::from_str(
            r#"{
            "input_tokens":200000,"cached_input_tokens":100000,
            "output_tokens":100000,"total_tokens":300000,"context_window":200000
        }"#,
        )
        .unwrap();
        assert_eq!(usage.context_ratio(), None);
        assert_eq!(usage.average_output_speed(), None);
        let restored: Usage =
            serde_json::from_str(&serde_json::to_string(&usage).unwrap()).unwrap();
        assert_eq!(restored, usage);
    }
}
