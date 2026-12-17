//! A derived view of durable tool records. Restarting needs no second file store.
use super::*;
use crate::app::tools::{
    EditFileDiff, EditFileStatus, edit_file_name, edit_file_preview_button,
    edit_tool_diffs_with_limit,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
};

use crate::app::command_writes;

#[derive(Default)]
pub(super) struct Cache {
    sources: Vec<Weak<crate::domain::ChatItemData>>,
    locale: Option<conduit::i18n::Locale>,
    value: Option<Arc<Changes>>,
    task: Option<Task<()>>,
}

struct FileChange {
    status: EditFileStatus,
    added: usize,
    removed: usize,
    latest: Option<Arc<EditFileDiff>>,
    command_key: Option<String>,
    incomplete: bool,
    uncertain: bool,
}

#[derive(Default)]
struct Changes {
    files: BTreeMap<String, FileChange>,
    added: usize,
    removed: usize,
}

impl Changes {
    fn collect(messages: &[ChatItem], root: &str) -> Self {
        let mut changes = Self::default();
        // Windows short paths and directory aliases can differ from absolute
        // tool paths. Resolve only the workspace: recorded files may be deleted.
        let canonical_root = std::fs::canonicalize(root)
            .ok()
            .map(|path| path.to_string_lossy().into_owned());
        for item in messages {
            if item.kind != ItemKind::Tool {
                continue;
            }
            // Every listed file can open its preview, including files beyond the
            // eight inline previews retained by an ordinary tool card.
            let diffs = if tool_succeeded(item) && !tool_failed(item) {
                edit_tool_diffs_with_limit(item, usize::MAX).unwrap_or_default()
            } else {
                Vec::new()
            };
            if diffs.is_empty() {
                let evidence = command_writes::evidence(item, root).unwrap_or_default();
                for path in evidence.paths {
                    let mut path = workspace_relative_path(&path, Some(root));
                    if std::path::Path::new(&path).is_absolute()
                        && let Some(root) = canonical_root.as_deref()
                    {
                        path = workspace_relative_path(&path, Some(root));
                    }
                    // A failed script can leave partial writes, but candidate
                    // targets must never displace a previously recorded diff.
                    if evidence.uncertain && changes.files.contains_key(&path) {
                        continue;
                    }
                    let file = changes.files.entry(path).or_insert_with(|| FileChange {
                        status: EditFileStatus::Modified,
                        added: 0,
                        removed: 0,
                        latest: None,
                        command_key: None,
                        incomplete: true,
                        uncertain: evidence.uncertain,
                    });
                    // A later command supersedes the old preview. Keep the known
                    // totals, but never invent a diff or a zero-line change.
                    if file.status == EditFileStatus::Deleted {
                        file.status = EditFileStatus::Modified;
                    }
                    file.latest = None;
                    file.command_key = Some(item.key.clone());
                    file.incomplete = true;
                    file.uncertain = evidence.uncertain;
                }
            }
            for diff in diffs {
                let mut path = workspace_relative_path(&diff.path, Some(root));
                if std::path::Path::new(&path).is_absolute()
                    && let Some(root) = canonical_root.as_deref()
                {
                    path = workspace_relative_path(&diff.path, Some(root));
                }
                changes.added += diff.added;
                changes.removed += diff.removed;
                let diff = Arc::new(diff);
                let file = changes.files.entry(path).or_insert_with(|| FileChange {
                    status: diff.status,
                    added: 0,
                    removed: 0,
                    latest: Some(diff.clone()),
                    command_key: None,
                    incomplete: false,
                    uncertain: false,
                });
                // A file created in this conversation remains new after later edits.
                if file.status != EditFileStatus::Added || diff.status != EditFileStatus::Modified {
                    file.status = diff.status;
                }
                file.added += diff.added;
                file.removed += diff.removed;
                file.latest = Some(diff);
                file.command_key = None;
                file.uncertain = false;
            }
        }
        // Query the recorded paths in a batch: walking the current tree would
        // lose deleted files and history from earlier turns. This entire method
        // runs on the background executor, including the Git query.
        let paths: Vec<_> = changes
            .files
            .keys()
            .filter(|path| {
                let path = std::path::Path::new(path.as_str());
                !path.is_absolute()
                    && !path
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
            })
            .map(String::as_str)
            .collect();
        if let Ok(ignored) = crate::git::ignored_paths(std::path::Path::new(root), &paths) {
            changes.files.retain(|path, _| !ignored.contains(path));
            changes.added = changes.files.values().map(|file| file.added).sum();
            changes.removed = changes.files.values().map(|file| file.removed).sum();
        }
        changes
    }
}

pub(super) fn refresh(
    state: &Entity<Sections>,
    messages: &[ChatItem],
    root: &str,
    cx: &mut Context<ConduitApp>,
) {
    // Assistant streaming must not restart file analysis. Weak identities also let
    // cold transcripts leave memory without being retained by this panel.
    let tools: Vec<_> = messages
        .iter()
        .filter(|m| m.kind == ItemKind::Tool)
        .cloned()
        .collect();
    let locale = conduit::i18n::locale();
    let cache = &state.read(cx).files;
    if cache.locale.as_ref() == Some(&locale)
        && cache.sources.len() == tools.len()
        && cache
            .sources
            .iter()
            .zip(&tools)
            .all(|(a, b)| a.ptr_eq(&b.identity()))
    {
        return;
    }
    let sources = tools.iter().map(ChatItem::identity).collect();
    let weak = state.downgrade();
    let root = root.to_owned();
    let task = cx.spawn(async move |app, cx| {
        let value = cx
            .background_executor()
            .spawn(async move { Arc::new(Changes::collect(&tools, &root)) })
            .await;
        let _ = weak.update(cx, |state, _| {
            state.files.value = Some(value);
            state.files.task = None;
        });
        let _ = app.update(cx, |_, cx| cx.notify());
    });
    state.update(cx, |state, _| {
        state.files.sources = sources;
        state.files.locale = Some(locale);
        state.files.task = Some(task);
    });
}

