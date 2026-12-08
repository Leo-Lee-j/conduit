//! Bounded transcript projections. Tool payloads are opt-in so older Web readers
//! keep their text-only pagination. No local paths are opened by this projection.
use super::*;
use crate::message_status::{ApprovalStatus, ToolStatus};

const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOOL_TEXT: usize = 8 * 1024;

pub(super) fn page(messages: &[ChatItem], before: Option<usize>, tools: bool) -> Value {
    let mut items = Vec::new();
    let mut cursor = before.unwrap_or(messages.len()).min(messages.len());
    let mut bytes = 0;
    while cursor > 0 && items.len() < remote::PAGE_SIZE {
        let index = cursor - 1;
        let Some(entry) = project(messages, index, tools) else {
            cursor = index;
            continue;
        };
        // Count serialized bytes, including JSON escapes. Leave the skipped
        // entry before the cursor so the next page cannot lose it.
        let size = entry.to_string().len();
        if !items.is_empty() && bytes + size > MAX_PAGE_BYTES {
            break;
        }
        bytes += size;
        items.push(entry);
        cursor = index;
    }
    items.reverse();
    json!({"items": items, "next_cursor": (cursor > 0).then(|| cursor.to_string()), "transcript_state": "ready"})
}

fn project(messages: &[ChatItem], index: usize, tools: bool) -> Option<Value> {
    let item = &messages[index];
    let kind = match item.kind {
        ItemKind::User => "user",
        ItemKind::Assistant => "assistant",
        ItemKind::Error => "error",
        ItemKind::Tool if tools => "tool",
        _ => return None,
    };
    let (preview, truncated) = match item.kind {
        ItemKind::Error => (
            "The engine reported an error. Check the desktop for details.",
            false,
        ),
        ItemKind::Tool => shortened(&item.text, 512),
        _ => shortened(&item.text, 32 * 1024),
    };
    let mut entry = json!({"id": item.key, "kind": kind, "text_preview": preview,
        "content_truncated": truncated, "created_at": item.created_at});
    if item.kind == ItemKind::Error {
        entry["error"] = remote_error(messages, index);
    } else if item.kind == ItemKind::Tool {
        entry["tool"] = tool(item);
    }
    Some(entry)
}

fn preview(value: &str) -> Value {
    // Truncate before formatting so a huge input/output cannot force unbounded
    // JSON pretty-printing on the UI thread. Bound the formatted result too.
    let (raw, truncated) = shortened(value, MAX_TOOL_TEXT);
    let formatted = crate::app::tools::format_tool_text(raw);
    let (text, formatted_truncated) = shortened(&formatted, MAX_TOOL_TEXT);
    json!({"text": text, "truncated": truncated || formatted_truncated})
}

fn tool(item: &ChatItem) -> Value {
    let state = match ToolStatus::from_wire(item.status.trim()) {
        ToolStatus::Running | ToolStatus::Output => "running",
        ToolStatus::Completed => "completed",
        ToolStatus::Failed => "failed",
        ToolStatus::Cancelled => "cancelled",
        ToolStatus::Interrupted => "interrupted",
        ToolStatus::Denied => "denied",
        ToolStatus::MissingResult => "missing_result",
        _ => "unknown",
    };
    let approval = item
        .approval
        .as_ref()
        .map(|approval| match approval.status {
            ApprovalStatus::Waiting => "waiting",
            ApprovalStatus::Allowed => "allowed",
            ApprovalStatus::Denied => "denied",
            ApprovalStatus::Answered => "answered",
            ApprovalStatus::Skipped => "skipped",
            ApprovalStatus::Cancelled => "cancelled",
            ApprovalStatus::Interrupted => "interrupted",
            _ => "unknown",
        });
    // Question records and their answers are not part of tool history. If the
    // transcript marks a question as secret, also withhold its raw tool payload.
    let withheld = item
        .approval
        .as_ref()
        .is_some_and(|approval| approval.questions.iter().any(|question| question.secret));
    json!({"version": 1, "state": state, "status": shortened(&item.status, 128).0,
        "approval": approval, "details_withheld": withheld,
        "input": preview(if withheld { "" } else { &item.input }),
        "output": preview(if withheld { "" } else { &item.detail })})
}

#[cfg(test)]
mod tests;
