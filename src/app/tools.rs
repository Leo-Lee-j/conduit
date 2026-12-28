//! Tool grouping, summaries, output formatting, and file edit previews.

use super::*;

mod diff_cache;
pub(super) use diff_cache::DiffCache;

/// Tool activity collapses into one quiet "执行工具" group. File edits and
/// unresolved or rejected approvals stay outside so their UI keeps its place.
#[cfg(test)]
pub(super) fn contiguous_tool_group(
    session: &SessionRecord,
    index: usize,
) -> Option<(usize, usize)> {
    if !is_groupable_activity(session.messages.get(index)?) {
        return None;
    }
    let mut start = index;
    while start > 0
        && (is_groupable_activity(&session.messages[start - 1])
            || is_empty_chat_placeholder(&session.messages[start - 1]))
    {
        start -= 1;
    }
    while start < index && is_empty_chat_placeholder(&session.messages[start]) {
        start += 1;
    }
    let mut end = index + 1;
    while end < session.messages.len()
        && (is_groupable_activity(&session.messages[end])
            || is_empty_chat_placeholder(&session.messages[end]))
    {
        end += 1;
    }
    while end > index + 1 && is_empty_chat_placeholder(&session.messages[end - 1]) {
        end -= 1;
    }
    Some((start, end))
}

/// Providers can start empty text blocks before issuing tools. Keep their keys
/// for future stream updates, but give them no transcript chrome or spacing.
pub(super) fn is_empty_chat_placeholder(item: &ChatItem) -> bool {
    matches!(item.kind, ItemKind::Assistant | ItemKind::Reasoning)
        && item
            .text
            .trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{200b}')
            .is_empty()
}

pub(super) fn is_groupable_activity(item: &ChatItem) -> bool {
    // Thinking bodies stay visible independently of collapsed tool groups.
    item.kind == ItemKind::Tool && is_compact_tool(item)
}

/// Approval history must not permanently change a normal tool's layout.
/// Keep pending and unsuccessful decisions visible outside collapsed groups.
pub(super) fn is_compact_tool(item: &ChatItem) -> bool {
    item.kind == ItemKind::Tool
        && !is_tool_edit(item)
        && item.approval.as_ref().is_none_or(|approval| {
            approval.status == crate::message_status::ApprovalStatus::Allowed
        })
}

/// A later turn must not hide the tool history of a turn that never replied.
#[cfg(test)]
pub(super) fn tool_group_has_reply(session: &SessionRecord, end: usize) -> bool {
    session.messages[end..]
        .iter()
        .take_while(|item| item.kind != ItemKind::User)
        .any(|item| item.kind == ItemKind::Assistant && !item.text.trim().is_empty())
}

fn is_file_change_title(title: &str) -> bool {
    matches!(
        title,
        "修改文件" | "编辑文件" | "fileChange" | "FileChange" | "file_change"
    )
}

fn has_codex_file_changes(text: &str) -> bool {
    serde_json::from_str::<Vec<serde_json::Value>>(text)
        .ok()
        .is_some_and(|changes| {
            changes.iter().any(|change| {
                let kind = change
                    .get("kind")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| {
                        change
                            .pointer("/kind/type")
                            .and_then(serde_json::Value::as_str)
                    });
                json_path(change).is_some()
                    && matches!(
                        kind,
                        Some(
                            "add"
                                | "added"
                                | "create"
                                | "update"
                                | "modified"
                                | "edit"
                                | "delete"
                                | "deleted"
                                | "remove"
                        )
                    )
                    && ["diff", "content"].iter().any(|key| {
                        change
                            .get(*key)
                            .and_then(serde_json::Value::as_str)
                            .is_some()
                    })
            })
        })
}

pub(super) fn is_tool_edit(item: &ChatItem) -> bool {
    #[derive(serde::Deserialize)]
    struct Kind<'a> {
        #[serde(rename = "acpKind", borrow)]
        kind: Option<std::borrow::Cow<'a, str>>,
    }
    is_file_change_title(item.text.trim())
        || matches!(
            item.text.trim(),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "apply_patch"
        )
        || has_codex_file_changes(&item.input)
        || has_codex_file_changes(&item.detail)
        || serde_json::from_str::<Kind<'_>>(&item.detail)
            .is_ok_and(|value| value.kind.as_deref() == Some("edit"))
        || super::command_writes::is_write(item)
}

pub(super) fn is_tool_command(item: &ChatItem) -> bool {
    if matches!(
        item.text.trim(),
        "Bash" | "BashOutput" | "exec_command" | "shell" | "shell_command" | "命令输出"
    ) {
        return true;
    }
    serde_json::from_str::<serde_json::Value>(&item.input)
        .ok()
        .is_some_and(|value| {
            value.get("command").is_some()
                && value.get("server").is_none()
                && value.get("tool").is_none()
        })
}

pub(super) fn tool_waiting_for_approval(item: &ChatItem) -> bool {
    item.approval
        .as_ref()
        .is_some_and(|approval| approval.status == crate::message_status::ApprovalStatus::Waiting)
}

