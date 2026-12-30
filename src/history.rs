//! Discovers and imports CLI-side chat history (sessions created in a real
//! terminal) so they appear in the workspace sidebar and can be resumed
//! natively via the existing `--resume` / `thread/resume` paths.
//!
//! - Claude Code: `~/.claude/projects/<escaped-cwd>/<session-uuid>.jsonl`
//! - Codex: `~/.codex/sessions/YYYY/MM/DD/rollout-<ts>-<uuid>.jsonl`
//! - OpenCode: `~/.local/share/opencode/opencode.db`
//!
//! The source stores are only read. Imported sessions carry the CLI-native session/thread id as
//! `native_id`, so sending a message in an imported session continues the very
//! same conversation the terminal CLI sees.

mod branching;
pub(crate) mod children;
mod diagnostics;
mod index;
mod opencode;
mod questions;
mod scan;
#[cfg(test)]
mod task_list_tests;
mod usage;
#[cfg(test)]
mod usage_tests;
pub(crate) use diagnostics::record_scan_summary;
pub(crate) use scan::Scanner;

use crate::domain::{ChatItem, ItemKind, Provider};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A CLI-side session discovered on disk, ready to become a `SessionRecord`.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ImportedSession {
    #[serde(default)]
    pub branch_points: Vec<crate::branching::Point>,
    #[serde(default)]
    pub usage: crate::domain::Usage,
    #[serde(default)]
    pub task_list: Option<crate::task_list::Snapshot>,
    pub is_subagent: bool,
    pub provider: Provider,
    pub native_id: String,
    pub created_at: u64,
    pub title: String,
    pub model: Option<String>,
    pub subagents: Vec<crate::subagents::Agent>,
    pub messages: Vec<ChatItem>,
}

/// Scans native CLI histories for sessions whose working directory is
/// `workspace`, newest first.
pub fn scan_workspace(workspace: &Path) -> Vec<ImportedSession> {
    scan_workspaces(&[workspace.to_owned()])
        .pop()
        .unwrap_or_default()
}

/// Scans native CLI histories once for several workspaces at startup. Each
/// session file is read once and assigned to every workspace whose cwd it
/// matches, instead of rescanning the whole history per workspace.
pub fn scan_workspaces(workspaces: &[PathBuf]) -> Vec<Vec<ImportedSession>> {
    scan::run(workspaces, &std::sync::atomic::AtomicBool::new(false)).sessions
}

/// Applies an already-scanned batch to a workspace. Kept separate from the
/// scan so the UI can scan off the main thread and merge on it.
#[cfg(test)]
pub fn merge_imported(
    workspace: &mut crate::domain::Workspace,
    next_id: &mut u64,
    sessions: Vec<ImportedSession>,
) -> usize {
    let mut imported = 0;
    for session in sessions {
        imported += merge_session(workspace, next_id, session);
    }
    // Resumed historical conversations precede inactive newer conversations.
    workspace
        .sessions
        .sort_by_key(|session| std::cmp::Reverse((session.last_activity_at(), session.id)));
    imported
}

/// Merge one batch on a worker. Cold bodies are read one at a time and leave the
/// worker as references; locally recorded messages/timings survive every import.
pub(crate) fn prepare_imported(
    workspace: &crate::domain::Workspace,
    incoming: Vec<ImportedSession>,
    directory: &Path,
) -> (Vec<crate::domain::SessionRecord>, Vec<String>) {
    let mut prepared = Vec::new();
    let mut warnings = Vec::new();
    for imported in incoming {
        let previous = workspace.sessions.iter().find(|session| {
            session.provider == imported.provider
                && session.native_id.as_deref() == Some(imported.native_id.as_str())
        });
        if imported.is_subagent {
            for patch in &imported.subagents {
                for parent in workspace.sessions.iter().filter(|session| {
                    !session.is_subagent
                        && session.provider == imported.provider
                        && session.native_id.as_deref() == Some(patch.parent_id.as_str())
                }) {
                    let mut record = parent.clone();
                    merge_imported_subagents(&mut record.subagents, vec![patch.clone()]);
                    prepared.push(record);
                }
            }
            // Reclassify earlier imports without loading or rewriting their bodies.
            for previous in workspace.sessions.iter().filter(|session| {
                !session.is_subagent
                    && session.provider == imported.provider
                    && session.native_id.as_deref() == Some(imported.native_id.as_str())
            }) {
                let mut record = previous.clone();
                record.is_subagent = true;
                prepared.push(record);
            }
            continue;
        }
        let keep_loaded = previous.is_some_and(|session| session.transcript.loaded);
        let result = (|| -> anyhow::Result<crate::domain::SessionRecord> {
            let mut staging = crate::domain::Workspace {
                path: workspace.path.clone(),
                sessions: match previous {
                    Some(session) => vec![crate::transcript::load(session.clone())?],
                    None => vec![],
                },
            };
            merge_session(&mut staging, &mut 0, imported);
            let mut record = staging.sessions.pop().unwrap();
            if !keep_loaded {
                crate::transcript::save(&record, directory)?;
                crate::transcript::unload(&mut record);
            }
            Ok(record)
        })();
        match result {
            Ok(record) => prepared.push(record),
            Err(error) => warnings.push(conduit::i18n::format(
                "history.history_import_did_not_overwrite_the_original",
                &[("error", format!("{:#}", error))],
            )),
        }
    }
    (prepared, warnings)
}

/// Merges one imported session: refreshes an existing record with the same
/// native id in place, or appends a new record. Returns 1 when new.
fn merge_session(
    workspace: &mut crate::domain::Workspace,
    next_id: &mut u64,
    session: ImportedSession,
) -> usize {
    if let Some(existing) = workspace.sessions.iter_mut().find(|s| {
        s.provider == session.provider && s.native_id.as_deref() == Some(session.native_id.as_str())
    }) {
        existing.is_subagent = session.is_subagent;
        if session.is_subagent {
            return 0;
        }
        existing.created_at = session.created_at;
        // Repeated imports refresh native snapshots, but never replace usage
        // measured by a live Conduit turn with a possibly older disk scan.
        if session.usage.history.is_some()
            && (existing.usage == crate::domain::Usage::default()
                || existing.usage.history.is_some())
        {
            existing.usage = session.usage;
        }
        if existing.title.is_empty() && !session.title.is_empty() {
            existing.title = session.title;
        }
        if existing.model.is_none() {
            existing.model = session.model;
        }
        merge_imported_subagents(&mut existing.subagents, session.subagents);
        let mut messages = session.messages;
        preserve_reply_timings(&existing.messages, &mut messages);
        questions::restore_imported(&mut existing.messages, &messages);
        // Import is a fallback for local state; a delayed disk scan cannot roll
        // back a newer live task update. Native-only sessions follow the scan.
        if session.task_list.is_some()
            && (existing.task_list.is_none()
                || existing
                    .messages
                    .iter()
                    .all(|item| item.key.starts_with("import-"))
                || native_tasks_advanced(&existing.messages, &messages))
        {
            existing.task_list = session.task_list;
        }
        existing.messages = merge_transcript(&existing.messages, messages);
        crate::branching::restore_imported(existing, session.branch_points);
        return 0;
    }
    if session.is_subagent {
        return 0;
    }
    let id = *next_id;
    *next_id += 1;
    let mut record = crate::domain::SessionRecord {
        handoff: Default::default(),
        command_observations: Default::default(),
        task_list: session.task_list,
        subagents: session.subagents,
        is_subagent: false,
        branching: Default::default(),
        transcript: Default::default(),
        id,
        provider: session.provider,
        created_at: session.created_at,
        exit_code: None,
        title: session.title,
        archived: false,
        pinned: false,
        native_id: Some(session.native_id),
        model: session.model,
        messages: session.messages,
        interrupted: false,
        channel: Default::default(),
        reasoning_effort: Default::default(),
        opencode: Default::default(),
        permission: crate::domain::PermissionLevel::default(),
        usage: session.usage,
    };
    crate::branching::restore_imported(&mut record, session.branch_points);
    workspace.sessions.push(record);
    1
}

/// A native session can continue outside Conduit after a GUI turn. Accept its
/// snapshot only when it includes our last successful task call and a later one.
fn native_tasks_advanced(local: &[ChatItem], incoming: &[ChatItem]) -> bool {
    let successful = |item: &ChatItem| {
        item.kind == ItemKind::Tool
            && crate::task_list::claude::is_task_tool(&item.text)
            && item.status == crate::message_status::ToolStatus::Completed
    };
    let Some(last) = local.iter().rev().find(|item| successful(item)) else {
        return false;
    };
    let Some(index) = incoming.iter().position(|item| {
        successful(item)
            && item.text == last.text
            && item
                .key
                .splitn(4, '-')
                .nth(3)
                .is_some_and(|id| last.key.ends_with(&format!("-{id}")))
    }) else {
        return false;
    };
    incoming[index + 1..].iter().any(successful)
}

fn merge_imported_subagents(
    existing: &mut Vec<crate::subagents::Agent>,
    imported: Vec<crate::subagents::Agent>,
) {
    for agent in imported {
        if let Some(previous) = existing
            .iter_mut()
            .find(|previous| previous.id == agent.id && previous.run == agent.run)
        {
            if previous.name.is_empty() {
                previous.name = agent.name;
            }
            if previous.title.is_empty() {
                previous.title = agent.title;
            }
            if previous.task.is_empty() {
                previous.task = agent.task;
            }
            if previous.parent_id.is_empty() {
                previous.parent_id = agent.parent_id;
            }
            if previous.started_at == 0 {
                previous.started_at = agent.started_at;
            }
            if previous.status == crate::subagents::Status::Unknown
                && agent.status != crate::subagents::Status::Unknown
            {
                previous.status = agent.status;
                previous.updated_at = agent.updated_at;
                previous.finished_at = agent.finished_at;
                previous.elapsed_ms = agent.elapsed_ms;
            }
            continue;
        }
        if existing.len() >= 512 {
            break;
        }
        existing.push(agent);
    }
}

