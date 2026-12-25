//! Bounded transcript projections. Tool payloads are opt-in so older Web readers
//! keep their text-only pagination. No local paths are opened by this projection.
use super::*;
use crate::message_status::{ApprovalStatus, ToolStatus};

const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOOL_TEXT: usize = 8 * 1024;

/// Native controllers accept 4 MiB per response; keep the page well inside it.
const MAX_FULL_PAGE_BYTES: usize = 3 * 1024 * 1024;
const MAX_FULL_TEXT: usize = 1024 * 1024;
const MAX_FULL_TOOL: usize = 256 * 1024;
const MAX_FULL_FIELD: usize = 4 * 1024;
const MAX_FULL_QUESTIONS: usize = 32;
const MAX_FULL_OPTIONS: usize = 64;

pub(super) fn page(messages: &[ChatItem], before: Option<usize>, tools: bool, full: bool) -> Value {
    let limit = if full {
        MAX_FULL_PAGE_BYTES
    } else {
        MAX_PAGE_BYTES
    };
    let mut items = Vec::new();
    let mut cursor = before.unwrap_or(messages.len()).min(messages.len());
    let mut bytes = 0;
    while cursor > 0 && items.len() < remote::PAGE_SIZE {
        let index = cursor - 1;
        let entry = if full {
            full_entry(messages, index)
        } else {
            project(messages, index, tools)
        };
        let Some(entry) = entry else {
            cursor = index;
            continue;
        };
        // Count serialized bytes, including JSON escapes. Leave the skipped
        // entry before the cursor so the next page cannot lose it.
        let size = entry.to_string().len();
        if !items.is_empty() && bytes + size > limit {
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

/// The whole transcript item, bounded, for controllers that render it with the
/// desktop chat rows. Secret question answers and their tool payloads are
/// withheld exactly as in the preview projection.
fn full_entry(messages: &[ChatItem], index: usize) -> Option<Value> {
    let item = &messages[index];
    if item.key.is_empty() || item.key.len() > 1024 {
        return None;
    }
    let kind = match item.kind {
        ItemKind::User => "user",
        ItemKind::Assistant => "assistant",
        ItemKind::Reasoning => "reasoning",
        ItemKind::Tool => "tool",
        ItemKind::Notice => "notice",
        ItemKind::Error => "error",
    };
    // Escapes can multiply serialized size; tighten until the entry fits a page.
    let mut divisor = 1;
    loop {
        let (data, truncated) = bounded_item(item, divisor);
        let mut entry = json!({"id": item.key, "kind": kind,
            "text_preview": shortened(&data.text, 512).0, "content_truncated": truncated,
            "created_at": item.created_at, "item": data});
        if item.kind == ItemKind::Error {
            entry["error"] = remote_error(messages, index);
        } else if item.kind == ItemKind::Tool {
            entry["tool"] = tool(item);
        }
        if entry.to_string().len() <= MAX_FULL_PAGE_BYTES || divisor >= 256 {
            return Some(entry);
        }
        divisor *= 4;
    }
}

fn bounded_item(item: &ChatItem, divisor: usize) -> (crate::domain::ChatItemData, bool) {
    let mut data = crate::domain::ChatItemData::clone(item);
    let mut truncated = false;
    truncated |= cut(&mut data.text, MAX_FULL_TEXT / divisor);
    truncated |= cut(&mut data.input, MAX_FULL_TOOL / divisor);
    truncated |= cut(&mut data.detail, MAX_FULL_TOOL / divisor);
    if let Some(model) = data.model.as_mut() {
        truncated |= cut(model, 256);
    }
    let withheld = super::diffs::withheld(item);
    if withheld {
        data.input.clear();
        data.detail.clear();
    }
    if let Some(approval) = data.approval.as_mut() {
        truncated |= cut(&mut approval.request, MAX_FULL_TOOL / divisor);
        if approval.questions.len() > MAX_FULL_QUESTIONS {
            approval.questions.truncate(MAX_FULL_QUESTIONS);
            truncated = true;
        }
        for question in &mut approval.questions {
            if question.secret {
                question.answers.clear();
                question.selected.clear();
            }
            truncated |= cut(&mut question.id, MAX_FULL_FIELD);
            truncated |= cut(&mut question.header, MAX_FULL_FIELD);
            truncated |= cut(&mut question.question, MAX_FULL_FIELD);
            if question.options.len() > MAX_FULL_OPTIONS {
                question.options.truncate(MAX_FULL_OPTIONS);
                truncated = true;
            }
            question
                .selected
                .retain(|&index| index < question.options.len());
            for (label, description) in &mut question.options {
                truncated |= cut(label, MAX_FULL_FIELD);
                truncated |= cut(description, MAX_FULL_FIELD);
            }
            question.answers.truncate(MAX_FULL_OPTIONS);
            for answer in &mut question.answers {
                truncated |= cut(answer, MAX_FULL_FIELD);
            }
        }
    }
    (data, truncated)
}

fn cut(value: &mut String, limit: usize) -> bool {
    let (kept, cut) = shortened(value, limit);
    if cut {
        *value = kept.to_owned();
    }
    cut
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
    let withheld = super::diffs::withheld(item);
    json!({"version": 1, "state": state, "status": shortened(&item.status, 128).0,
        "approval": approval, "details_withheld": withheld, "diff": super::diffs::descriptor(item),
        "input": preview(if withheld { "" } else { &item.input }),
        "output": preview(if withheld { "" } else { &item.detail })})
}

#[cfg(test)]
mod tests;
