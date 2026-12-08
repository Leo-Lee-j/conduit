use super::*;
use crate::message_status::{ApprovalStatus, ToolStatus};

fn supported(item: &Value) -> bool {
    item["kind"] == "tool" && item["tool"]["version"] == 1
}

fn has_details(item: &Value) -> bool {
    supported(item)
        && item["tool"]["details_withheld"] != true
        && ["input", "output"].iter().any(|field| {
            item["tool"][field]["text"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
                || item["tool"][field]["truncated"] == true
        })
}

fn status_label(tool: &Value) -> String {
    let status = match tool["state"].as_str() {
        Some("running") => ToolStatus::Running,
        Some("completed") => ToolStatus::Completed,
        Some("failed") => ToolStatus::Failed,
        Some("cancelled") => ToolStatus::Cancelled,
        Some("interrupted") => ToolStatus::Interrupted,
        Some("denied") => ToolStatus::Denied,
        Some("missing_result") => ToolStatus::MissingResult,
        _ => {
            let raw = tool["status"].as_str().unwrap_or_default();
            return if raw.is_empty() {
                text("tool_unknown")
            } else {
                format!(
                    "{} · {}",
                    text("tool_unknown"),
                    crate::app::remote::shortened(raw, 128).0
                )
            };
        }
    };
    status.label().to_owned()
}

fn approval_label(tool: &Value) -> Option<String> {
    let status = match tool["approval"].as_str()? {
        "waiting" => ApprovalStatus::Waiting,
        "allowed" => ApprovalStatus::Allowed,
        "denied" => ApprovalStatus::Denied,
        "answered" => ApprovalStatus::Answered,
        "skipped" => ApprovalStatus::Skipped,
        "cancelled" => ApprovalStatus::Cancelled,
        "interrupted" => ApprovalStatus::Interrupted,
        _ => ApprovalStatus::Unspecified,
    };
    Some(format!(
        "{} · {}",
        text("tool_approval"),
        if status == ApprovalStatus::Unspecified {
            text("tool_unknown")
        } else {
            status.label().to_owned()
        }
    ))
}

impl History {
    fn toggle_tool(&mut self, id: &str) {
        if !self
            .items
            .iter()
            .any(|item| item["id"] == id && has_details(item))
        {
            return;
        }
        if !self.expanded_tools.remove(id) {
            self.expanded_tools.insert(id.to_owned());
        }
    }
}

impl RemoteReader {
    pub(super) fn render_tool(&self, item: &Value, cx: &Context<Self>) -> AnyElement {
        let id = item["id"].as_str().unwrap_or_default();
        let expanded = self.history.expanded_tools.contains(id);
        let tool = &item["tool"];
        let mut header = h_flex()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette().muted))
                    .child(text("tool")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .font_semibold()
                    .child(item["text_preview"].as_str().unwrap_or_default().to_owned()),
            );
        if supported(item) {
            header = header.child(div().text_xs().child(status_label(tool)));
        }
        if has_details(item) {
            let key = id.to_owned();
            let selector = format!("remote-tool-toggle-{id}");
            header = header.child(
                Button::new(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .small()
                    .ghost()
                    .label(text(if expanded {
                        "tool_collapse"
                    } else {
                        "tool_expand"
                    }))
                    .on_click(cx.listener(move |reader, _, _, cx| {
                        reader.history.toggle_tool(&key);
                        cx.notify();
                    })),
            );
        }
        let mut card = v_flex()
            .id(SharedString::from(format!("remote-tool-{id}")))
            .min_w_0()
            .p_2()
            .gap_2()
            .border_1()
            .border_color(rgb(palette().border))
            .rounded(px(6.))
            .child(header);
        if supported(item) {
            if let Some(approval) = approval_label(tool) {
                card = card.child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette().muted))
                        .child(approval),
                );
            }
            if tool["details_withheld"] == true {
                card = card.child(div().text_xs().child(text("tool_withheld")));
            } else if expanded {
                for field in ["input", "output"] {
                    let preview = &tool[field];
                    let value = preview["text"].as_str().unwrap_or_default();
                    if value.is_empty() && preview["truncated"] != true {
                        continue;
                    }
                    let selector = format!("remote-tool-detail-{id}-{field}");
                    // Selectable literal text, with no local file/terminal actions.
                    card = card.child(
                        v_flex()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_xs().text_color(rgb(palette().muted)).child(text(
                                if field == "input" {
                                    "tool_input"
                                } else {
                                    "tool_output"
                                },
                            )))
                            .child(
                                div()
                                    .debug_selector(move || selector.clone())
                                    .id(SharedString::from(format!(
                                        "remote-tool-scroll-{id}-{field}"
                                    )))
                                    .max_h(px(240.))
                                    .overflow_y_scroll()
                                    .whitespace_normal()
                                    .cursor_text()
                                    .child(gpui_kit::base::SelectableText::new(
                                        SharedString::from(format!(
                                            "remote-tool-text-{id}-{field}"
                                        )),
                                        value.to_owned(),
                                    )),
                            )
                            .when(preview["truncated"] == true, |section| {
                                section.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(palette().muted))
                                        .child(text("tool_truncated")),
                                )
                            }),
                    );
                }
            }
        } else {
            card = card.child(div().text_xs().child(text("tool_unsupported")));
        }
        if item["content_truncated"] == true {
            card = card.child(div().text_xs().child(text("tool_truncated")));
        }
        if let Some(diff) = self.render_diff(item, cx) {
            card = card.child(diff);
        }
        card.into_any_element()
    }
}

#[cfg(test)]
mod tests;