fn merge_transcript(previous: &[ChatItem], incoming: Vec<ChatItem>) -> Vec<ChatItem> {
    if previous.is_empty() {
        return incoming;
    }
    if previous.iter().all(|m| {
        m.key.starts_with("import-")
            && m.approval.is_none()
            && m.model.is_none()
            && !matches!(m.kind, ItemKind::Error | ItemKind::Notice)
    }) && incoming.iter().filter(|m| m.kind == ItemKind::User).count()
        >= previous.iter().filter(|m| m.kind == ItemKind::User).count()
        && incoming
            .iter()
            .filter(|m| m.kind == ItemKind::Assistant)
            .map(|m| m.text.len())
            .sum::<usize>()
            >= previous
                .iter()
                .filter(|m| m.kind == ItemKind::Assistant)
                .map(|m| m.text.len())
                .sum::<usize>()
    {
        return incoming;
    }
    let users = previous
        .iter()
        .filter(|m| m.kind == ItemKind::User)
        .collect::<Vec<_>>();
    let mut cursor = 0;
    let mut after_last = None;
    for user in users {
        if let Some(offset) = incoming[cursor..]
            .iter()
            .position(|m| m.kind == ItemKind::User && m.text == user.text)
        {
            let start = cursor + offset;
            cursor = incoming[start + 1..]
                .iter()
                .position(|m| m.kind == ItemKind::User)
                .map_or(incoming.len(), |i| start + 1 + i);
            after_last = Some(cursor);
        } else {
            return previous.to_vec();
        }
    }
    let mut kept = previous.to_vec();
    if let Some(start) = after_last {
        kept.extend(incoming.into_iter().skip(start));
    }
    kept
}

/// Native imports rebuild keys and may segment assistant text differently.
/// Match complete replies within their user turn, in order, rather than by key.
fn preserve_reply_timings(previous: &[ChatItem], imported: &mut [ChatItem]) {
    fn replies(messages: &[ChatItem]) -> Vec<(usize, String, String, Option<u64>)> {
        let mut result = Vec::new();
        let mut start = 0;
        while start < messages.len() {
            let user = if messages[start].kind == ItemKind::User {
                messages[start].text.clone()
            } else {
                String::new()
            };
            let end = messages[start + 1..]
                .iter()
                .position(|item| item.kind == ItemKind::User)
                .map_or(messages.len(), |offset| start + 1 + offset);
            let text = messages[start..end]
                .iter()
                .filter(|item| item.kind == ItemKind::Assistant)
                .map(|item| item.text.as_str())
                .collect::<Vec<_>>()
                .join("");
            let elapsed = messages[start..end]
                .iter()
                .filter(|item| item.kind == ItemKind::Assistant)
                .find_map(|item| item.elapsed_ms);
            result.push((end, user, text, elapsed));
            start = end;
        }
        result
    }
    let previous = replies(previous);
    let incoming = replies(imported);
    let mut cursor = 0;
    let mut start = 0;
    for (end, user, text, _) in incoming {
        if let Some(offset) = previous[cursor..]
            .iter()
            .position(|(_, old_user, old_text, _)| old_user == &user && old_text == &text)
        {
            cursor += offset;
            if let Some(elapsed) = previous[cursor].3 {
                for item in &mut imported[start..end] {
                    if item.kind == ItemKind::Assistant {
                        item.elapsed_ms = Some(elapsed);
                    }
                }
            }
            cursor += 1;
        }
        start = end;
    }
}

