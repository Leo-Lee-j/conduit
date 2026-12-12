use super::*;
use crate::remote::diff::{Kind, Snapshot};

pub(super) struct Preview {
    message: String,
    revision: String,
    sequence: u64,
    result: Option<Result<Snapshot, String>>,
    selected: usize,
}

fn descriptor(item: &Value) -> Option<&Value> {
    let value = &item["tool"]["diff"];
    (item["kind"] == "tool"
        && item["tool"]["version"] == 1
        && item["tool"]["details_withheld"] != true
        && value["version"] == 1)
        .then_some(value)
}

fn revision(item: &Value) -> Option<&str> {
    let value = descriptor(item)?;
    (value["state"] == "available")
        .then(|| value["revision"].as_str())
        .flatten()
        .filter(|value| value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

impl History {
    pub(super) fn prune_diff(&mut self) {
        if self.diff.as_ref().is_some_and(|preview| {
            !self.items.iter().any(|item| {
                item["id"] == preview.message && revision(item) == Some(preview.revision.as_str())
            })
        }) {
            self.diff = None;
        }
    }
}

impl RemoteReader {
    fn load_diff(&mut self, message: &str, cx: &mut Context<Self>) {
        if !self.open || self.detached {
            return;
        }
        let Some(epoch) = self.epoch.clone() else {
            return;
        };
        let Some(revision) = self
            .history
            .items
            .iter()
            .find(|item| item["id"] == message)
            .and_then(revision)
            .map(str::to_owned)
        else {
            return;
        };
        self.diff_sequence = self.diff_sequence.wrapping_add(1);
        let sequence = self.diff_sequence;
        self.history.diff = Some(Preview {
            message: message.to_owned(),
            revision: revision.clone(),
            sequence,
            result: None,
            selected: 0,
        });
        let (saved, id, message) = (self.saved.clone(), self.id.clone(), message.to_owned());
        let generation = self.generation;
        self._diff_request = cx.spawn(async move |this, cx| {
            let expected_epoch = epoch.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let client = saved.client().map_err(|e| e.to_string())?;
                    let token = saved.token()?;
                    client
                        .tool_diff(&id, &token, &epoch, &message, &revision)
                        .map_err(|error| match error {
                            crate::remote::client::Error::Http(409) => text("diff_stale"),
                            crate::remote::client::Error::Http(404) => text("diff_unavailable"),
                            crate::remote::client::Error::Http(413) => text("diff_too_large"),
                            _ => format!("{} · {error}", text("diff_failed")),
                        })
                })
                .await;
            let _ = this.update(cx, |reader, cx| {
                reader.finish_diff(sequence, generation, &expected_epoch, result);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn finish_diff(
        &mut self,
        sequence: u64,
        generation: u64,
        epoch: &str,
        result: Result<Snapshot, String>,
    ) {
        self.history.prune_diff();
        let Some(preview) = self
            .history
            .diff
            .as_mut()
            .filter(|preview| preview.sequence == sequence)
        else {
            return;
        };
        if !self.open || self.detached || self.epoch.as_deref() != Some(epoch) {
            self.history.diff = None;
            return;
        }
        preview.result = Some(if generation != self.generation {
            Err(text("diff_stale"))
        } else {
            result.and_then(|snapshot| {
                // The client checked schema and size on the background thread.
                if snapshot.version == 1
                    && snapshot.host_epoch == epoch
                    && snapshot.session_id == self.id
                    && snapshot.message_id == preview.message
                    && snapshot.revision == preview.revision
                {
                    Ok(snapshot)
                } else {
                    Err(text("invalid_response"))
                }
            })
        });
    }

    pub(super) fn render_diff(&self, item: &Value, cx: &Context<Self>) -> Option<AnyElement> {
        let capability = descriptor(item)?;
        if capability["state"] == "too_large" {
            return Some(
                div()
                    .text_xs()
                    .text_color(rgb(palette().muted))
                    .child(text("diff_too_large"))
                    .into_any_element(),
            );
        }
        revision(item)?;
        let id = item["id"].as_str()?;
        let preview = self
            .history
            .diff
            .as_ref()
            .filter(|preview| preview.message == id);
        let mut body = v_flex().min_w_0().gap_2();
        let key = id.to_owned();
        let selector = format!("remote-diff-toggle-{id}");
        body = body.child(
            Button::new(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .small()
                .ghost()
                .label(text(if preview.is_some() {
                    "diff_close"
                } else {
                    "diff_open"
                }))
                .disabled(self.epoch.is_none() || self.detached)
                .on_click(cx.listener(move |reader, _, _, cx| {
                    if reader
                        .history
                        .diff
                        .as_ref()
                        .is_some_and(|preview| preview.message == key)
                    {
                        reader.history.diff = None;
                        reader._diff_request = Task::ready(());
                        cx.notify();
                    } else {
                        reader.load_diff(&key, cx);
                    }
                })),
        );
        let Some(preview) = preview else {
            return Some(body.into_any_element());
        };
        body = body.child(
            div()
                .text_xs()
                .text_color(rgb(palette().muted))
                .child(text("diff_help")),
        );
        let snapshot = match &preview.result {
            None => return Some(body.child(text("diff_loading")).into_any_element()),
            Some(Err(error)) => {
                let key = id.to_owned();
                return Some(
                    body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette().danger_text))
                            .child(error.clone()),
                    )
                    .child(
                        Button::new(SharedString::from(format!("remote-diff-retry-{id}")))
                            .small()
                            .ghost()
                            .label(text("diff_retry"))
                            .on_click(
                                cx.listener(move |reader, _, _, cx| reader.load_diff(&key, cx)),
                            ),
                    )
                    .into_any_element(),
                );
            }
            Some(Ok(snapshot)) => snapshot,
        };
        if snapshot.files.is_empty() {
            return Some(body.child(text("diff_empty")).into_any_element());
        }
        let mut files = v_flex()
            .id(SharedString::from(format!("remote-diff-files-{id}")))
            .max_h(px(100.))
            .overflow_y_scroll()
            .gap_1();
        for (index, file) in snapshot.files.iter().enumerate() {
            let selector = format!("remote-diff-file-{id}-{index}");
            files = files.child(
                Button::new(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .small()
                    .ghost()
                    .label(format!("{}  +{} −{}", file.path, file.added, file.removed))
                    .disabled(index == preview.selected)
                    .on_click(cx.listener(move |reader, _, _, cx| {
                        if let Some(preview) = &mut reader.history.diff {
                            preview.selected = index;
                        }
                        cx.notify();
                    })),
            );
        }
        body = body.child(files);
        if snapshot.truncated {
            body = body.child(div().text_xs().child(text("diff_truncated")));
        }
        if let Some(file) = snapshot.files.get(preview.selected) {
            if file.truncated {
                body = body.child(div().text_xs().child(text("diff_truncated")));
            }
            let selector = format!("remote-diff-body-{id}-{}", preview.selected);
            let mut lines = v_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .min_w_0()
                .max_h(px(320.))
                .overflow_y_scroll()
                .p_2()
                .text_xs()
                .bg(rgb(palette().sidebar_bg));
            for (index, line) in file.lines.iter().enumerate() {
                let (color, prefix) = match line.kind {
                    Kind::Add => (palette().diff_add_text, "+"),
                    Kind::Remove => (palette().diff_remove_text, "−"),
                    Kind::Context => (palette().text, " "),
                    Kind::Hunk => (palette().muted, ""),
                };
                let value = if line.kind == Kind::Hunk {
                    text("diff_fragment")
                } else {
                    format!("{prefix}{}", line.text)
                };
                lines = lines.child(
                    div()
                        .min_w_0()
                        .whitespace_normal()
                        .cursor_text()
                        .text_color(rgb(color))
                        .child(gpui_kit::base::SelectableText::new(
                            SharedString::from(format!(
                                "remote-diff-line-{id}-{}-{index}",
                                preview.selected
                            )),
                            value,
                        )),
                );
            }
            body = body.child(lines);
        }
        Some(body.into_any_element())
    }
}

#[cfg(test)]
mod tests;
