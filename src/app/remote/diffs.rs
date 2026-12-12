//! On-demand projections of immutable tool records. Never reads the working tree.
use super::*;
use crate::remote::diff::{self, File, Kind, Line, Snapshot, Target};
use sha2::{Digest, Sha256};

pub(super) fn withheld(item: &ChatItem) -> bool {
    item.approval
        .as_ref()
        .is_some_and(|approval| approval.questions.iter().any(|question| question.secret))
}

fn bounded(item: &ChatItem) -> bool {
    item.input.len().saturating_add(item.detail.len()) <= diff::MAX_INPUT_BYTES
        && item.text.len() <= 512
        && item.status.len() <= 128
        && item
            .approval
            .as_ref()
            .is_none_or(|approval| approval.status.len() <= 128)
        && !item.key.is_empty()
        && item.key.len() <= 1024
}

/// Cheap bounded candidate detection; the worker determines whether a patch exists.
pub(super) fn descriptor(item: &ChatItem) -> Value {
    if item.kind != ItemKind::Tool || withheld(item) {
        return Value::Null;
    }
    let named = matches!(
        item.text.trim(),
        "Edit"
            | "Write"
            | "MultiEdit"
            | "NotebookEdit"
            | "修改文件"
            | "编辑文件"
            | "fileChange"
            | "FileChange"
            | "file_change"
            | "apply_patch"
    );
    if !bounded(item) {
        return if named {
            json!({"version":1,"state":"too_large"})
        } else {
            Value::Null
        };
    }
    if !named
        && !item.input.trim_start().starts_with('[')
        && !item.detail.trim_start().starts_with('[')
        && !(item.detail.contains("\"acpKind\"")
            && item.detail.contains("\"oldText\"")
            && item.detail.contains("\"newText\""))
    {
        return Value::Null;
    }
    json!({"version":1,"state":"available","revision":revision(item)})
}