pub(super) fn tool_running(item: &ChatItem) -> bool {
    let status = item.status.trim();
    matches!(status, "运行中" | "输出中")
        || status.eq_ignore_ascii_case("running")
        || status.eq_ignore_ascii_case("pending")
        || status.eq_ignore_ascii_case("in_progress")
        || status.eq_ignore_ascii_case("inProgress")
}

pub(super) fn tool_succeeded(item: &ChatItem) -> bool {
    matches!(item.status.trim(), "已完成" | "完成")
        || ["completed", "done", "success"]
            .iter()
            .any(|status| item.status.eq_ignore_ascii_case(status))
}

pub(super) fn tool_failed(item: &ChatItem) -> bool {
    #[derive(serde::Deserialize)]
    struct Exit {
        #[serde(rename = "exitCode")]
        code: Option<i64>,
        exit_code: Option<i64>,
    }
    if item.approval.as_ref().is_some_and(|approval| {
        matches!(
            approval.status,
            crate::message_status::ApprovalStatus::Denied
                | crate::message_status::ApprovalStatus::Interrupted
        )
    }) {
        return true;
    }
    let status = item.status.trim();
    status.contains("失败")
        || status.contains("错误")
        || matches!(status, "已中断" | "已拒绝")
        || status.eq_ignore_ascii_case("failed")
        || status.eq_ignore_ascii_case("error")
        || status.eq_ignore_ascii_case("aborted")
        || status.eq_ignore_ascii_case("declined")
        || status.eq_ignore_ascii_case("denied")
        || serde_json::from_str::<Exit>(&item.detail)
            .ok()
            .and_then(|value| value.code.or(value.exit_code))
            .is_some_and(|code| code != 0)
}

/// Human category shown before the one-line summary, mirroring Codex's
/// activity rows (terminal command, workspace search, reasoning, ...).
pub(super) fn tool_category(item: &ChatItem) -> String {
    if item.kind == ItemKind::Reasoning {
        return conduit::i18n::text_static("tools.thought").into();
    }
    let title = item.text.trim();
    if is_tool_edit(item) {
        return conduit::i18n::text_static("tools.edit_code").into();
    }
    if is_tool_command(item) {
        return conduit::i18n::text_static("tools.terminal_command").into();
    }
    let lowered = title.to_lowercase();
    match lowered.as_str() {
        "websearch" | "web_search" | "web search" | "search" => {
            conduit::i18n::text_static("tools.web_search").into()
        }
        "webfetch" | "web_fetch" => conduit::i18n::text_static("tools.read_webpage").into(),
        "read" | "read_file" | "readfile" | "view" => {
            conduit::i18n::text_static("tools.read_file").into()
        }
        "grep" | "glob" | "ls" | "list" => {
            conduit::i18n::text_static("tools.search_workspace").into()
        }
        "task" | "agent" => conduit::i18n::text_static("tools.subtask").into(),
        "todowrite" | "todo_write" => conduit::i18n::text_static("tools.plan_task").into(),
        "" => conduit::i18n::text_static("events.tool_call").into(),
        _ if lowered.contains("search") || lowered.contains("grep") => {
            conduit::i18n::text_static("tools.search_workspace").into()
        }
        _ if lowered.contains("read") => conduit::i18n::text_static("tools.read_file").into(),
        _ => title.to_string(),
    }
}

pub(super) fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string()
}

pub(super) fn tool_summary(item: &ChatItem) -> String {
    if item.kind == ItemKind::Reasoning {
        return first_line(&item.text);
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&item.input) {
        for key in [
            "command",
            "query",
            "url",
            "pattern",
            "path",
            "file_path",
            "prompt",
            "description",
            "cmd",
        ] {
            let Some(argument) = value.get(key) else {
                continue;
            };
            let text = match argument {
                serde_json::Value::String(text) => first_line(text),
                serde_json::Value::Array(parts) => parts
                    .iter()
                    .rev()
                    .find_map(serde_json::Value::as_str)
                    .map(first_line)
                    .unwrap_or_default(),
                _ => String::new(),
            };
            if !text.is_empty() {
                return text;
            }
        }
        if let Some(arguments) = value.get("arguments") {
            for key in ["query", "code", "path", "pattern"] {
                if let Some(text) = arguments.get(key).and_then(serde_json::Value::as_str) {
                    let text = first_line(text);
                    if !text.is_empty() {
                        return text;
                    }
                }
            }
        }
    }
    let title = first_line(&item.text);
    if !title.is_empty() && !is_tool_edit(item) {
        return match title.as_str() {
            "命令输出" => conduit::i18n::text("protocol.command_output"),
            _ => title,
        };
    }
    first_line(&item.detail)
}

