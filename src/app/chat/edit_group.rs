//! Consecutive file edits share one disclosure and one chronological diff viewer.
use super::*;

#[cfg(all(test, feature = "ui-tests"))]
mod tests;

fn status(items: &[ChatItem]) -> crate::message_status::ToolStatus {
    items
        .iter()
        .filter(|item| item.kind == ItemKind::Tool)
        .find(|item| tool_running(item))
        .or_else(|| items.iter().find(|item| tool_failed(item)))
        .or_else(|| {
            items
                .iter()
                .filter(|item| item.kind == ItemKind::Tool)
                .find(|item| !tool_succeeded(item))
        })
        .or_else(|| items.last())
        .map(|item| item.status.clone())
        .unwrap_or_default()
}

pub(super) fn card(
    session: u64,
    group: rows::Group,
    items: &[ChatItem],
    typography: &ChatTypography,
    (diffs, analysis): (&mut DiffCache, &mut tool_analysis::Cache),
    cx: &mut Context<ConduitApp>,
) -> AnyElement {
    let detail_key = (session, items[0].key.clone());
    let index = group.start;
    let values: Vec<_> = items
        .iter()
        .filter(|item| item.kind == ItemKind::Tool && is_tool_edit(item))
        .map(|item| (item, analysis.get_background(item, cx)))
        .collect();
    let loading = values.iter().any(|(_, value)| value.is_none());
    let files: Vec<_> = values
        .iter()
        .filter_map(|(_, value)| value.as_ref())
        .flat_map(|value| &value.files)
        .collect();
    let mut seen = HashSet::new();
    let paths: Vec<_> = values
        .iter()
        .filter_map(|(_, value)| value.as_ref())
        .flat_map(|value| {
            value.files.iter().map(|file| file.path.as_str()).chain(
                value
                    .writes
                    .iter()
                    .flat_map(|e| e.paths.iter().map(String::as_str)),
            )
        })
        .filter(|path| seen.insert(*path))
        .collect();
    // A run of repeated edits to one file can still occupy many viewports.
    let expanded = diffs.disclosures.get(&detail_key).map_or_else(
        || group.count == 1 && files.len() == 1 && !files[0].patch.is_empty(),
        |choice| choice.expanded,
    );
    let title = if paths.len() > 1 {
        conduit::i18n::format(
            "chat.edited_file_count",
            &[("count", paths.len().to_string())],
        )
    } else if files.is_empty() && !loading || group.running || group.failures > 0 {
        conduit::i18n::text_static("chat.edit_file").to_owned()
    } else {
        conduit::i18n::text_static("chat.edited_files").to_owned()
    };
    let chevron = |expanded, scale, offset, opacity| {
        div()
            .absolute()
            .size_full()
            .top(px(offset))
            .left_0()
            .flex()
            .items_center()
            .justify_center()
            .opacity(opacity)
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(12. * scale))
                .text_color(rgb(palette().faint)),
            )
            .into_any_element()
    };
    let arrow = if let Some(choice) = diffs.disclosures.get(&detail_key) {
        choice
            .icon
            .render("edit-chevron", expanded, 14., cx, chevron)
    } else {
        div()
            .relative()
            .size(px(14.))
            .flex_shrink_0()
            .child(chevron(expanded, 1., 0., 1.))
            .into_any_element()
    };
    let header = Button::new(SharedString::from(format!(
        "tool-{session}-{}-toggle",
        items[0].key
    )))
    .ghost()
    .compact()
    .h(px(26.))
    .px_1()
    .min_w_0()
    .flex_shrink_1()
    .cursor_pointer()
    .debug_selector(move || format!("edit-group-toggle-{session}-{index}"))
    .accessibility_label(conduit::i18n::format(
        "chat.tool_call",
        &[
            (
                "arg0",
                conduit::i18n::text_static(if expanded {
                    "chat.collapse"
                } else {
                    "chat.expand"
                })
                .to_owned(),
            ),
            ("arg1", title.clone()),
        ],
    ))
    .child(
        h_flex()
            .min_w_0()
            .gap_2()
            .child(
                Icon::new(FullIconName::Pencil)
                    .size(px(14.))
                    .flex_shrink_0()
                    .text_color(rgb(palette().muted)),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(rgb(palette().muted))
                    .child(title),
            )
            .child(arrow),
    )
    .on_click(cx.listener({
        let key = detail_key.clone();
        move |this, _, _, cx| {
            this.tool_diffs.toggle(key.clone(), expanded);
            this.remeasure_session_message(session, index, cx);
            cx.notify();
        }
    }));
    let mut heading = h_flex().w_full().min_w_0().gap_2().child(header);
    if !expanded {
        if !files.is_empty() {
            heading = heading.child(edit_diff_counts(
                files.iter().map(|file| file.added).sum(),
                files.iter().map(|file| file.removed).sum(),
            ));
        }
        // Keep quick file access separate from the disclosure button.
        heading = heading.children(paths.iter().take(2).enumerate().map(|(file_index, path)| {
            edit_file_badge(
                format!("edit-group-preview-{session}-{index}-{file_index}").into(),
                session,
                path,
                cx.entity().downgrade(),
            )
        }));
    }
    if group.running || group.failures > 0 || values.iter().any(|(item, _)| !tool_succeeded(item)) {
        heading = heading.child(
            div()
                .debug_selector(move || format!("tool-status-{session}-{index}"))
                .flex_shrink_0()
                .text_size(px(11.))
                .text_color(rgb(if group.failures > 0 && !group.running {
                    palette().danger_text
                } else {
                    palette().faint
                }))
                .child(status(items).label().to_string()),
        );
    }
    if group.count == 1 && expanded {
        let key = items[0].key.clone();
        let label = conduit::i18n::text_static("tools.view_tool_details_on_the_right");
        heading = heading.child(div().flex_1()).child(
            Button::new(SharedString::from(format!("tool-{session}-{key}-dock")))
                .ghost()
                .compact()
                .small()
                .icon(FullIconName::PanelRight)
                .tooltip(label)
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_tool_details(session, &key, window, cx);
                })),
        );
    }
    let mut card = v_flex().w_full().min_w_0().gap_1().child(heading);
    if expanded {
        let mut body = v_flex()
            .debug_selector(move || format!("edit-group-body-{session}-{index}"))
            .w_full()
            .min_w_0()
            .gap_2();
        if !files.is_empty() {
            body = body.child(edit_files_content(
                &detail_key,
                &files,
                typography,
                diffs,
                cx,
            ));
        }
        if loading {
            body = body.child(
                div()
                    .px_2()
                    .text_size(px(11.))
                    .text_color(rgb(palette().muted))
                    .child(conduit::i18n::text_static("tools.reading_changes")),
            );
        }
        // Unknown formats and failed calls keep their original input/output.
        for (item, value) in &values {
            if let Some(writes) = value.as_ref().and_then(|value| value.writes.as_ref()) {
                body = body.child(command_write_content(
                    &(session, item.key.clone()),
                    writes,
                    cx,
                ));
            }
            if value.as_ref().is_some_and(|value| value.files.is_empty()) || tool_failed(item) {
                body = body.child(
                    div()
                        .p_3()
                        .font_family(typography.code_font.clone())
                        .text_size(px(typography.code_size))
                        .child(gpui_kit::base::SelectableText::new(
                            SharedString::from(format!("edit-group-output-{session}-{}", item.key)),
                            conduit::i18n::format(
                                "tools.input_output_result",
                                &[
                                    ("input", format_tool_text(&item.input).to_string()),
                                    ("output", format_tool_text(&item.detail).to_string()),
                                ],
                            ),
                        )),
                );
            }
        }
        card = card.child(body);
    }
    card.into_any_element()
}