fn revision(item: &ChatItem) -> String {
    let mut hash = Sha256::new();
    hash.update(item.created_at.to_be_bytes());
    // Length separators prevent ambiguous concatenations. Hash raw records, not
    // the 8 KiB previews, so changes beyond the visible prefix invalidate a Diff.
    let approval = item
        .approval
        .as_ref()
        .map(|a| a.status.as_str())
        .unwrap_or_default();
    for value in [
        item.key.as_str(),
        item.text.as_str(),
        item.status.as_str(),
        item.input.as_str(),
        item.detail.as_str(),
        approval,
    ] {
        hash.update((value.len() as u64).to_be_bytes());
        hash.update(value.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn literal(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control() || *ch == '\t')
        .collect()
}

fn project(item: &ChatItem, target: &Target) -> Snapshot {
    let edits =
        crate::app::tools::edit_tool_diffs_with_limit(item, diff::MAX_FILES).unwrap_or_default();
    let mut result = Snapshot {
        version: 1,
        host_epoch: target.epoch.clone(),
        session_id: target.session.to_string(),
        message_id: target.message.clone(),
        revision: target.revision.clone(),
        truncated: edits.len() > diff::MAX_FILES,
        files: Vec::new(),
    };
    let mut bytes = serde_json::to_vec(&result).unwrap().len();
    for edit in edits.into_iter().take(diff::MAX_FILES) {
        let (path, path_truncated) = shortened(&edit.path, diff::MAX_PATH_BYTES);
        let mut file = File {
            path: literal(path),
            added: edit.added,
            removed: edit.removed,
            truncated: edit.truncated || path_truncated,
            lines: Vec::new(),
        };
        let mut text_bytes = 0;
        // The shared parser synthesizes two file headers. Do not expose its
        // synthetic coordinates as real file line numbers, especially for Edit.
        // A newline in a recorded path makes those headers ambiguous: withhold
        // that preview instead of presenting header-injected lines as changes.
        if edit.path.contains(['\r', '\n']) {
            file.truncated = true;
        } else {
            for raw in edit.patch.lines().skip(2) {
                if file.lines.len() == diff::MAX_LINES {
                    file.truncated = true;
                    break;
                }
                let (kind, body) = if raw.starts_with("@@") {
                    (Kind::Hunk, "")
                } else if let Some(body) = raw.strip_prefix('+') {
                    (Kind::Add, body)
                } else if let Some(body) = raw.strip_prefix('-') {
                    (Kind::Remove, body)
                } else {
                    (Kind::Context, raw.strip_prefix(' ').unwrap_or(raw))
                };
                let (body, clipped) = shortened(body, diff::MAX_FILE_BYTES - text_bytes);
                let body = literal(body);
                text_bytes += body.len();
                file.lines.push(Line { kind, text: body });
                if clipped {
                    file.truncated = true;
                    break;
                }
            }
        }
        let size = serde_json::to_vec(&file).unwrap().len() + 1;
        if bytes + size > diff::MAX_RESPONSE_BYTES {
            result.truncated = true;
            break;
        }
        bytes += size;
        result.files.push(file);
    }
    result
}

impl ConduitApp {
    fn remote_diff_item(&self, host: &Host, target: &Target) -> Result<ChatItem, Fault> {
        if target.epoch != host.epoch() {
            return Err(Fault::conflict(
                "The desktop restarted. Refresh the conversation.",
            ));
        }
        let session = self.remote_target(target.session)?;
        if !session.transcript.loaded {
            return Err(Fault::unavailable());
        }
        let item = session
            .messages
            .iter()
            .find(|item| item.key == target.message)
            .filter(|item| item.kind == ItemKind::Tool && !withheld(item))
            .ok_or_else(Fault::missing)?;
        if !bounded(item) {
            return Err(Fault::new(
                413,
                "diff_too_large",
                "View this tool record on the host desktop.",
            ));
        }
        if descriptor(item)["revision"].as_str() != Some(target.revision.as_str()) {
            return Err(Fault::conflict(
                "The tool record changed. Refresh the conversation.",
            ));
        }
        Ok(item.clone())
    }

    pub(super) fn remote_tool_diff(
        &mut self,
        host: &Host,
        device: std::sync::Arc<str>,
        target: Target,
        reply: tokio::sync::oneshot::Sender<Reply>,
        cx: &mut Context<Self>,
    ) {
        // Bound concurrent CPU/memory work independently of HTTP timeout slots.
        if self.remote.diff_jobs >= 2 {
            let _ = reply.send(Err(Fault::unavailable()));
            return;
        }
        let item = match self.remote_diff_item(host, &target) {
            Ok(item) => item,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        self.remote.diff_jobs += 1;
        let host = host.clone();
        let identity = item.identity();
        let worker = cx.background_executor().spawn(async move {
            let result = project(&item, &target);
            // Retain the exact immutable snapshot through the final identity check.
            (target, item, result)
        });
        cx.spawn(async move |this, cx| {
            let (target, _snapshot, result) = worker.await;
            let _ = this.update(cx, |app, _| {
                app.remote.diff_jobs = app.remote.diff_jobs.saturating_sub(1);
                if reply.is_closed() {
                    return;
                }
                let active = app.remote.server.as_ref().is_some_and(|server| {
                    server.host.epoch() == host.epoch() && server.host.active()
                });
                let result = if !active || !host.authorized(&device) {
                    Err(Fault::unavailable())
                } else {
                    host.device_scope(&device)
                        .ok_or_else(Fault::unavailable)
                        .and_then(|scope| app.remote_scope_session(&host, &scope, target.session))
                        .and_then(|()| app.remote_diff_item(&host, &target))
                        .and_then(|current| {
                            if !current.identity().ptr_eq(&identity) {
                                return Err(Fault::conflict(
                                    "The tool record changed. Refresh the conversation.",
                                ));
                            }
                            serde_json::to_value(result).map_err(|_| Fault::unavailable())
                        })
                };
                let _ = reply.send(result);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