/// Tool output is literal text, never Markdown or HTML. Strip terminal control
/// sequences and expand tabs so logs, JSON and code remain readable together.
pub(super) fn format_tool_text(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    for ch in chars.by_ref() {
                        if ('@'..='~').contains(&ch) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    while let Some(ch) = chars.next() {
                        if ch == '\u{7}' {
                            break;
                        }
                        if ch == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            },
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                plain.push('\n');
            }
            '\t' => plain.push_str("    "),
            '\n' => plain.push(ch),
            ch if !ch.is_control() => plain.push(ch),
            _ => {}
        }
    }
    if let Ok(value @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) =
        serde_json::from_str(&plain)
    {
        return serde_json::to_string_pretty(&value).unwrap_or(plain);
    }
    plain
}

/// Chat tools that rewrite files carry either a unified patch (Codex) or an
/// old/new pair (Claude). Parse both into a small, bounded line model and
/// synthesize one unified patch for the diff viewer instead of raw JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditLineKind {
    Add,
    Remove,
    Context,
    Hunk,
}

#[derive(Clone)]
pub(super) struct EditLine {
    pub(super) kind: EditLineKind,
    pub(super) text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditFileStatus {
    Modified,
    Added,
    Deleted,
}

#[derive(Clone)]
pub(super) struct EditFileDiff {
    pub(super) path: String,
    pub(super) status: EditFileStatus,
    pub(super) note: String,
    /// A unified patch built from the parsed lines, ready for `DiffFile::parse`.
    pub(super) patch: String,
    pub(super) added: usize,
    pub(super) removed: usize,
    pub(super) truncated: bool,
    /// The tool supplied source coordinates, or the preview represents a whole file.
    has_source_line_numbers: bool,
}

pub(super) const MAX_EDIT_DIFF_LINES: usize = 400;
const MAX_EDIT_DIFF_BYTES: usize = 64 * 1024;

/// Count the whole change, but allocate only the displayed prefix.
#[derive(Default)]
pub(super) struct PreviewLines {
    lines: Vec<EditLine>,
    added: usize,
    removed: usize,
    seen: usize,
    bytes: usize,
    truncated: bool,
}

impl PreviewLines {
    fn push(&mut self, kind: EditLineKind, text: &str) {
        self.seen += 1;
        self.added += usize::from(kind == EditLineKind::Add);
        self.removed += usize::from(kind == EditLineKind::Remove);
        if self.lines.len() == MAX_EDIT_DIFF_LINES || self.bytes == MAX_EDIT_DIFF_BYTES {
            self.truncated = true;
            return;
        }
        let mut end = text.len().min(MAX_EDIT_DIFF_BYTES - self.bytes);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        self.truncated |= end < text.len();
        self.bytes += end;
        self.lines.push(edit_line(kind, &text[..end]));
        if end < text.len() {
            self.bytes = MAX_EDIT_DIFF_BYTES;
        }
    }

    fn text(&mut self, kind: EditLineKind, text: &str) {
        for line in text.lines() {
            self.push(kind, line);
        }
    }

    fn is_empty(&self) -> bool {
        self.seen == 0
    }