fn record_last_reply_timing(messages: &mut [ChatItem], elapsed_ms: u64) {
    let start = messages
        .iter()
        .rposition(|item| item.kind == ItemKind::User)
        .map_or(0, |index| index + 1);
    for item in &mut messages[start..] {
        if item.kind == ItemKind::Assistant {
            item.elapsed_ms = Some(elapsed_ms);
        }
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

fn same_dir(a: &str, b: &Path) -> bool {
    let normalize = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let a = Path::new(a);
    normalize(a) == normalize(b)
        || match (a.canonicalize(), b.canonicalize()) {
            // Canonical paths can restore filesystem casing or expand 8.3 names.
            // Normalize both results, including Windows verbatim path prefixes.
            (Ok(a), Ok(b)) => normalize(&a) == normalize(&b),
            _ => false,
        }
}

// ---------------------------------------------------------------------------
// Claude Code
// ---------------------------------------------------------------------------

/// Parses one Claude Code session jsonl. Returns `None` when the session's
/// `cwd` does not match `workspace` or no displayable content was found.
#[cfg(test)]
fn parse_claude(text: &str, workspace: &Path) -> Option<ImportedSession> {
    let (cwds, session) = parse_claude_any(text)?;
    cwds.iter()
        .any(|cwd| same_dir(cwd, workspace))
        .then_some(session)
}

#[cfg(test)]
fn parse_claude_any(text: &str) -> Option<(Vec<String>, ImportedSession)> {
    parse_claude_lines(text.lines().map(str::to_owned))
}
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct ClaudeState {
    #[serde(default)]
    usage: usage::Claude,
    #[serde(default)]
    task_list: Option<crate::task_list::Snapshot>,
    #[serde(default)]
    task_tracker: crate::task_list::claude::Tracker,
    native_id: Option<String>,
    created_at: u64,
    model: Option<String>,
    messages: Vec<ChatItem>,
    title: String,
    cwds: Vec<String>,
    next_line: usize,
}

#[cfg(test)]
fn parse_claude_lines(
    lines: impl Iterator<Item = String>,
) -> Option<(Vec<String>, ImportedSession)> {
    extend_claude(lines, ClaudeState::default()).finish()
}

fn extend_claude(lines: impl Iterator<Item = String>, state: ClaudeState) -> ClaudeState {
    let ClaudeState {
        mut usage,
        mut task_list,
        mut task_tracker,
        mut native_id,
        mut created_at,
        mut model,
        mut messages,
        mut title,
        mut cwds,
        mut next_line,
    } = state;
    let mut task_tools: HashMap<String, usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            item.kind == ItemKind::Tool && crate::task_list::claude::is_task_tool(&item.text)
        })
        .filter_map(|(index, item)| Some((item.key.splitn(4, '-').nth(3)?.to_owned(), index)))
        .collect();
    let start_line = next_line;
    for (index, line) in lines
        .enumerate()
        .map(|(index, line)| (index + start_line, line))
    {
        next_line = index + 1;
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue; // Tolerate malformed or partial trailing lines.
        };
        if let Some(cwd) = value.get("cwd").and_then(Value::as_str)
            && !cwds.iter().any(|known| known == cwd)
        {
            cwds.push(cwd.to_owned());
        }
        if value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        if native_id.is_none()
            && let Some(id) = value.get("sessionId").and_then(Value::as_str)
        {
            native_id = Some(id.to_owned());
        }
        if created_at == 0
            && let Some(ts) = value.get("timestamp").and_then(Value::as_str)
        {
            created_at = rfc3339_to_unix(ts);
        }
        let event_created_at = value
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(rfc3339_to_unix_opt)
            .unwrap_or(created_at);
        for change in task_tracker.accept(&value) {
            let turn = messages
                .iter()
                .rev()
                .find(|item| item.kind == ItemKind::User)
                .map(|item| item.key.clone());
            task_list
                .get_or_insert_with(Default::default)
                .apply(change, turn);
        }
        match value.get("type").and_then(Value::as_str) {
            Some("system")
                if value.get("subtype").and_then(Value::as_str) == Some("turn_duration") =>
            {
                if let Some(elapsed) = value.get("durationMs").and_then(Value::as_u64) {
                    record_last_reply_timing(&mut messages, elapsed);
                }
            }
            Some("user") => {
                if let Some(blocks) = value.pointer("/message/content").and_then(Value::as_array) {
                    for block in blocks.iter().filter(|b| b["type"] == "tool_result") {
                        let Some(key) = block["tool_use_id"].as_str() else {
                            continue;
                        };
                        if let Some(item) = task_tools
                            .get(key)
                            .and_then(|index| messages.get_mut(*index))
                        {
                            item.detail = block["content"]
                                .as_str()
                                .map(str::to_owned)
                                .unwrap_or_else(|| block["content"].to_string());
                            item.status = if block["is_error"] == true
                                || (blocks.len() == 1 && value["toolUseResult"]["success"] == false)
                            {
                                crate::message_status::ToolStatus::Failed
                            } else {
                                crate::message_status::ToolStatus::Completed
                            };
                        }
                    }
                }
                let is_user_prompt = value
                    .get("promptSource")
                    .and_then(Value::as_str)
                    // Claude Code writes normal prompts from its SDK path with
                    // `promptSource: "sdk"`; older CLI sessions used
                    // `"typed"`. Both are user-visible input, unlike tool
                    // results and continuation/meta records.
                    .is_some_and(|source| matches!(source, "typed" | "sdk"));
                if !is_user_prompt {
                    continue; // Skip tool results, local commands, meta input.
                }
                if let Some(text) = user_text(&value) {
                    if title.is_empty() {
                        title = truncate_title(&text);
                    }
                    messages.push(ChatItem::from(crate::domain::ChatItemData {
                        reasoning_summary: None,
                        elapsed_ms: None,
                        key: format!("import-{index}"),
                        created_at: event_created_at,
                        kind: ItemKind::User,
                        text,
                        input: String::new(),
                        detail: String::new(),
                        status: Default::default(),
                        approval: None,
                        model: None,
                    }));
                }
            }
            Some("assistant") => {
                usage.accept(&value);
                let message = value.get("message");
                if model.is_none()
                    && let Some(m) = message.and_then(|m| m.get("model")).and_then(Value::as_str)
                {
                    model = Some(m.to_owned());
                }
                for (part, part_index) in content_parts(message) {
                    match part.get("type").and_then(Value::as_str) {
                        Some(kind @ ("text" | "thinking")) => {
                            let field = if kind == "thinking" {
                                "thinking"
                            } else {
                                "text"
                            };
                            let Some(text) = part.get(field).and_then(Value::as_str) else {
                                continue;
                            };
                            if text.trim().is_empty() {
                                continue;
                            }
                            messages.push(ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key: format!("import-{index}-{part_index}"),
                                created_at: event_created_at,
                                kind: if kind == "thinking" {
                                    ItemKind::Reasoning
                                } else {
                                    ItemKind::Assistant
                                },
                                text: text.to_owned(),
                                input: String::new(),
                                detail: String::new(),
                                status: Default::default(),
                                approval: None,
                                model: None,
                            }));
                        }
                        Some("tool_use") => {
                            let name = part.get("name").and_then(Value::as_str).unwrap_or("tool");
                            if crate::task_list::claude::is_task_tool(name)
                                && let Some(id) = part["id"].as_str()
                            {
                                task_tools.insert(id.into(), messages.len());
                            }
                            messages.push(ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key: format!(
                                    "import-{index}-{part_index}-{}",
                                    part.get("id").and_then(Value::as_str).unwrap_or("call")
                                ),
                                created_at: event_created_at,
                                kind: ItemKind::Tool,
                                text: name.to_owned(),
                                input: serde_json::to_string_pretty(
                                    part.get("input").unwrap_or(&Value::Null),
                                )
                                .unwrap_or_default(),
                                detail: String::new(),
                                status: if crate::task_list::claude::is_task_tool(name) {
                                    crate::message_status::ToolStatus::Running
                                } else {
                                    crate::message_status::ToolStatus::Completed
                                },
                                approval: None,
                                model: None,
                            }));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    ClaudeState {
        usage,
        task_list,
        task_tracker,
        native_id,
        created_at,
        model,
        messages,
        title,
        cwds,
        next_line,
    }
}

impl ClaudeState {
    fn finish(self) -> Option<(Vec<String>, ImportedSession)> {
        let Self {
            usage,
            task_list,
            native_id,
            created_at,
            model,
            messages,
            mut title,
            cwds,
            ..
        } = self;
        if messages.is_empty() {
            return None;
        }
        let native_id = native_id?;
        if title.is_empty() {
            title = conduit::i18n::format(
                "history.claude_session",
                &[("native_id", native_id.to_string())],
            );
        }
        Some((
            cwds,
            ImportedSession {
                branch_points: Vec::new(),
                usage: usage.finish(),
                task_list,
                is_subagent: false,
                provider: Provider::Claude,
                native_id,
                created_at,
                title,
                model,
                subagents: Vec::new(),
                messages,
            },
        ))
    }
}

fn user_text(value: &Value) -> Option<String> {
    let content = value.get("message")?.get("content")?;
    match content {
        Value::String(text) => Some(text.clone()),
        Value::Array(parts) => {
            let text = parts
                .iter()
                .filter(|p| p.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n");
            (!text.trim().is_empty()).then_some(text)
        }
        _ => None,
    }
}

fn content_parts(message: Option<&Value>) -> Vec<(&Value, usize)> {
    message
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .map(|parts| parts.iter().enumerate().map(|(i, p)| (p, i)).collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------

/// Parses one Codex rollout jsonl. Structured `event_msg/item_completed`
/// records are the primary source because they carry commands, file changes,
/// MCP calls, web searches and reasoning summaries; raw `response_item`
/// messages remain as a fallback for older rollouts without those events.
#[cfg(test)]
fn parse_codex(text: &str, workspace: &Path) -> Option<ImportedSession> {
    let (cwd, session) = parse_codex_any(text, Some(workspace))?;
    same_dir(&cwd, workspace).then_some(session)
}

/// Parses one Codex rollout, optionally relative to `workspace`. Without a
/// workspace the session's own cwd is used as the base for tool file paths,
/// which is what the multi-workspace startup scan needs.
#[cfg(test)]
fn parse_codex_any(text: &str, workspace: Option<&Path>) -> Option<(String, ImportedSession)> {
    parse_codex_lines(text.lines().map(str::to_owned), workspace)
}
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
struct CodexState {
    #[serde(default)]
    turns: branching::NativeTurns,
    #[serde(default)]
    usage: crate::domain::Usage,
    native_id: Option<String>,
    #[serde(default)]
    is_subagent: bool,
    #[serde(default)]
    parent_thread_id: Option<String>,
    #[serde(default)]
    subagent_run: Option<String>,
    #[serde(default)]
    subagent_status: crate::subagents::Status,
    #[serde(default)]
    subagent_finished_at: Option<u64>,
    #[serde(default)]
    subagents: Vec<crate::subagents::Agent>,
    created_at: u64,
    cwd: String,
    model: Option<String>,
    current_model: Option<String>,
    event_rows: Vec<(usize, usize, ChatItem)>,
    response_rows: Vec<(usize, usize, ChatItem)>,
    #[serde(default)]
    questions: questions::State,
    event_reasoning: Vec<CodexReasoningItem>,
    response_reasoning: Vec<CodexReasoningItem>,
    event_users: usize,
    event_assistants: usize,
    event_tools: usize,
    turn_starts: HashMap<String, (usize, Option<i64>)>,
    timings: Vec<(usize, usize, u64)>,
    previous_end: usize,
    timestamps: Vec<u64>,
    pending: Vec<(usize, Value)>,
    next_index: usize,
}

#[cfg(test)]
fn parse_codex_lines(
    lines: impl Iterator<Item = String>,
    workspace: Option<&Path>,
) -> Option<(String, ImportedSession)> {
    extend_codex(lines, workspace, CodexState::default()).finish()
}

fn extend_codex(
    lines: impl Iterator<Item = String>,
    workspace: Option<&Path>,
    mut state: CodexState,
) -> CodexState {
    let start_index = state.next_index;
    let mut values = lines
        .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
        .enumerate()
        .map(|(index, value)| (index + start_index, value));
    if state.native_id.is_none() {
        for (index, value) in values.by_ref() {
            state.next_index = index + 1;
            let found = value.get("type").and_then(Value::as_str) == Some("session_meta");
            if found {
                let meta = value.get("payload").unwrap_or(&value);
                state.is_subagent = codex_subagent_meta(meta);
                state.parent_thread_id = meta
                    .get("parent_thread_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                state.native_id = meta
                    .get("id")
                    .or_else(|| meta.get("session_id"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                state.created_at = meta
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .and_then(rfc3339_to_unix_opt)
                    .unwrap_or(0);
                state.cwd = meta
                    .get("cwd")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
            }
            state.pending.push((index, value));
            if state.native_id.is_some() {
                break;
            }
        }
        if state.native_id.is_none() {
            return state;
        }
    }
    if state.is_subagent {
        // Child rollouts are not transcript entries, but their terminal turn
        // events can restore the status shown on the parent session.
        for (index, value) in state.pending.drain(..).chain(values) {
            state.next_index = index + 1;
            let payload = value.get("payload").unwrap_or(&value);
            if value.get("type").and_then(Value::as_str) != Some("event_msg") {
                continue;
            }
            let event_at = value
                .get("timestamp")
                .or_else(|| payload.get("timestamp"))
                .and_then(Value::as_str)
                .and_then(rfc3339_to_unix_opt)
                .unwrap_or(0);
            match payload.get("type").and_then(Value::as_str) {
                Some("task_started") => {
                    if let Some(parent_turn) = payload
                        .pointer("/turn_attribution/parent_turn_id")
                        .and_then(Value::as_str)
                        .filter(|turn| !turn.is_empty())
                    {
                        state.subagent_run = Some(parent_turn.to_owned());
                    }
                }
                Some("task_complete") => {
                    state.subagent_status = crate::subagents::Status::Completed;
                    state.subagent_finished_at = Some(event_at);
                }
                Some("turn_aborted") => {
                    state.subagent_status = crate::subagents::Status::Stopped;
                    state.subagent_finished_at = Some(event_at);
                }
                _ => {}
            }
        }
        return state;
    }
    let CodexState {
        mut turns,
        mut usage,
        native_id,
        is_subagent,
        parent_thread_id,
        subagent_run,
        subagent_status,
        subagent_finished_at,
        created_at,
        cwd,
        mut model,
        mut current_model,
        mut event_rows,
        mut response_rows,
        mut questions,
        mut subagents,
        mut event_reasoning,
        mut response_reasoning,
        mut event_users,
        mut event_assistants,
        mut event_tools,
        mut turn_starts,
        mut timings,
        mut previous_end,
        mut timestamps,
        pending,
        mut next_index,
    } = state;
    let base = workspace
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from(&cwd));
    for (index, value) in pending.into_iter().chain(values) {
        next_index = index + 1;
        turns.observe(index, &value);
        let value = &value;
        let payload = value.get("payload").unwrap_or(value);
        let event_created_at = value
            .get("timestamp")
            .or_else(|| payload.get("timestamp"))
            .and_then(Value::as_str)
            .and_then(rfc3339_to_unix_opt)
            .unwrap_or(created_at);
        timestamps.push(event_created_at);
        if questions.observe(index, event_created_at, value) {
            continue;
        }
        if value.get("type").and_then(Value::as_str) == Some("event_msg") {
            let turn_id = payload.get("turn_id").and_then(Value::as_str).unwrap_or("");
            let timestamp = value
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(|value| chrono::DateTime::parse_from_rfc3339(value).ok())
                .map(|value| value.timestamp_millis());
            match payload.get("type").and_then(Value::as_str) {
                Some("task_started") => {
                    turn_starts.insert(turn_id.to_owned(), (index, timestamp));
                }
                Some("task_complete" | "turn_aborted") => {
                    let start = turn_starts.remove(turn_id);
                    let elapsed =
                        payload
                            .get("duration_ms")
                            .and_then(Value::as_u64)
                            .or_else(|| {
                                let begin = start?.1?;
                                let difference = timestamp?.checked_sub(begin)?;
                                u64::try_from(difference).ok()
                            });
                    if let Some(elapsed) = elapsed {
                        timings.push((
                            start.map_or(previous_end, |(index, _)| index),
                            index,
                            elapsed,
                        ));
                    }
                    previous_end = index + 1;
                }
                _ => {}
            }
        }
        match value.get("type").and_then(Value::as_str) {
            Some("event_msg") if payload["type"] == "token_count" => {
                usage::codex(&mut usage, &payload["info"]);
            }
            Some("turn_context") => {
                if let Some(entry) = payload.get("model").and_then(Value::as_str) {
                    current_model = Some(entry.to_owned());
                    if model.is_none() {
                        model = Some(entry.to_owned());
                    }
                }
            }
            Some("response_item") => {
                match payload.get("type").and_then(Value::as_str) {
                    Some("message") => {
                        let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                        if role != "user" && role != "assistant" {
                            continue; // Skip developer/system injections.
                        }
                        let Some(parts) = payload.get("content").and_then(Value::as_array) else {
                            continue;
                        };
                        for (part_index, part) in parts.iter().enumerate() {
                            let part_type = part.get("type").and_then(Value::as_str).unwrap_or("");
                            if !matches!(part_type, "input_text" | "output_text" | "text" | "Text")
                            {
                                continue;
                            }
                            let Some(text) = part.get("text").and_then(Value::as_str) else {
                                continue;
                            };
                            if text.trim().is_empty() {
                                continue;
                            }
                            // Codex persists injected project context as
                            // `role: user` messages too. Their structured
                            // content kinds are distinct from real prompts;
                            // older rollouts without those kinds are covered
                            // by the narrow textual fallback below.
                            if role == "user" && codex_injected_user_message(value, payload, text) {
                                continue;
                            }
                            response_rows.push((
                                index,
                                part_index,
                                ChatItem::from(crate::domain::ChatItemData {
                                    reasoning_summary: None,
                                    elapsed_ms: None,
                                    key: format!("import-{index}-{part_index}"),
                                    created_at: event_created_at,
                                    kind: if role == "user" {
                                        ItemKind::User
                                    } else {
                                        ItemKind::Assistant
                                    },
                                    text: text.to_owned(),
                                    input: String::new(),
                                    detail: String::new(),
                                    status: Default::default(),
                                    approval: None,
                                    model: (role == "assistant")
                                        .then(|| {
                                            payload
                                                .get("model")
                                                .and_then(Value::as_str)
                                                .map(str::to_owned)
                                                .or_else(|| current_model.clone())
                                        })
                                        .flatten(),
                                }),
                            ));
                        }
                    }
                    Some("function_call") => {
                        let name = payload
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        response_rows.push((
                            index,
                            0,
                            ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key: format!("import-{index}-call"),
                                created_at: event_created_at,
                                kind: ItemKind::Tool,
                                text: name.to_owned(),
                                input: payload
                                    .get("arguments")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                                detail: String::new(),
                                status: "已完成".into(),
                                approval: None,
                                model: None,
                            }),
                        ));
                    }
                    Some("custom_tool_call") => {
                        let name = payload
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("tool");
                        response_rows.push((
                            index,
                            0,
                            ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key: format!("import-{index}-call"),
                                created_at: event_created_at,
                                kind: ItemKind::Tool,
                                text: name.to_owned(),
                                input: payload
                                    .get("input")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                                detail: String::new(),
                                status: "已完成".into(),
                                approval: None,
                                model: None,
                            }),
                        ));
                    }
                    Some("reasoning") => {
                        if let Some(reasoning) = codex_reasoning_item(index, payload, None) {
                            response_reasoning.push(reasoning);
                        }
                    }
                    _ => {}
                }
            }
            Some("event_msg")
                if payload.get("type").and_then(Value::as_str) == Some("item_completed") =>
            {
                let Some(item) = payload.get("item") else {
                    continue;
                };
                let item_type = item.get("type").and_then(Value::as_str).unwrap_or("");
                let item_id = item.get("id").and_then(Value::as_str).unwrap_or("item");
                let key = format!("import-{index}-{item_id}");
                match item_type {
                    "CollabAgentToolCall"
                        if item.get("tool").and_then(Value::as_str) == Some("spawn_agent") =>
                    {
                        let run = payload
                            .get("turn_id")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        let started_at = item
                            .get("started_at_ms")
                            .and_then(Value::as_u64)
                            .map(|millis| millis / 1000)
                            .or_else(|| {
                                payload
                                    .get("started_at_ms")
                                    .and_then(Value::as_u64)
                                    .map(|millis| millis / 1000)
                            })
                            .unwrap_or(event_created_at);
                        let updated_at = payload
                            .get("completed_at_ms")
                            .and_then(Value::as_u64)
                            .map(|millis| millis / 1000)
                            .unwrap_or(event_created_at);
                        let child_ids = item
                            .get("receiver_thread_ids")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str);
                        for child_id in child_ids {
                            let name = item
                                .get("receiver_agents")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                .find(|agent| {
                                    agent.get("thread_id").and_then(Value::as_str) == Some(child_id)
                                })
                                .and_then(|agent| agent.get("agent_nickname"))
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let mut agent = crate::subagents::Agent {
                                id: child_id.to_owned(),
                                parent_id: native_id.as_deref().unwrap_or_default().to_owned(),
                                name: name.to_owned(),
                                task: item
                                    .get("prompt")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                                started_at,
                                updated_at,
                                run: run.to_owned(),
                                task_id: item_id.to_owned(),
                                ..Default::default()
                            };
                            agent.bounded();
                            if let Some(previous) = subagents.iter_mut().find(|previous| {
                                previous.id == agent.id && previous.run == agent.run
                            }) {
                                *previous = agent;
                            } else if subagents.len() < 512 {
                                subagents.push(agent);
                            }
                        }
                    }
                    "UserMessage" => {
                        let Some(text) = codex_event_text(item) else {
                            continue;
                        };
                        if codex_injected_event_text(&text) {
                            continue;
                        }
                        event_users += 1;
                        event_rows.push((
                            index,
                            0,
                            ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key,
                                created_at: event_created_at,
                                kind: ItemKind::User,
                                text,
                                input: String::new(),
                                detail: String::new(),
                                status: Default::default(),
                                approval: None,
                                model: None,
                            }),
                        ));
                    }
                    "AgentMessage" => {
                        let Some(text) = codex_event_text(item) else {
                            continue;
                        };
                        event_assistants += 1;
                        event_rows.push((
                            index,
                            0,
                            ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key,
                                created_at: event_created_at,
                                kind: ItemKind::Assistant,
                                text,
                                input: String::new(),
                                detail: String::new(),
                                status: Default::default(),
                                approval: None,
                                model: current_model.clone(),
                            }),
                        ));
                    }
                    "CommandExecution" => {
                        let command = codex_command(item);
                        let status = item.get("status").and_then(Value::as_str).unwrap_or("");
                        let exit_code = item.get("exit_code").and_then(Value::as_i64);
                        let failed = status.eq_ignore_ascii_case("failed")
                            || status.eq_ignore_ascii_case("error")
                            || exit_code.is_some_and(|code| code != 0);
                        let output = item
                            .get("aggregated_output")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        event_tools += 1;
                        event_rows.push((
                            index,
                            0,
                            ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key,
                                created_at: event_created_at,
                                kind: ItemKind::Tool,
                                text: if command.is_empty() {
                                    conduit::i18n::text_static("tools.terminal_command").into()
                                } else {
                                    command.clone()
                                },
                                input: serde_json::to_string_pretty(&serde_json::json!({
                                    "command": command,
                                    "cwd": item.get("cwd").and_then(Value::as_str).unwrap_or("")
                                }))
                                .unwrap_or_default(),
                                detail: serde_json::to_string_pretty(&serde_json::json!({
                                    "output": output,
                                    "exitCode": exit_code
                                }))
                                .unwrap_or_default(),
                                status: if failed {
                                    conduit::i18n::text_static("chat.failed").into()
                                } else {
                                    "已完成".into()
                                },
                                approval: None,
                                model: None,
                            }),
                        ));
                    }
                    "FileChange" => {
                        let Some(changes) = item.get("changes").and_then(Value::as_object) else {
                            continue;
                        };
                        let files: Vec<Value> = changes
                            .iter()
                            .map(|(path, change)| {
                                serde_json::json!({
                                    "path": relative_workspace_path(path, &base),
                                    "kind": change.get("type").cloned().unwrap_or(Value::Null),
                                    "diff": change.get("unified_diff").cloned().unwrap_or(Value::Null),
                                    "content": change.get("content").cloned().unwrap_or(Value::Null),
                                })
                            })
                            .collect();
                        if files.is_empty() {
                            continue;
                        }
                        event_tools += 1;
                        event_rows.push((
                            index,
                            0,
                            ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key,
                                created_at: event_created_at,
                                kind: ItemKind::Tool,
                                text: "修改文件".into(),
                                input: serde_json::to_string_pretty(&Value::Array(files))
                                    .unwrap_or_default(),
                                detail: String::new(),
                                status: "已完成".into(),
                                approval: None,
                                model: None,
                            }),
                        ));
                    }
                    "McpToolCall" => {
                        let tool = item
                            .get("tool")
                            .and_then(Value::as_str)
                            .unwrap_or(conduit::i18n::text_static("events.tool_call"));
                        let status = item.get("status").and_then(Value::as_str).unwrap_or("");
                        let failed = status.eq_ignore_ascii_case("failed")
                            || item
                                .pointer("/result/isError")
                                .and_then(Value::as_bool)
                                .unwrap_or(false)
                            || item.get("error").is_some_and(|error| !error.is_null());
                        event_tools += 1;
                        event_rows.push((
                            index,
                            0,
                            ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key,
                                created_at: event_created_at,
                                kind: ItemKind::Tool,
                                text: tool.to_owned(),
                                input: serde_json::to_string_pretty(&serde_json::json!({
                                    "server": item.get("server"),
                                    "tool": item.get("tool"),
                                    "arguments": item.get("arguments")
                                }))
                                .unwrap_or_default(),
                                detail: serde_json::to_string_pretty(&serde_json::json!({
                                    "result": item.get("result"),
                                    "error": item.get("error")
                                }))
                                .unwrap_or_default(),
                                status: if failed {
                                    conduit::i18n::text_static("chat.failed").into()
                                } else {
                                    "已完成".into()
                                },
                                approval: None,
                                model: None,
                            }),
                        ));
                    }
                    "WebSearch" => {
                        let query = item.get("query").and_then(Value::as_str).unwrap_or("");
                        event_tools += 1;
                        event_rows.push((
                            index,
                            0,
                            ChatItem::from(crate::domain::ChatItemData {
                                reasoning_summary: None,
                                elapsed_ms: None,
                                key,
                                created_at: event_created_at,
                                kind: ItemKind::Tool,
                                text: "WebSearch".into(),
                                input: serde_json::to_string_pretty(&serde_json::json!({
                                    "query": query,
                                    "queries": item.pointer("/action/queries").cloned().unwrap_or(Value::Null)
                                }))
                                .unwrap_or_default(),
                                detail: String::new(),
                                status: "已完成".into(),
                                approval: None,
                                model: None,
                            }),
                        ));
                    }
                    "Reasoning" => {
                        let elapsed_ms = payload["completed_at_ms"]
                            .as_u64()
                            .zip(payload["started_at_ms"].as_u64())
                            .and_then(|(end, start)| end.checked_sub(start));
                        if let Some(reasoning) = codex_reasoning_item(index, item, elapsed_ms) {
                            event_reasoning.push(reasoning);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    CodexState {
        turns,
        usage,
        native_id,
        is_subagent,
        parent_thread_id,
        subagent_run,
        subagent_status,
        subagent_finished_at,
        created_at,
        cwd,
        model,
        current_model,
        event_rows,
        response_rows,
        questions,
        subagents,
        event_reasoning,
        response_reasoning,
        event_users,
        event_assistants,
        event_tools,
        turn_starts,
        timings,
        previous_end,
        timestamps,
        pending: Vec::new(),
        next_index,
    }
}

impl CodexState {
    fn finish(self) -> Option<(String, ImportedSession)> {
        let Self {
            turns,
            usage,
            native_id,
            is_subagent,
            parent_thread_id,
            subagent_run,
            subagent_status,
            subagent_finished_at,
            created_at,
            cwd,
            mut model,
            event_rows,
            response_rows,
            questions,
            subagents,
            event_reasoning,
            response_reasoning,
            event_users,
            event_assistants,
            event_tools,
            timings,
            timestamps,
            ..
        } = self;
        let native_id = native_id?;
        if is_subagent {
            let subagents = if subagent_status != crate::subagents::Status::Unknown {
                let finished_at = subagent_finished_at.unwrap_or(created_at);
                vec![crate::subagents::Agent {
                    id: native_id.clone(),
                    parent_id: parent_thread_id.clone().unwrap_or_default(),
                    run: subagent_run.unwrap_or_default(),
                    status: subagent_status,
                    updated_at: finished_at,
                    finished_at: Some(finished_at),
                    ..Default::default()
                }]
            } else {
                Vec::new()
            };
            return Some((
                cwd,
                ImportedSession {
                    branch_points: Vec::new(),
                    usage: Default::default(),
                    task_list: None,
                    is_subagent: true,
                    provider: Provider::Codex,
                    native_id,
                    created_at,
                    title: String::new(),
                    model,
                    subagents,
                    messages: Vec::new(),
                },
            ));
        }
        let mut rows = event_rows;
        rows.extend(questions.rows());
        rows.extend(
            response_rows
                .into_iter()
                .filter(|(_, _, item)| match item.kind {
                    ItemKind::User => event_users == 0,
                    ItemKind::Assistant => event_assistants == 0,
                    ItemKind::Tool => event_tools == 0,
                    _ => true,
                }),
        );

        let known_reasoning: HashMap<String, usize> = event_reasoning
            .iter()
            .enumerate()
            .map(|(index, item)| (item.id.clone(), index))
            .collect();
        let mut reasoning = event_reasoning;
        for item in response_reasoning {
            if let Some(&index) = known_reasoning.get(&item.id) {
                // A short event summary must not hide a published response body.
                if reasoning[index].summary && !item.summary {
                    reasoning[index].text = item.text;
                    reasoning[index].summary = false;
                }
            } else {
                reasoning.push(item);
            }
        }
        for CodexReasoningItem {
            index,
            id,
            text,
            summary,
            elapsed_ms,
        } in reasoning
        {
            rows.push((
                index,
                0,
                ChatItem::from(crate::domain::ChatItemData {
                    reasoning_summary: Some(summary),
                    elapsed_ms,
                    key: format!("import-{index}-{id}"),
                    created_at: timestamps.get(index).copied().unwrap_or(created_at),
                    kind: ItemKind::Reasoning,
                    text,
                    input: String::new(),
                    detail: String::new(),
                    status: Default::default(),
                    approval: None,
                    model: None,
                }),
            ));
        }

        rows.sort_by_key(|(index, part, _)| (*index, *part));
        for (start, end, elapsed) in timings {
            for (index, _, item) in &mut rows {
                if *index >= start && *index <= end && item.kind == ItemKind::Assistant {
                    item.elapsed_ms = Some(elapsed);
                }
            }
        }
        let branch_points = turns.points(&native_id, &rows);
        let messages: Vec<ChatItem> = rows.into_iter().map(|(_, _, item)| item).collect();
        if messages.is_empty() {
            return None;
        }
        if model.is_none() {
            model = messages.iter().find_map(|item| item.model.clone());
        }
        let title = messages
            .iter()
            .find(|item| item.kind == ItemKind::User)
            .map(|item| truncate_title(&item.text))
            .unwrap_or_else(|| {
                conduit::i18n::format(
                    "history.codex_session",
                    &[("native_id", native_id.to_string())],
                )
            });
        Some((
            cwd,
            ImportedSession {
                branch_points,
                usage,
                task_list: None,
                is_subagent: false,
                provider: Provider::Codex,
                native_id,
                created_at,
                title,
                model,
                subagents,
                messages,
            },
        ))
    }
}

fn codex_subagent_meta(meta: &Value) -> bool {
    // A parent/fork id alone also occurs in ordinary user-created branches.
    ["source", "thread_source"].into_iter().any(|field| {
        let source = &meta[field];
        matches!(source.as_str(), Some("subagent" | "subAgent"))
            || ["subagent", "subAgent"].into_iter().any(|key| {
                source
                    .get(key)
                    .is_some_and(|value| value.is_object() || value.is_string())
            })
    })
}

fn codex_event_text(item: &Value) -> Option<String> {
    if let Some(text) = item.get("text").and_then(Value::as_str)
        && !text.trim().is_empty()
    {
        return Some(text.to_owned());
    }
    let parts = item.get("content")?.as_array()?;
    let text = parts
        .iter()
        .filter(|part| {
            matches!(
                part.get("type").and_then(Value::as_str),
                Some("text" | "input_text" | "output_text" | "Text")
            )
        })
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct CodexReasoningItem {
    index: usize,
    id: String,
    text: String,
    summary: bool,
    elapsed_ms: Option<u64>,
}

fn codex_reasoning_item(
    index: usize,
    value: &Value,
    elapsed_ms: Option<u64>,
) -> Option<CodexReasoningItem> {
    for key in ["content", "raw_content", "summary_text", "summary"] {
        let Some(parts) = value.get(key).and_then(Value::as_array) else {
            continue;
        };
        let text = parts
            .iter()
            .filter_map(|part| {
                part.as_str()
                    .or_else(|| part.get("text").and_then(Value::as_str))
            })
            .collect::<Vec<_>>()
            .join(if matches!(key, "summary_text" | "summary") {
                "\n\n"
            } else {
                "\n"
            });
        if !text.trim().is_empty() {
            return Some(CodexReasoningItem {
                index,
                id: value["id"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("reasoning-{index}")),
                text,
                summary: matches!(key, "summary_text" | "summary"),
                elapsed_ms,
            });
        }
    }
    None
}

fn codex_command(item: &Value) -> String {
    if let Some(parsed) = item.get("parsed_cmd").and_then(Value::as_array) {
        for entry in parsed {
            if let Some(command) = entry.get("cmd").and_then(Value::as_str)
                && !command.trim().is_empty()
            {
                return command.trim().to_owned();
            }
        }
    }
    let parts: Vec<&str> = item
        .get("command")
        .and_then(Value::as_array)
        .map(|parts| parts.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if let Some(position) = parts
        .iter()
        .position(|part| matches!(*part, "-Command" | "-c" | "-lc" | "/c" | "/C"))
    {
        return parts[position + 1..].join(" ").trim().to_owned();
    }
    parts.join(" ").trim().to_owned()
}

/// Injected project context occasionally lands in the structured user item
/// stream; keep the check narrow so real prompts remain visible.
fn codex_injected_event_text(text: &str) -> bool {
    text.trim_start().starts_with("# AGENTS.md instructions")
        || text.contains("<environment_context>")
        || text.contains("<turn_aborted>")
}

fn relative_workspace_path(path: &str, workspace: &Path) -> String {
    let normalized = path.replace('/', "\\");
    let base = workspace.to_string_lossy().replace('/', "\\");
    if normalized.to_lowercase().starts_with(&base.to_lowercase()) {
        let relative = normalized[base.len()..].trim_start_matches('\\');
        if !relative.is_empty() {
            return relative.replace('\\', "/");
        }
    }
    path.to_owned()
}

fn codex_injected_user_message(envelope: &Value, payload: &Value, text: &str) -> bool {
    let has_synthetic_kind = [
        payload
            .get("internal_chat_message_metadata_passthrough")
            .and_then(|meta| meta.get("content_item_kinds")),
        envelope
            .get("metadata")
            .and_then(|meta| meta.get("content_item_kinds")),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_array)
    .flatten()
    .filter_map(Value::as_str)
    .any(|kind| {
        matches!(
            kind,
            "agents_md.instructions" | "environments.environment_context" | "generic.turn_aborted"
        )
    });
    if has_synthetic_kind {
        return true;
    }

    // Pre-metadata Codex rollouts have no reliable marker. Keep this
    // deliberately narrow so a typed prompt discussing AGENTS.md remains
    // visible when it carries normal user-input metadata.
    let has_user_input_marker = envelope
        .get("metadata")
        .and_then(|meta| meta.get("user_input_order"))
        .is_some()
        || payload
            .get("internal_chat_message_metadata_passthrough")
            .and_then(|meta| meta.get("content_item_kinds"))
            .and_then(Value::as_array)
            .is_some_and(|kinds| kinds.iter().any(|kind| kind.as_str() == Some("user.text")));
    !has_user_input_marker
        && (text.trim_start().starts_with("# AGENTS.md instructions")
            || text.contains("<environment_context>"))
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn truncate_title(text: &str) -> String {
    let trimmed = text.trim();
    let mut title = String::new();
    for ch in trimmed.chars().take(48) {
        title.push(ch);
    }
    if trimmed.chars().count() > 48 {
        title.push('…');
    }
    title
}

/// Parses `2026-10-23T14:29:05.122Z`-style timestamps without a date crate.
fn rfc3339_to_unix(ts: &str) -> u64 {
    rfc3339_to_unix_opt(ts).unwrap_or(0)
}

fn rfc3339_to_unix_opt(ts: &str) -> Option<u64> {
    let bytes = ts.as_bytes();
    if bytes.len() < 19 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let digits =
        |range: std::ops::Range<usize>| -> Option<u64> { ts.get(range)?.parse::<u64>().ok() };
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (hour, minute, second) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Days since the Unix epoch (civil-from-days algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("conduit-history-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn codex_subagent_metadata_keeps_user_forks_visible() {
        let variants = [
            (
                serde_json::json!({"thread_source":"subagent", "source":"vscode"}),
                true,
            ),
            (
                serde_json::json!({"source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}}}),
                true,
            ),
            (
                serde_json::json!({"source":{"subAgent":{"thread_spawn":{"parent_thread_id":"parent"}}}}),
                true,
            ),
            (serde_json::json!({"source":{"subagent":"review"}}), true),
            (
                serde_json::json!({"thread_source":{"subAgent":"compact"}}),
                true,
            ),
            (serde_json::json!({"source":"subagent"}), true),
            (
                serde_json::json!({"source":"vscode", "thread_source":"user"}),
                false,
            ),
            (
                serde_json::json!({"source":"cli", "forked_from_id":"parent"}),
                false,
            ),
            (serde_json::json!({"parent_thread_id":"parent"}), false),
            (serde_json::json!({"source":{"subagent":null}}), false),
            (serde_json::json!({"source":{"subagent":false}}), false),
            (serde_json::json!({}), false),
        ];
        for (mut meta, expected) in variants {
            meta["id"] = "native".into();
            meta["cwd"] = "D:/workspace".into();
            let text = [
                serde_json::json!({"type":"session_meta", "payload":meta}),
                serde_json::json!({"type":"response_item", "payload":{"type":"message", "role":"user", "content":[{"type":"input_text", "text":"visible prompt"}]}}),
            ].iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
            let (_, session) = parse_codex_any(&text, None).unwrap();
            assert_eq!(session.is_subagent, expected, "{meta}");
            assert_eq!(session.messages.is_empty(), expected, "{meta}");
        }
    }

    #[test]
    fn codex_history_imports_spawned_agents_from_collaboration_events() {
        let text = [
            serde_json::json!({
                "type":"session_meta",
                "payload":{"id":"parent-thread", "cwd":"D:/workspace"}
            }),
            serde_json::json!({
                "type":"response_item",
                "payload":{
                    "type":"message",
                    "role":"user",
                    "content":[{"type":"input_text", "text":"Review this change"}]
                }
            }),
            serde_json::json!({
                "type":"event_msg",
                "timestamp":"2026-11-22T10:00:00Z",
                "payload":{
                    "type":"item_completed",
                    "turn_id":"parent-turn",
                    "started_at_ms":1795341600000u64,
                    "completed_at_ms":1795341601000u64,
                    "item":{
                        "type":"CollabAgentToolCall",
                        "id":"call-1",
                        "tool":"spawn_agent",
                        "status":"completed",
                        "prompt":"Inspect the history import path",
                        "receiver_thread_ids":["child-thread"],
                        "receiver_agents":[{"thread_id":"child-thread", "agent_nickname":"Reviewer"}]
                    }
                }
            }),
        ]
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");

        let (_, session) = parse_codex_any(&text, None).unwrap();
        assert_eq!(session.subagents.len(), 1);
        let agent = &session.subagents[0];
        assert_eq!(agent.id, "child-thread");
        assert_eq!(agent.parent_id, "parent-thread");
        assert_eq!(agent.name, "Reviewer");
        assert_eq!(agent.task, "Inspect the history import path");
        assert_eq!(agent.run, "parent-turn");
        assert_eq!(agent.task_id, "call-1");
        assert_eq!(agent.status, crate::subagents::Status::Unknown);
        assert_eq!(agent.started_at, 1795341600);
        assert_eq!(agent.updated_at, 1795341601);
    }

    #[test]
    fn imported_agent_metadata_does_not_replace_runtime_status() {
        let mut existing = vec![crate::subagents::Agent {
            id: "child-thread".into(),
            run: "parent-turn".into(),
            status: crate::subagents::Status::Completed,
            result: "review complete".into(),
            ..Default::default()
        }];
        merge_imported_subagents(
            &mut existing,
            vec![crate::subagents::Agent {
                id: "child-thread".into(),
                parent_id: "parent-thread".into(),
                name: "Reviewer".into(),
                task: "Inspect the history import path".into(),
                run: "parent-turn".into(),
                ..Default::default()
            }],
        );
        assert_eq!(existing.len(), 1);
        assert_eq!(existing[0].status, crate::subagents::Status::Completed);
        assert_eq!(existing[0].result, "review complete");
        assert_eq!(existing[0].name, "Reviewer");
        assert_eq!(existing[0].task, "Inspect the history import path");
    }

    #[test]
    fn later_child_status_updates_an_already_imported_parent() {
        let parent: crate::domain::SessionRecord = serde_json::from_value(serde_json::json!({
            "id": 1,
            "provider": "Codex",
            "created_at": 1,
            "exit_code": null,
            "native_id": "parent-thread",
            "subagents": [{"id":"child-thread", "parent_id":"parent-thread", "run":"parent-turn"}]
        }))
        .unwrap();
        let workspace = crate::domain::Workspace {
            path: PathBuf::from("D:/workspace"),
            sessions: vec![parent],
        };
        let imported = ImportedSession {
            branch_points: Vec::new(),
            usage: Default::default(),
            task_list: None,
            is_subagent: true,
            provider: Provider::Codex,
            native_id: "child-thread".into(),
            created_at: 0,
            title: String::new(),
            model: None,
            subagents: vec![crate::subagents::Agent {
                id: "child-thread".into(),
                parent_id: "parent-thread".into(),
                run: "parent-turn".into(),
                status: crate::subagents::Status::Completed,
                updated_at: 42,
                finished_at: Some(42),
                ..Default::default()
            }],
            messages: Vec::new(),
        };

        let (records, warnings) =
            prepare_imported(&workspace, vec![imported], Path::new("D:/unused"));

        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].native_id.as_deref(), Some("parent-thread"));
        assert_eq!(
            records[0].subagents[0].status,
            crate::subagents::Status::Completed
        );
        assert_eq!(records[0].subagents[0].finished_at, Some(42));
    }

    #[test]
    fn codex_child_terminal_events_restore_parent_agent_status() {
        for (event, expected) in [
            ("task_complete", crate::subagents::Status::Completed),
            ("turn_aborted", crate::subagents::Status::Stopped),
        ] {
            let lines = [
                serde_json::json!({
                    "type":"session_meta",
                    "payload":{
                        "id":"child-thread",
                        "cwd":"D:/workspace",
                        "parent_thread_id":"parent-thread",
                        "thread_source":"subagent"
                    }
                }),
                serde_json::json!({
                    "type":"event_msg",
                    "timestamp":"2026-11-22T10:00:00Z",
                    "payload":{
                        "type":"task_started",
                        "turn_id":"child-turn",
                        "turn_attribution":{"parent_turn_id":"parent-turn"}
                    }
                }),
                serde_json::json!({
                    "type":"event_msg",
                    "timestamp":"2026-11-22T10:02:00Z",
                    "payload":{"type":event,"turn_id":"child-turn"}
                }),
            ];
            let text = lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n");
            let (_, imported) = parse_codex_any(&text, None).unwrap();
            assert!(imported.is_subagent);
            assert_eq!(imported.subagents.len(), 1);
            let agent = &imported.subagents[0];
            assert_eq!(agent.id, "child-thread");
            assert_eq!(agent.parent_id, "parent-thread");
            assert_eq!(agent.run, "parent-turn");
            assert_eq!(agent.status, expected);
            assert_eq!(agent.finished_at, Some(1795341720));
        }
    }

    #[test]
    fn claude_session_parses_messages_and_native_id() {
        let _locale = crate::test_support::chinese();
        let workspace = tmpdir("claude-ws").canonicalize().unwrap();
        let cwd = workspace.to_string_lossy().replace('\\', "\\\\");
        let jsonl = [
            r#"{"type":"summary","summary":"old"}"#.to_owned(),
            format!(r#"{{"type":"user","promptSource":"typed","sessionId":"abc-123","cwd":"{cwd}","message":{{"role":"user","content":"检查进度"}},"timestamp":"2026-10-22T15:28:04.736Z"}}"#),
            format!(r#"{{"type":"user","promptSource":"tool_result","sessionId":"abc-123","cwd":"{cwd}","message":{{"role":"user","content":[{{"type":"tool_result"}}]}}}}"#),
            format!(r#"{{"type":"assistant","sessionId":"abc-123","cwd":"{cwd}","message":{{"role":"assistant","model":"claude-x","content":[{{"type":"thinking","thinking":"先检查目录","signature":"opaque-signature"}},{{"type":"redacted_thinking","data":"opaque-data"}},{{"type":"text","text":"好的"}},{{"type":"tool_use","id":"t1","name":"Bash","input":{{"command":"ls"}}}}]}}}}"#),
        ].join("\n");
        assert!(
            parse_claude(&jsonl, &workspace.join("missing")).is_none(),
            "cwd mismatch must be filtered out"
        );
        let session = parse_claude(&jsonl, &workspace).expect("cwd matches");
        assert_eq!(session.native_id, "abc-123");
        assert_eq!(session.provider, Provider::Claude);
        assert_eq!(session.title, "检查进度");
        assert_eq!(session.created_at, 1_792_682_884);
        assert_eq!(session.model.as_deref(), Some("claude-x"));
        let kinds: Vec<_> = session.messages.iter().map(|m| m.kind.clone()).collect();
        assert_eq!(kinds.len(), 4);
        assert_eq!(session.messages[0].text, "检查进度");
        assert_eq!(session.messages[1].kind, ItemKind::Reasoning);
        assert_eq!(session.messages[1].text, "先检查目录");
        assert!(matches!(session.messages[2].kind, ItemKind::Assistant));
        assert!(matches!(session.messages[3].kind, ItemKind::Tool));
        assert_eq!(session.messages[3].text, "Bash");
        assert!(
            !serde_json::to_string(&session.messages)
                .unwrap()
                .contains("opaque-")
        );
    }

    #[test]
    fn claude_sdk_prompt_is_rendered_as_user_message() {
        let _locale = crate::test_support::chinese();
        let workspace = tmpdir("claude-sdk-ws").canonicalize().unwrap();
        let cwd = workspace.to_string_lossy().replace('\\', "\\\\");
        let jsonl = [
            format!(r#"{{"type":"user","promptSource":"sdk","sessionId":"sdk-123","cwd":"{cwd}","message":{{"role":"user","content":"SDK prompt"}},"timestamp":"2026-10-24T13:08:04.421Z"}}"#),
            format!(r#"{{"type":"user","sessionId":"sdk-123","cwd":"{cwd}","message":{{"role":"user","content":[{{"type":"text","text":"Continue from where you left off."}}]}}}}"#),
        ].join("\n");

        let session = parse_claude(&jsonl, &workspace).expect("sdk prompt is displayable");
        assert_eq!(session.title, "SDK prompt");
        assert_eq!(session.messages.len(), 1);
        assert_eq!(session.messages[0].kind, ItemKind::User);
        assert_eq!(session.messages[0].text, "SDK prompt");
    }

    #[test]
    fn codex_rollout_parses_meta_and_filters_injections() {
        let _locale = crate::test_support::chinese();
        let workspace = tmpdir("codex-ws").canonicalize().unwrap();
        let meta = serde_json::json!({
            "type":"session_meta",
            "payload":{"id":"01a1","timestamp":"2026-10-23T14:29:05.122Z","cwd":workspace.to_string_lossy()}
        });
        let developer = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"<skills_instructions>"}]}
        });
        let injected = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions"}],"internal_chat_message_metadata_passthrough":{"content_item_kinds":["agents_md.instructions","environments.environment_context"]}}
        });
        let environment = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>\n  <cwd>D:\\\\workspace</cwd>\n</environment_context>"}],"internal_chat_message_metadata_passthrough":{"content_item_kinds":["environments.environment_context"]}}
        });
        let user = serde_json::json!({
            "type":"response_item",
            "metadata":{"user_input_order":0},
            "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"运行测试"}]}
        });
        // Older rollouts lack `metadata.user_input_order`; typed input there
        // is marked by `internal_chat_message_metadata_passthrough` instead.
        let legacy_user = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"user","internal_chat_message_metadata_passthrough":{"turn_id":"t1"},"content":[{"type":"input_text","text":"继续"}]}
        });
        let assistant = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"通过"}]}
        });
        let call = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"function_call","name":"shell","arguments":"{\"cmd\":\"cargo test\"}"}
        });
        let jsonl = [
            meta,
            developer,
            injected,
            environment,
            user,
            legacy_user,
            assistant,
            call,
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        let session = parse_codex(&jsonl, &workspace).expect("cwd matches");
        assert_eq!(session.native_id, "01a1");
        assert_eq!(session.provider, Provider::Codex);
        assert_eq!(session.title, "运行测试");
        assert_eq!(session.created_at, 1_792_765_745);
        assert_eq!(session.messages.len(), 4);
        assert_eq!(session.messages[0].text, "运行测试");
        assert_eq!(session.messages[1].text, "继续");
        assert!(matches!(session.messages[3].kind, ItemKind::Tool));
    }

    #[test]
    fn codex_events_keep_commands_edits_searches_and_reasoning() {
        let _locale = crate::test_support::chinese();
        let workspace = tmpdir("codex-events").canonicalize().unwrap();
        let meta = serde_json::json!({
            "type":"session_meta",
            "payload":{"id":"evt-1","timestamp":"2026-10-26T02:07:00Z","cwd":workspace.to_string_lossy()}
        });
        let turn = serde_json::json!({
            "type":"turn_context",
            "payload":{"model":"gpt-6.1-sol"}
        });
        let response_user = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"修复日志"}]}
        });
        let event_user = serde_json::json!({
            "type":"event_msg",
            "payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"修复日志"}]}}
        });
        let event_assistant = serde_json::json!({
            "type":"event_msg",
            "payload":{"type":"item_completed","item":{"type":"AgentMessage","id":"a1","content":[{"type":"Text","text":"我先定位问题"}]}}
        });
        let command = serde_json::json!({
            "type":"event_msg",
            "payload":{"type":"item_completed","item":{
                "type":"CommandExecution","id":"c1",
                "command":["pwsh.exe","-Command","cargo test"],
                "cwd":workspace.to_string_lossy(),"status":"failed","exit_code":1,
                "aggregated_output":"boom"
            }}
        });
        let mut changes = serde_json::Map::new();
        changes.insert(
            workspace
                .join("src")
                .join("main.rs")
                .to_string_lossy()
                .to_string(),
            serde_json::json!({"type":"update","unified_diff":"@@ -1 +1 @@\n-old\n+new"}),
        );
        let file_change = serde_json::json!({
            "type":"event_msg",
            "payload":{"type":"item_completed","item":{"type":"FileChange","id":"f1","changes":changes}}
        });
        let web = serde_json::json!({
            "type":"event_msg",
            "payload":{"type":"item_completed","item":{"type":"WebSearch","id":"w1","query":"gpui 列表"}}
        });
        let reasoning = serde_json::json!({
            "type":"event_msg",
            "payload":{"type":"item_completed","item":{"type":"Reasoning","id":"r1","summary_text":["**Inspect files**\n\nRead the implementation.", "**Check tests**\n\nVerify the result."]}}
        });
        let jsonl = [
            meta,
            turn,
            response_user,
            event_user,
            event_assistant,
            command,
            file_change,
            web,
            reasoning,
        ]
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join("\n");

        let session = parse_codex(&jsonl, &workspace).expect("cwd matches");
        assert_eq!(session.title, "修复日志");
        assert_eq!(session.model.as_deref(), Some("gpt-6.1-sol"));
        let kinds: Vec<_> = session.messages.iter().map(|m| m.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                ItemKind::User,
                ItemKind::Assistant,
                ItemKind::Tool,
                ItemKind::Tool,
                ItemKind::Tool,
                ItemKind::Reasoning,
            ]
        );
        assert_eq!(session.messages[1].model.as_deref(), Some("gpt-6.1-sol"));
        let command = &session.messages[2];
        assert_eq!(command.text, "cargo test");
        assert_eq!(command.status, "运行失败");
        assert!(command.input.contains("cargo test"));
        let edit = &session.messages[3];
        assert_eq!(edit.text, "修改文件");
        let changes: Value = serde_json::from_str(&edit.input).unwrap();
        assert_eq!(changes[0]["path"], "src/main.rs");
        assert_eq!(changes[0]["diff"], "@@ -1 +1 @@\n-old\n+new");
        assert_eq!(session.messages[4].text, "WebSearch");
        assert!(session.messages[4].input.contains("gpui 列表"));
        assert_eq!(
            session.messages[5].text,
            "**Inspect files**\n\nRead the implementation.\n\n**Check tests**\n\nVerify the result."
        );
    }

    #[test]
    fn codex_response_items_fill_gaps_when_events_are_partial() {
        let _locale = crate::test_support::chinese();
        let workspace = tmpdir("codex-partial").canonicalize().unwrap();
        let meta = serde_json::json!({
            "type":"session_meta",
            "payload":{"id":"partial-1","timestamp":"2026-10-23T14:29:05.122Z","cwd":workspace.to_string_lossy()}
        });
        let event_user = serde_json::json!({
            "type":"event_msg",
            "payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"继续"}]}}
        });
        let response_user = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"继续"}]}
        });
        let assistant = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"完成"}]}
        });
        let call = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"function_call","name":"shell","arguments":"{\"cmd\":\"dir\"}"}
        });
        let jsonl = [meta, event_user, response_user, assistant, call]
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let session = parse_codex(&jsonl, &workspace).expect("cwd matches");
        let texts: Vec<_> = session
            .messages
            .iter()
            .map(|message| (message.kind.clone(), message.text.as_str()))
            .collect();
        assert_eq!(
            texts,
            vec![
                (ItemKind::User, "继续"),
                (ItemKind::Assistant, "完成"),
                (ItemKind::Tool, "shell"),
            ]
        );
    }

    #[test]
    fn codex_reasoning_import_preserves_summary_source_body_and_native_timing() {
        let workspace = tmpdir("codex-reasoning-source");
        let values = [
            serde_json::json!({"type":"session_meta","payload":{"id":"reasoning-source","cwd":workspace.to_string_lossy()}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","started_at_ms":1000,"completed_at_ms":4380,"item":{"type":"Reasoning","id":"r1","summary_text":["**Capping output length**"],"raw_content":[]}}}),
            serde_json::json!({"type":"response_item","payload":{"type":"reasoning","id":"r1","summary":[{"type":"summary_text","text":"**Capping output length**"}],"encrypted_content":"opaque"}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","started_at_ms":5000,"completed_at_ms":6398,"item":{"type":"Reasoning","id":"r2","summary_text":["**Searching specific files**"],"raw_content":[]}}}),
            serde_json::json!({"type":"response_item","payload":{"type":"reasoning","id":"r2","summary":[{"text":"**Searching specific files**"}],"content":[{"type":"reasoning_text","text":"Search the relevant implementation."}]}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","item":{"type":"Reasoning","id":"r3","summary_text":["Unknown timing"]}}}),
            serde_json::json!({"type":"event_msg","payload":{"type":"item_completed","started_at_ms":9000,"completed_at_ms":8000,"item":{"type":"Reasoning","id":"r4","summary_text":["Invalid timing"]}}}),
        ];
        let state = extend_codex(
            values.iter().map(Value::to_string),
            None,
            CodexState::default(),
        );
        // The incremental history cache must preserve both source and timing.
        let saved = serde_json::to_string(&state).unwrap();
        let restored: CodexState = serde_json::from_str(&saved).unwrap();
        let (_, session) = restored.finish().unwrap();
        assert_eq!(session.messages.len(), 4);
        assert_eq!(session.messages[0].text, "**Capping output length**");
        assert_eq!(session.messages[0].reasoning_summary, Some(true));
        assert_eq!(session.messages[0].elapsed_ms, Some(3380));
        assert_eq!(
            session.messages[1].text,
            "Search the relevant implementation."
        );
        assert_eq!(session.messages[1].reasoning_summary, Some(false));
        assert_eq!(session.messages[1].elapsed_ms, Some(1398));
        assert_eq!(session.messages[2].elapsed_ms, None);
        assert_eq!(session.messages[3].elapsed_ms, None);
    }

    #[test]
    fn codex_foreign_workspace_is_rejected() {
        let _locale = crate::test_support::chinese();
        let workspace = tmpdir("codex-other").canonicalize().unwrap();
        let meta = serde_json::json!({
            "type":"session_meta",
            "payload":{"id":"x","timestamp":"2026-10-23T14:29:05.122Z","cwd":"D:\\\\elsewhere"}
        });
        let user = serde_json::json!({
            "type":"response_item",
            "payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]}
        });
        let jsonl = format!("{meta}\n{user}");
        assert!(parse_codex(&jsonl, &workspace).is_none());
    }

    #[test]
    fn scan_workspace_on_missing_directories_returns_empty() {
        let _locale = crate::test_support::chinese();
        let dir = tmpdir("scan-empty");
        // USERPROFILE is inherited on the test host; scanning a workspace no
        // CLI session ever used yields nothing instead of failing.
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let result = scan::Scanner::open(
            Some(&dir),
            vec![dir.join("nope")],
            Vec::new(),
            &dir.join("index.sqlite3"),
            None,
            &cancel,
        )
        .next(&cancel);
        assert!(result.sessions[0].is_empty());
        assert!(result.warnings.is_empty());
    }

    #[test]
    #[ignore = "scans the real local CLI history; set CONDUIT_HISTORY_REAL_WS"]
    fn real_workspace_scan() {
        let _locale = crate::test_support::chinese();
        let Ok(path) = std::env::var("CONDUIT_HISTORY_REAL_WS") else {
            panic!("CONDUIT_HISTORY_REAL_WS not set");
        };
        let sessions = scan_workspace(Path::new(&path));
        println!("发现 {} 条会话", sessions.len());
        for session in &sessions {
            println!(
                "{:?} native_id={} title={:?} messages={} created_at={}",
                session.provider,
                session.native_id,
                session.title,
                session.messages.len(),
                session.created_at
            );
        }
        assert!(!sessions.is_empty(), "expected real sessions for {path}");
    }

    #[test]
    fn merge_into_dedupes_by_native_id_and_assigns_ids() {
        let _locale = crate::test_support::chinese();
        let dir = tmpdir("merge-ws");
        let mut workspace = crate::domain::Workspace {
            path: dir.clone(),
            sessions: vec![],
        };
        // Simulate an existing GUI session that shares a native id with one
        // imported session plus one completely new import.
        workspace.sessions.push(crate::domain::SessionRecord {
            handoff: Default::default(),
            command_observations: Default::default(),
            task_list: None,
            subagents: Default::default(),
            is_subagent: false,
            branching: Default::default(),
            transcript: Default::default(),
            id: 7,
            provider: Provider::Claude,
            created_at: 0,
            exit_code: None,
            title: "旧标题".into(),
            archived: false,
            pinned: false,
            native_id: Some("known".into()),
            model: None,
            channel: Default::default(),
            reasoning_effort: Default::default(),
            opencode: Default::default(),
            permission: crate::domain::PermissionLevel::default(),
            usage: crate::domain::Usage::default(),
            messages: vec![ChatItem::from(crate::domain::ChatItemData {
                reasoning_summary: None,
                elapsed_ms: None,
                key: "old".into(),
                created_at: 0,
                kind: ItemKind::User,
                text: "旧消息".into(),
                input: String::new(),
                detail: String::new(),
                status: Default::default(),
                approval: None,
                model: None,
            })],
            interrupted: false,
        });
        // scan_workspace would hit the real CLI dirs; inject parsed sessions
        // through merge_imported instead.
        let imported = vec![
            ImportedSession {
                branch_points: Vec::new(),
                usage: Default::default(),
                task_list: None,
                is_subagent: false,
                provider: Provider::Claude,
                native_id: "known".into(),
                created_at: 100,
                title: "新标题".into(),
                model: Some("m1".into()),
                subagents: Vec::new(),
                messages: vec![ChatItem::from(crate::domain::ChatItemData {
                    reasoning_summary: None,
                    elapsed_ms: None,
                    key: "a".into(),
                    created_at: 0,
                    kind: ItemKind::Assistant,
                    text: "刷新后的内容".into(),
                    input: String::new(),
                    detail: String::new(),
                    status: Default::default(),
                    approval: None,
                    model: None,
                })],
            },
            ImportedSession {
                branch_points: Vec::new(),
                usage: Default::default(),
                task_list: None,
                is_subagent: false,
                provider: Provider::Codex,
                subagents: vec![crate::subagents::Agent {
                    id: "child-thread".into(),
                    parent_id: "fresh".into(),
                    name: "Reviewer".into(),
                    task: "Inspect this session".into(),
                    run: "turn-1".into(),
                    ..Default::default()
                }],
                native_id: "fresh".into(),
                created_at: 200,
                title: "终端会话".into(),
                model: None,
                messages: vec![ChatItem::from(crate::domain::ChatItemData {
                    reasoning_summary: None,
                    elapsed_ms: None,
                    key: "b".into(),
                    created_at: 0,
                    kind: ItemKind::User,
                    text: "hi".into(),
                    input: String::new(),
                    detail: String::new(),
                    status: Default::default(),
                    approval: None,
                    model: None,
                })],
            },
        ];
        let mut next_id = 8u64;
        let count = merge_imported(&mut workspace, &mut next_id, imported);
        assert_eq!(count, 1, "only the unknown session is newly imported");
        assert_eq!(workspace.sessions.len(), 2);
        let refreshed = workspace.sessions.iter().find(|s| s.id == 7).unwrap();
        assert_eq!(
            refreshed.title, "旧标题",
            "saved titles survive native import"
        );
        assert_eq!(refreshed.created_at, 100);
        assert_eq!(refreshed.messages.len(), 1);
        assert_eq!(
            refreshed.messages[0].text, "旧消息",
            "unmatched native snapshots cannot erase saved messages"
        );
        assert_eq!(refreshed.model.as_deref(), Some("m1"));
        let fresh = workspace
            .sessions
            .iter()
            .find(|s| s.native_id.as_deref() == Some("fresh"))
            .unwrap();
        assert_eq!(fresh.id, 8);
        assert_eq!(fresh.subagents.len(), 1);
        assert_eq!(fresh.subagents[0].name, "Reviewer");
        assert_eq!(next_id, 9);
        // Newest first ordering.
        assert!(workspace.sessions[0].created_at >= workspace.sessions[1].created_at);
    }

    #[test]
    fn imported_turn_timings_are_scoped_and_survive_refresh() {
        let _locale = crate::test_support::chinese();
        let lines = vec![
            serde_json::json!({"type":"session_meta","payload":{"id":"timed","cwd":"D:/timed"}}),
            serde_json::json!({"type":"event_msg","timestamp":"2026-10-27T10:00:00.100Z","payload":{"type":"task_started","turn_id":"first"}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"重复的问题"}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"重复的回答"}]}}),
            serde_json::json!({"type":"event_msg","timestamp":"2026-10-27T10:00:05.600Z","payload":{"type":"task_complete","turn_id":"first","duration_ms":5432}}),
            serde_json::json!({"type":"event_msg","timestamp":"2026-10-27T11:00:00.100Z","payload":{"type":"task_started","turn_id":"second"}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"重复的问题"}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"重复的回答"}]}}),
            serde_json::json!({"type":"event_msg","timestamp":"2026-10-27T11:00:02.850Z","payload":{"type":"task_complete","turn_id":"second"}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"尚未结束"}]}}),
            serde_json::json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"正在输出"}]}}),
        ];
        let jsonl = lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let (_, mut imported) = parse_codex_any(&jsonl, None).unwrap();
        let timings = |items: &[ChatItem]| {
            items
                .iter()
                .filter(|item| item.kind == ItemKind::Assistant)
                .map(|item| item.elapsed_ms)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            timings(&imported.messages),
            vec![Some(5432), Some(2750), None]
        );
        let previous = imported.messages.clone();
        // Keys change during native reimport; repeated prompts/replies must stay in order.
        for item in &mut imported.messages {
            item.elapsed_ms = None;
            item.key.push_str("-refreshed");
        }
        preserve_reply_timings(&previous, &mut imported.messages);
        assert_eq!(
            timings(&imported.messages),
            vec![Some(5432), Some(2750), None]
        );
        let mut workspace = crate::domain::Workspace {
            path: PathBuf::from("D:/timed"),
            sessions: vec![],
        };
        let mut next_id = 1;
        merge_session(&mut workspace, &mut next_id, imported.clone());
        for item in &mut imported.messages {
            item.elapsed_ms = None;
        }
        merge_session(&mut workspace, &mut next_id, imported);
        assert_eq!(
            timings(&workspace.sessions[0].messages),
            vec![Some(5432), Some(2750), None]
        );
    }

    #[test]
    fn claude_duration_marker_attaches_to_its_reply_only() {
        let _locale = crate::test_support::chinese();
        let lines = [
            serde_json::json!({"type":"user","promptSource":"typed","sessionId":"timed-claude","message":{"content":"第一问"}}),
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"第一答"}]}}),
            serde_json::json!({"type":"system","subtype":"turn_duration","durationMs":12400}),
            serde_json::json!({"type":"user","promptSource":"sdk","message":{"content":"第二问"}}),
            serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text":"第二答"}]}}),
        ];
        let jsonl = lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        let (_, imported) = parse_claude_any(&jsonl).unwrap();
        assert_eq!(imported.messages[1].elapsed_ms, Some(12400));
        assert_eq!(imported.messages[3].elapsed_ms, None);
    }

    #[test]
    fn timestamp_helper_matches_known_epoch() {
        let _locale = crate::test_support::chinese();
        assert_eq!(rfc3339_to_unix("1970-01-01T00:00:00Z"), 0);
        assert_eq!(rfc3339_to_unix("2026-10-23T14:29:05.122Z"), 1_792_765_745);
        assert_eq!(rfc3339_to_unix("bogus"), 0);
    }
}