pub(super) fn render(
    session: u64,
    loaded: bool,
    state: &Entity<Sections>,
    cx: &Context<ConduitApp>,
) -> impl IntoElement {
    let sections = state.read(cx);
    let changes = sections.files.value.as_deref();
    let loading = !loaded || sections.files.task.is_some();
    let summary = changes.map_or_else(
        || text("session_data.loading_history").into(),
        |changes| {
            let unknown = changes
                .files
                .values()
                .filter(|file| file.incomplete)
                .count();
            if unknown > 0 && changes.added == 0 && changes.removed == 0 {
                return conduit::i18n::format(
                    "session_data.files_summary_unknown",
                    &[("count", changes.files.len().to_string())],
                );
            }
            let summary = conduit::i18n::format(
                "session_data.files_summary",
                &[
                    ("count", changes.files.len().to_string()),
                    ("added", changes.added.to_string()),
                    ("removed", changes.removed.to_string()),
                ],
            );
            if unknown == 0 {
                summary
            } else {
                conduit::i18n::format(
                    "session_data.files_summary_incomplete",
                    &[("summary", summary), ("count", unknown.to_string())],
                )
            }
        },
    );
    let mut card = card()
        .id("session-data-files-card")
        .test_support()
        .debug_selector(|| "session-data-files-card".into())
        .child(section(
            "session-data-files-toggle",
            "session_data.files",
            summary,
            sections.files_expanded,
            state,
            |state| state.files_expanded = !state.files_expanded,
            cx,
        ));
    if !sections.files_expanded {
        return card;
    }
    let mut rows = disclosure_details().gap_1();
    if let Some(changes) = changes {
        if changes.files.is_empty() && !loading {
            rows = rows.child(caption(text("session_data.files_empty")));
        }
        for (index, (path, change)) in changes.files.iter().enumerate() {
            let (label, description, color) = if change.uncertain {
                ("?", "unconfirmed", palette().faint)
            } else {
                match change.status {
                    EditFileStatus::Added => ("N", "new", palette().diff_add_text),
                    EditFileStatus::Modified => ("C", "change", palette().highlight_text),
                    EditFileStatus::Deleted => ("D", "delete", palette().diff_remove_text),
                }
            };
            let diff = change.latest.clone();
            let command_key = change.command_key.clone();
            let hint = text(if change.uncertain {
                "session_data.files_open_uncertain_command"
            } else if diff.is_some() {
                "session_data.files_open_diff"
            } else {
                "session_data.files_open_command"
            });
            let counts = if change.uncertain {
                text("session_data.files_write_unconfirmed").to_string()
            } else if change.incomplete {
                text("session_data.files_counts_unknown").to_string()
            } else {
                format!("+{} -{}", change.added, change.removed)
            };
            let path = path.clone();
            let name = edit_file_name(&path);
            let preview = edit_file_preview_button(
                format!("session-data-file-preview-{session}-{index}").into(),
                session,
                &path,
                cx.entity().downgrade(),
            );
            rows = rows.child(
                Button::new(("session-data-file", index))
                    .debug_selector(move || format!("session-data-file-{index}"))
                    .ghost()
                    .w_full()
                    .min_w_0()
                    .h(px(32.))
                    .px_1()
                    .tooltip(format!("{} · {}\n{}", path, description, hint))
                    .accessibility_label(format!("{} · {} · {}", path, description, counts))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, event: &ClickEvent, window, cx| {
                        if event.click_count() == 2 || matches!(event, ClickEvent::Keyboard(_)) {
                            if let Some(diff) = &diff {
                                app.open_recorded_file_diff(
                                    session,
                                    path.clone(),
                                    (**diff).clone(),
                                    window,
                                    cx,
                                );
                            } else if let Some(key) = &command_key {
                                app.open_tool_details(session, key, window, cx);
                            }
                        }
                    }))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_1p5()
                            .child(
                                Icon::new(FullIconName::FileDiff)
                                    .size(px(12.))
                                    .text_color(rgb(palette().muted)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_left()
                                    .text_size(ui_text_size(12.))
                                    .child(name),
                            )
                            .child(
                                caption(label)
                                    .text_color(rgb(color))
                                    .px_1()
                                    .rounded(px(4.))
                                    .bg(rgb(color).opacity(0.1))
                                    .flex_shrink_0(),
                            )
                            .when(change.incomplete, |row| {
                                row.child(
                                    caption(counts.clone())
                                        .text_color(rgb(palette().muted))
                                        .flex_shrink_0(),
                                )
                            })
                            .when(!change.incomplete, |row| {
                                row.child(
                                    caption(format!("+{}", change.added))
                                        .text_color(rgb(palette().diff_add_text))
                                        .flex_shrink_0(),
                                )
                                .child(
                                    caption(format!("-{}", change.removed))
                                        .text_color(rgb(palette().diff_remove_text))
                                        .flex_shrink_0(),
                                )
                            })
                            .child(preview),
                    ),
            );
        }
    }
    if loading {
        rows = rows.child(caption(text("session_data.files_loading")));
    }
    card = card.child(
        div()
            .id("session-data-files-scroll")
            .test_support()
            .max_h(px(MAX_DETAILS_HEIGHT))
            .overflow_y_scroll()
            .track_scroll(&sections.files_scroll)
            .child(rows),
    );
    card
}

#[cfg(test)]
mod tests;