    fn finish(self, path: String, note: String, status: EditFileStatus) -> EditFileDiff {
        let mut diff = EditFileDiff::new(path, note, status, self.lines);
        diff.added = self.added;
        diff.removed = self.removed;
        diff.truncated |= self.truncated;
        diff
    }
}

impl EditFileDiff {
    pub(super) fn new(
        path: String,
        note: String,
        status: EditFileStatus,
        mut lines: Vec<EditLine>,
    ) -> Self {
        let truncated = lines.len() > MAX_EDIT_DIFF_LINES;
        lines.truncate(MAX_EDIT_DIFF_LINES);
        let added = lines
            .iter()
            .filter(|line| line.kind == EditLineKind::Add)
            .count();
        let removed = lines
            .iter()
            .filter(|line| line.kind == EditLineKind::Remove)
            .count();
        let has_source_line_numbers = status != EditFileStatus::Modified
            || lines
                .iter()
                .any(|line| line.kind == EditLineKind::Hunk && hunk_starts(&line.text).is_some());
        let patch = if lines.is_empty() {
            String::new()
        } else {
            synthesize_patch(&path, status, &lines)
        };
        Self {
            path,
            status,
            note,
            patch,
            added,
            removed,
            truncated,
            has_source_line_numbers,
        }
    }
}

/// Rewrites parsed lines as one unified patch. Real hunk headers keep their
/// original line numbers; generated markers are renumbered from the counters.
fn synthesize_patch(path: &str, status: EditFileStatus, lines: &[EditLine]) -> String {
    let mut patch = String::new();
    if status == EditFileStatus::Added {
        patch.push_str("--- /dev/null\n");
    } else {
        patch.push_str(&format!("--- a/{path}\n"));
    }
    if status == EditFileStatus::Deleted {
        patch.push_str("+++ /dev/null\n");
    } else {
        patch.push_str(&format!("+++ b/{path}\n"));
    }
    let mut old_pos = usize::from(status != EditFileStatus::Added);
    let mut new_pos = usize::from(status != EditFileStatus::Deleted);
    let mut header = None;
    let mut body = Vec::new();
    for line in lines {
        if line.kind == EditLineKind::Hunk {
            flush_hunk(&mut patch, &mut body, &mut old_pos, &mut new_pos, header);
            header = hunk_starts(&line.text);
        } else {
            body.push(line);
        }
    }
    flush_hunk(&mut patch, &mut body, &mut old_pos, &mut new_pos, header);
    patch
}

fn flush_hunk(
    patch: &mut String,
    body: &mut Vec<&EditLine>,
    old_pos: &mut usize,
    new_pos: &mut usize,
    header: Option<(usize, usize)>,
) {
    if body.is_empty() {
        return;
    }
    let old_count = body
        .iter()
        .filter(|line| line.kind != EditLineKind::Add)
        .count();
    let new_count = body
        .iter()
        .filter(|line| line.kind != EditLineKind::Remove)
        .count();
    if old_count == 0 && new_count == 0 {
        body.clear();
        return;
    }
    let (old_start, new_start) = header.unwrap_or((*old_pos, *new_pos));
    patch.push_str(&format!(
        "@@ -{old_start},{old_count} +{new_start},{new_count} @@\n"
    ));
    for line in body.drain(..) {
        patch.push(match line.kind {
            EditLineKind::Add => '+',
            EditLineKind::Remove => '-',
            _ => ' ',
        });
        patch.push_str(&line.text);
        patch.push('\n');
    }
    *old_pos = old_start.saturating_add(old_count);
    *new_pos = new_start.saturating_add(new_count);
}

fn hunk_starts(text: &str) -> Option<(usize, usize)> {
    let rest = text.strip_prefix("@@ -")?;
    let (old, rest) = digits(rest)?;
    let rest = match rest.strip_prefix(',') {
        Some(rest) => digits(rest)?.1,
        None => rest,
    };
    let rest = rest.strip_prefix(" +")?;
    let (new, _) = digits(rest)?;
    Some((old, new))
}

fn digits(text: &str) -> Option<(usize, &str)> {
    let end = text.find(|character: char| !character.is_ascii_digit())?;
    if end == 0 {
        return None;
    }
    Some((text[..end].parse().ok()?, &text[end..]))
}

pub(super) fn json_path(value: &serde_json::Value) -> Option<String> {
    ["file_path", "filePath", "path", "notebook_path"]
        .iter()
        .find_map(|key| value.get(*key).and_then(|value| value.as_str()))
        .map(str::to_string)
}

pub(super) fn edit_line(kind: EditLineKind, text: &str) -> EditLine {
    EditLine {
        kind,
        text: text.to_string(),
    }
}

fn parse_unified_patch(patch: &str, preview: bool) -> PreviewLines {
    let mut lines = PreviewLines::default();
    if !preview {
        lines.bytes = MAX_EDIT_DIFF_BYTES;
    }
    for raw in patch.lines() {
        if raw.starts_with("diff --git")
            || raw.starts_with("index ")
            || raw.starts_with("new file mode")
            || raw.starts_with("deleted file mode")
            || raw.starts_with("similarity index")
            || raw.starts_with("rename ")
            || raw.starts_with("--- ")
            || raw.starts_with("+++ ")
        {
            continue;
        }
        let (kind, text) = if raw.starts_with("@@") {
            (EditLineKind::Hunk, raw)
        } else if let Some(text) = raw.strip_prefix('+') {
            (EditLineKind::Add, text)
        } else if let Some(text) = raw.strip_prefix('-') {
            (EditLineKind::Remove, text)
        } else if raw.starts_with('\\') {
            continue;
        } else {
            (EditLineKind::Context, raw.strip_prefix(' ').unwrap_or(raw))
        };
        lines.push(kind, text);
    }
    lines
}

pub(super) fn codex_change_note(kind: &serde_json::Value) -> String {
    let name = kind.as_str().map(str::to_string).or_else(|| {
        kind.get("type")
            .and_then(|value| value.as_str())
            .map(str::to_string)
    });
    match name.as_deref() {
        Some("add") | Some("added") | Some("create") => {
            conduit::i18n::text_static("git_state.added").into()
        }
        Some("delete") | Some("deleted") | Some("remove") => {
            conduit::i18n::text_static("git_state.deleted").into()
        }
        Some("update") | Some("modified") | Some("edit") => {
            conduit::i18n::text_static("tools.update").into()
        }
        _ => String::new(),
    }
}

fn codex_edit_diffs(input: &str, detail: &str, preview_files: usize) -> Option<Vec<EditFileDiff>> {
    // `item/started` can carry an empty changes array before the patch is
    // applied; prefer whichever payload actually has changes.
    let changes = |text: &str| {
        serde_json::from_str::<Vec<serde_json::Value>>(text)
            .ok()
            .filter(|changes| !changes.is_empty())
    };
    let changes = changes(input).or_else(|| changes(detail))?;
    let mut files = Vec::new();
    for (index, change) in changes.iter().enumerate() {
        let path = json_path(change)
            .unwrap_or_else(|| conduit::i18n::text_static("tools.unknown_file").into());
        let note = codex_change_note(&change["kind"]);
        let mut lines = parse_unified_patch(
            change
                .get("diff")
                .and_then(|value| value.as_str())
                .unwrap_or(""),
            index < preview_files,
        );
        if lines.is_empty()
            && let Some(content) = change.get("content").and_then(|value| value.as_str())
        {
            lines.text(EditLineKind::Add, content);
        }
        if lines.is_empty() {
            continue;
        }
        let kind = change["kind"]
            .as_str()
            .or_else(|| change["kind"]["type"].as_str())
            .unwrap_or("");
        let status = match kind {
            "add" | "added" | "create" => EditFileStatus::Added,
            "delete" | "deleted" | "remove" => EditFileStatus::Deleted,
            _ => EditFileStatus::Modified,
        };
        files.push(lines.finish(path, note, status));
    }
    (!files.is_empty()).then_some(files)
}

pub(super) fn claude_edit_diffs(title: &str, input: &str) -> Option<Vec<EditFileDiff>> {
    let value: serde_json::Value = serde_json::from_str(input).ok()?;
    let path = json_path(&value)
        .unwrap_or_else(|| conduit::i18n::text_static("tools.unknown_file").into());
    let mut lines = PreviewLines::default();
    let mut note = String::new();
    match title {
        "Write" => {
            let content = value.get("content").and_then(|value| value.as_str())?;
            lines.text(EditLineKind::Add, content);
            note = conduit::i18n::text_static("tools.write").into();
        }
        "MultiEdit" => {
            let edits = value.get("edits").and_then(|value| value.as_array())?;
            for (index, edit) in edits.iter().enumerate() {
                lines.push(
                    EditLineKind::Hunk,
                    &conduit::i18n::format("tools.change", &[("arg0", format!("{}", index + 1))]),
                );
                for line in edit
                    .get("old_string")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .lines()
                {
                    lines.push(EditLineKind::Remove, line);
                }
                for line in edit
                    .get("new_string")
                    .and_then(|value| value.as_str())
                    .unwrap_or("")
                    .lines()
                {
                    lines.push(EditLineKind::Add, line);
                }
            }
            note = conduit::i18n::format("tools.changes", &[("arg0", format!("{}", edits.len()))]);
        }
        _ => {
            let old = value.get("old_string").and_then(|value| value.as_str())?;
            let new = value
                .get("new_string")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            if value
                .get("replace_all")
                .and_then(|value| value.as_bool())
                .unwrap_or(false)
            {
                note = conduit::i18n::text_static("tools.replace_all").into();
            }
            lines.push(
                EditLineKind::Hunk,
                conduit::i18n::text_static("tools.change_fc68b6"),
            );
            lines.text(EditLineKind::Remove, old);
            lines.text(EditLineKind::Add, new);
        }
    }
    if lines.is_empty() {
        return None;
    }
    let status = if title == "Write" {
        EditFileStatus::Added
    } else {
        EditFileStatus::Modified
    };
    Some(vec![lines.finish(path, note, status)])
}

pub(super) fn edit_tool_diffs(item: &ChatItem) -> Option<Vec<EditFileDiff>> {
    edit_tool_diffs_with_limit(item, 8)
}

pub(super) fn edit_tool_diffs_with_limit(
    item: &ChatItem,
    preview_files: usize,
) -> Option<Vec<EditFileDiff>> {
    if let Some(diffs) = opencode_edit_diffs(&item.detail, preview_files) {
        return Some(diffs);
    }
    if is_file_change_title(item.text.trim())
        || has_codex_file_changes(&item.input)
        || has_codex_file_changes(&item.detail)
    {
        return codex_edit_diffs(&item.input, &item.detail, preview_files);
    }
    match item.text.trim() {
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            claude_edit_diffs(item.text.trim(), &item.input)
        }
        _ => None,
    }
}

fn opencode_edit_diffs(detail: &str, preview_files: usize) -> Option<Vec<EditFileDiff>> {
    let value: serde_json::Value = serde_json::from_str(detail).ok()?;
    if value["acpKind"] != "edit" {
        return None;
    }
    let files = value["content"]
        .as_array()?
        .iter()
        .filter(|part| part["type"] == "diff")
        .enumerate()
        .filter_map(|(index, part)| {
            let old = part["oldText"].as_str()?;
            let new = part["newText"].as_str()?;
            let status = if old.is_empty() {
                EditFileStatus::Added
            } else if new.is_empty() {
                EditFileStatus::Deleted
            } else {
                EditFileStatus::Modified
            };
            let mut lines = PreviewLines::default();
            if index >= preview_files {
                lines.bytes = MAX_EDIT_DIFF_BYTES;
            }
            lines.push(EditLineKind::Hunk, "@@ OpenCode @@");
            lines.text(EditLineKind::Remove, old);
            lines.text(EditLineKind::Add, new);
            Some(
                lines.finish(
                    part["path"]
                        .as_str()
                        .unwrap_or(conduit::i18n::text_static("tools.unknown_file"))
                        .into(),
                    "OpenCode".into(),
                    status,
                ),
            )
        })
        .collect::<Vec<_>>();
    (!files.is_empty()).then_some(files)
}

/// Show at most this many code rows per file in the transcript.
const MAX_EDIT_DIFF_ROWS: usize = 12;

pub(super) fn edit_file_name(path: &str) -> SharedString {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_owned()
        .into()
}

pub(super) fn edit_file_preview_button(
    id: SharedString,
    session: u64,
    path: &str,
    app: WeakEntity<ConduitApp>,
) -> Button {
    let path = path.to_owned();
    let label = conduit::i18n::format(
        "tools.preview_file",
        &[("name", edit_file_name(&path).to_string())],
    );
    Button::new(id.clone())
        .debug_selector(move || id.to_string())
        .ghost()
        .small()
        .compact()
        .size(px(24.))
        .flex_shrink_0()
        .icon(FullIconName::Eye)
        .tooltip(label.clone())
        .accessibility_label(label)
        .cursor_pointer()
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            let _ = app.update(cx, |app, cx| {
                app.open_chat_file_beside(session, &path, window, cx);
            });
        })
}

pub(super) fn edit_file_badge(
    id: SharedString,
    session: u64,
    path: &str,
    app: WeakEntity<ConduitApp>,
) -> AnyElement {
    h_flex()
        .min_w_0()
        .flex_shrink_1()
        .max_w(px(180.))
        .gap_1()
        .px_1p5()
        .rounded(px(4.))
        .bg(rgb(palette().surface_strong))
        .text_size(px(10.))
        .text_color(rgb(palette().muted))
        .child(div().min_w_0().truncate().child(edit_file_name(path)))
        .child(edit_file_preview_button(id, session, path, app))
        .into_any_element()
}

pub(super) fn edit_diff_content(
    detail_key: &(u64, String),
    item: &ChatItem,
    scroll: &ScrollHandle,
    typography: &ChatTypography,
    diffs: &mut DiffCache,
    analysis: &mut tool_analysis::Cache,
    cx: &mut Context<ConduitApp>,
) -> (AnyElement, String) {
    let tool_id = format!("tool-{}-{}", detail_key.0, detail_key.1);
    let copy_text = String::new(); // Full input/output is formatted lazily by the copy action.
    let Some(value) = analysis.get(item, cx) else {
        return (
            div()
                .p_3()
                .child(conduit::i18n::text_static("tools.reading_changes"))
                .into_any_element(),
            copy_text,
        );
    };
    let files = &value.files;
    if files.is_empty() {
        let (content, copy) = tool_content(&tool_id, item, scroll, typography);
        if let Some(writes) = &value.writes {
            return (
                v_flex()
                    .w_full()
                    .min_w_0()
                    .child(command_write_content(detail_key, writes, cx))
                    .child(content)
                    .into_any_element(),
                copy,
            );
        }
        return (content, copy);
    }
    (
        edit_files_content(
            detail_key,
            &files.iter().collect::<Vec<_>>(),
            typography,
            diffs,
            cx,
        ),
        copy_text,
    )
}

/// A write-target list is not a diff. Keep the original command/output alongside
/// it, and don't offer synthesized patches or invented line counts.
pub(super) fn command_write_content(
    detail_key: &(u64, String),
    writes: &super::command_writes::Evidence,
    cx: &Context<ConduitApp>,
) -> AnyElement {
    let session = detail_key.0;
    let key = detail_key.1.clone();
    let selector = format!("command-write-targets-{session}-{key}");
    v_flex()
        .debug_selector(move || selector.clone())
        .w_full()
        .min_w_0()
        .p_3()
        .gap_2()
        .child(
            div()
                .text_size(px(11.))
                .text_color(rgb(palette().faint))
                .child(conduit::i18n::text_static(if writes.uncertain {
                    "tools.command_file_writes_uncertain"
                } else {
                    "tools.command_file_writes"
                })),
        )
        .children(writes.paths.iter().enumerate().map(|(index, path)| {
            h_flex()
                .w_full()
                .min_w_0()
                .gap_2()
                .child(edit_file_badge(
                    format!("command-write-{session}-{key}-{index}-{path}").into(),
                    session,
                    path,
                    cx.entity().downgrade(),
                ))
                .into_any_element()
        }))
        .into_any_element()
}

pub(super) fn edit_diff_counts(added: usize, removed: usize) -> impl IntoElement {
    h_flex()
        .gap_1()
        .flex_shrink_0()
        .text_size(px(12.))
        .child(
            div()
                .text_color(rgb(palette().diff_add_text))
                .child(format!("+{added}")),
        )
        .child(
            div()
                .text_color(rgb(palette().diff_remove_text))
                .child(format!("−{removed}")),
        )
}

/// Each recorded patch has its own viewport and copy action. Repeated paths
/// stay in their recorded order and retain separate scroll and selection state.
pub(super) fn edit_files_content(
    detail_key: &(u64, String),
    files: &[&EditFileDiff],
    typography: &ChatTypography,
    diffs: &mut DiffCache,
    cx: &mut Context<ConduitApp>,
) -> AnyElement {
    let session = detail_key.0;
    let tool = &detail_key.1;
    let app = cx.entity().downgrade();
    v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .children(files.iter().enumerate().map(|(index, file)| {
            let path: SharedString = SharedString::from(file.path.clone());
            let path_tooltip = if file.note.is_empty() {
                path.clone()
            } else {
                SharedString::from(format!("{path} · {}", file.note))
            };
            let preview =
                conduit::i18n::format("tools.preview_file", &[("name", path.to_string())]);
            let copy_label = conduit::i18n::text_static(if file.truncated {
                "tools.copy_diff_preview"
            } else {
                "tools.copy_diff"
            });
            let copy_id = SharedString::from(format!("edit-file-copy-{session}-{tool}-{index}"));
            let mut card = v_flex()
                .debug_selector({
                    let id = format!("edit-file-card-{session}-{tool}-{index}");
                    move || id.clone()
                })
                .w_full()
                .min_w_0()
                .overflow_hidden()
                .rounded(px(8.))
                .border_1()
                .border_color(rgb(palette().border))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .h(px(28.))
                        .px_2()
                        .gap_2()
                        .bg(rgb(palette().surface))
                        .border_b_1()
                        .border_color(rgb(palette().border))
                        .child(
                            Button::new(SharedString::from(format!(
                                "edit-file-preview-{session}-{tool}-{index}"
                            )))
                            .debug_selector({
                                let id = format!("edit-file-preview-{session}-{tool}-{index}");
                                move || id.clone()
                            })
                            .ghost()
                            .compact()
                            .h(px(24.))
                            .px_1()
                            .min_w_0()
                            .flex_shrink_1()
                            .tooltip(path_tooltip)
                            .accessibility_label(preview)
                            .cursor_pointer()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(12.))
                                    .text_color(rgb(palette().muted))
                                    .child(edit_file_name(&path)),
                            )
                            .on_click({
                                let app = app.clone();
                                move |_, window, cx| {
                                    let _ = app.update(cx, |app, cx| {
                                        app.open_chat_file_beside(session, &path, window, cx);
                                    });
                                }
                            }),
                        )
                        .child(edit_diff_counts(file.added, file.removed))
                        .when(file.truncated, |header| {
                            header.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.))
                                    .text_color(rgb(palette().warning_text))
                                    .child(conduit::i18n::text_static("tools.truncated")),
                            )
                        })
                        .child(div().flex_1())
                        .when(!file.patch.is_empty(), |header| {
                            let patch: SharedString = file.patch.clone().into();
                            header.child(
                                Button::new(copy_id.clone())
                                    .debug_selector(move || copy_id.to_string())
                                    .ghost()
                                    .compact()
                                    .size(px(22.))
                                    .flex_shrink_0()
                                    .icon(FullIconName::Copy)
                                    .tooltip(copy_label)
                                    .accessibility_label(copy_label)
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            patch.to_string(),
                                        ));
                                    }),
                            )
                        }),
                );
            let height = edit_diff_height(&file.patch, cx);
            let key = (session, tool.clone(), index);
            let body = if file.patch.is_empty() {
                div()
                    .px_2()
                    .py_1()
                    .text_size(px(11.))
                    .text_color(rgb(palette().muted))
                    .child(conduit::i18n::text_static("tools.diff_preview_unavailable"))
                    .into_any_element()
            } else if let Some(state) = diffs.state(&key, &file.patch, cx) {
                let id = format!("edit-file-diff-{session}-{tool}-{index}");
                div()
                    .debug_selector(move || id.clone())
                    .w_full()
                    .min_w_0()
                    .h(height)
                    .overflow_hidden()
                    .child(
                        Diff::new(&state)
                            .header_visible(false)
                            .line_number(file.has_source_line_numbers)
                            .syntax_highlight(typography.syntax_highlight)
                            .change_indicator(DiffChangeIndicator::Bars)
                            .hunk_separator(DiffHunkSeparator::LineInfo)
                            .soft_wrap(true)
                            .compact_unified(true),
                    )
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .min_w_0()
                    .max_h(height)
                    .overflow_hidden()
                    .p_2()
                    .font_family(typography.code_font.clone())
                    .text_size(px(typography.code_size))
                    .child(file.patch.clone())
                    .into_any_element()
            };
            card = card.child(body);
            card
        }))
        .into_any_element()
}

fn edit_diff_height(patch: &str, cx: &App) -> Pixels {
    let theme = gpui_kit::component::Theme::global(cx);
    let row_height = theme.font_size * (f32::from(theme.mono_font_size) / 16.) * 1.6;
    // Skip the file header and first hunk header. Later hunk headers may
    // display a separator a little taller than a line of code.
    row_height
        * patch
            .lines()
            .count()
            .saturating_sub(3)
            .clamp(1, MAX_EDIT_DIFF_ROWS) as f32
}

/// Use a block viewport around natural-height flex content. Constraining the
/// flex column itself lets its text children shrink and erases scroll overflow.
pub(super) fn tool_content(
    tool_id: &str,
    item: &ChatItem,
    scroll: &ScrollHandle,
    typography: &ChatTypography,
) -> (AnyElement, String) {
    if let Some(approval) = super::user_input::history(item) {
        return (
            super::user_input::history_content(tool_id, approval),
            super::user_input::history_text(approval),
        );
    }
    let input = format_tool_text(&item.input);
    let output = format_tool_text(&item.detail);
    let copy_text = conduit::i18n::format(
        "tools.input_output_result",
        &[("input", input.to_string()), ("output", output.to_string())],
    );
    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .p_3()
        .gap_2()
        .font_family(typography.code_font.clone())
        .text_size(px(typography.code_size))
        .line_height(relative(1.5))
        .text_color(rgb(palette().muted));
    for (section, label, text, empty) in [
        (
            "input",
            conduit::i18n::text_static("tools.input"),
            input,
            conduit::i18n::text_static("tools.no_input_provided"),
        ),
        (
            "output",
            conduit::i18n::text_static("tools.output_result"),
            output,
            if matches!(
                item.status,
                crate::message_status::ToolStatus::Running
                    | crate::message_status::ToolStatus::Output
            ) {
                conduit::i18n::text_static("tools.waiting_for_tool_output")
            } else {
                conduit::i18n::text_static("tools.no_output")
            },
        ),
    ] {
        content = content
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(palette().faint))
                    .child(label),
            )
            .child(
                div()
                    .w_full()
                    .min_w_0()
                    .child(gpui_kit::base::SelectableText::new(
                        SharedString::from(format!("{tool_id}-{section}")),
                        if text.trim().is_empty() {
                            empty.into()
                        } else {
                            text
                        },
                    )),
            );
    }
    let viewport = div()
        .id(SharedString::from(format!("{tool_id}-content")))
        .h(px(240.))
        .min_h_0()
        .flex_shrink_0()
        .w_full()
        .min_w_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        // GPUI otherwise delivers the same wheel event to the chat viewport.
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
        .relative()
        .child(content)
        .vertical_scrollbar(scroll)
        .into_any_element();
    (viewport, copy_text)
}

/// Shared expanded body for tool cards and compact activity rows.
pub(super) fn tool_detail_panel(
    detail_key: &(u64, String),
    item: &ChatItem,
    scroll: &ScrollHandle,
    typography: &ChatTypography,
    diffs: &mut DiffCache,
    analysis: &mut tool_analysis::Cache,
    cx: &mut Context<ConduitApp>,
) -> AnyElement {
    let tool_id = format!("tool-{}-{}", detail_key.0, detail_key.1);
    let dock_key = item.key.clone();
    let dock_session = detail_key.0;
    let edit = is_tool_edit(item);
    let (content, copy_text) = if edit {
        edit_diff_content(detail_key, item, scroll, typography, diffs, analysis, cx)
    } else {
        tool_content(&tool_id, item, scroll, typography)
    };
    let copy_item = item.clone();
    v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(8.))
        .when(super::user_input::history(item).is_none(), |panel| {
            panel
                .border_1()
                .border_color(rgb(palette().border))
                .bg(rgb(palette().surface))
        })
        .child(
            h_flex()
                .px_3()
                .pt_1()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_size(px(10.))
                        .text_color(rgb(palette().faint))
                        .child(if edit {
                            conduit::i18n::text_static("tools.code_changes")
                        } else if super::user_input::history(item).is_some() {
                            conduit::i18n::text_static("user_input.question_history")
                        } else {
                            conduit::i18n::text_static("tools.tool_call_content")
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("{tool_id}-dock")))
                        .ghost()
                        .small()
                        .compact()
                        .icon(gpui_kit::assets::IconName::PanelRight)
                        .tooltip(conduit::i18n::text_static(
                            "tools.view_tool_details_on_the_right",
                        ))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_tool_details(dock_session, &dock_key, window, cx);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("{tool_id}-copy")))
                        .ghost()
                        .small()
                        .compact()
                        .icon(gpui_kit::assets::IconName::Copy)
                        .tooltip(conduit::i18n::text_static("tools.copy_input_and_output"))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            let text = if edit {
                                conduit::i18n::format(
                                    "tools.input_output_result_eddfa0",
                                    &[
                                        ("arg0", format_tool_text(&copy_item.input).to_string()),
                                        ("arg1", format_tool_text(&copy_item.detail).to_string()),
                                    ],
                                )
                            } else {
                                copy_text.clone()
                            };
                            cx.write_to_clipboard(ClipboardItem::new_string(text))
                        }),
                ),
        )
        .child(content)
        .into_any_element()
}
