//! Git sidebar, branch status, commit generation, and operations.

use super::*;

use super::git_state::GitFileOrder;
pub(super) use super::git_state::{GitChangeGroup, GitUi};
use gpui_kit::component::dialog::{DialogAction, DialogButtonProps, DialogClose, DialogFooter};
use gpui_kit::component::{checkbox::Checkbox, skeleton::Skeleton};
use std::collections::BTreeMap;

const INCOMING_FETCH_INTERVAL: Duration = Duration::from_secs(5 * 60);
const BRANCH_REFRESH_INTERVAL: Duration = Duration::from_secs(5 * 60);
const BACKGROUND_GIT_QUIET_PERIOD: Duration = Duration::from_secs(10);

fn rollback_selection_mark() -> AnyElement {
    div()
        .size(px(16.))
        .rounded_sm()
        .bg(rgb(palette().loading))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(IconName::Check)
                .size(px(12.))
                .text_color(rgb(palette().on_text)),
        )
        .into_any_element()
}

#[derive(Default)]
struct RollbackTreeNode {
    files: Vec<String>,
    directories: BTreeMap<String, RollbackTreeNode>,
}

fn rollback_tree_rows(
    node: &RollbackTreeNode,
    parent: &str,
    depth: usize,
    rows: &mut Vec<AnyElement>,
) {
    for (name, child) in &node.directories {
        let path = if parent.is_empty() {
            name.clone()
        } else {
            format!("{parent}/{name}")
        };
        rows.push(
            h_flex()
                .id(SharedString::from(format!("git-discard-dir-{path}")))
                .h(px(26.))
                .ml(px((depth * 18) as f32))
                .gap(px(6.))
                .items_center()
                .child(Icon::new(IconName::ChevronDown).size(px(12.)))
                .child(rollback_selection_mark())
                .child(Icon::new(FullIconName::Folder).small())
                .child(name.clone())
                .into_any_element(),
        );
        rollback_tree_rows(child, &path, depth + 1, rows);
    }
    for file in &node.files {
        let name = file.rsplit('/').next().unwrap_or(file);
        rows.push(
            h_flex()
                .id(SharedString::from(format!("git-discard-file-{file}")))
                .h(px(26.))
                .ml(px((depth * 18) as f32))
                .gap(px(6.))
                .items_center()
                .child(div().w(px(12.)))
                .child(rollback_selection_mark())
                .child(Icon::new(FullIconName::File).small())
                .child(name.to_owned())
                .into_any_element(),
        );
    }
}

impl ConduitApp {
    pub(super) fn git_send_operation(&self, path: &Path) -> Option<&GitOperation> {
        self.git.operation.as_ref().filter(|operation| {
            git::repository_scope(&operation.worktree) == git::repository_scope(path)
        })
    }

    pub(super) fn defer_background_git(&mut self, path: &Path) {
        let now = Instant::now();
        self.git
            .background_resume_at
            .retain(|_, until| *until > now);
        self.git.background_resume_at.insert(
            git::repository_scope(path),
            now + BACKGROUND_GIT_QUIET_PERIOD,
        );
    }

    fn background_git_ready(&self, path: &Path) -> bool {
        !self.worktree_has_runs(path)
            && self
                .git
                .background_resume_at
                .get(&git::repository_scope(path))
                .is_none_or(|until| Instant::now() >= *until)
    }

    pub(super) fn stop_git_operation(&mut self, cx: &mut Context<Self>) {
        if let Some(operation) = &self.git.operation {
            operation.probe.cancel();
            // Keep the operation and its interlocks until the worker reports
            // completion, including rollback and release of our index lock.
            self.git.auto_stage_after_refresh = false;
            cx.notify();
        }
    }

    pub(super) fn render_git_operation_progress(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(operation) = &self.git.operation else {
            return div().into_any_element();
        };
        let stopping = operation.probe.cancellation_requested();
        let label = if stopping {
            conduit::i18n::text_static("git.progress.stopping")
        } else {
            operation.probe.progress_label()
        };
        let detail = format!("{label} · {}", operation.probe.path.display());
        let tooltip = detail.clone();
        h_flex()
            .id("git-operation-progress")
            .debug_selector(|| "git-operation-progress".into())
            .w(px(220.))
            .min_w(px(110.))
            .max_w(px(240.))
            .flex_shrink(1.)
            .items_center()
            .gap_1()
            .tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
            })
            .child(
                div()
                    .id("git-operation-label")
                    .debug_selector(|| "git-operation-label".into())
                    .min_w_0()
                    .max_w(px(120.))
                    .flex_shrink(1.)
                    .text_size(ui_text_size(11.))
                    .text_color(rgb(palette().muted))
                    .truncate()
                    .child(label),
            )
            .child(
                h_flex()
                    .items_center()
                    .flex_1()
                    .gap_1()
                    .child(
                        div()
                            .id("git-operation-bar-container")
                            .debug_selector(|| "git-operation-bar".into())
                            .flex_1()
                            .child(
                                gpui_kit::component::progress::Progress::new("git-operation-bar")
                                    .loading(true)
                                    .xsmall()
                                    .w_full()
                                    .color(rgb(palette().activity_running))
                                    .accessibility_label(detail),
                            ),
                    )
                    .child(
                        Button::new("git-operation-stop")
                            .debug_selector(|| "git-operation-stop".into())
                            .small()
                            .compact()
                            .ghost()
                            .icon(IconName::Square)
                            .focus_ring(true)
                            .accessibility_label(conduit::i18n::text_static("git.progress.stop"))
                            .tooltip(conduit::i18n::text_static("git.progress.stop_hint"))
                            .disabled(stopping)
                            .on_click(cx.listener(|app, _, _, cx| app.stop_git_operation(cx))),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn selected_workspace_path(&self) -> Option<PathBuf> {
        self.selected_workspace
            .and_then(|index| self.store.workspaces.get(index))
            .map(|workspace| workspace.path.clone())
    }

    pub(super) fn ensure_commit_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        if self.git.drafts.contains_key(&path) {
            return;
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(conduit::i18n::text_static("git_ui.enter_a_commit_message"))
                .auto_grow(3, 3)
        });
        let subscription = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        let tag = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(conduit::i18n::text_static("git_ui.tag_optional_e_g_v1_2_3"))
        });
        let tag_subscription = cx.subscribe(&tag, |_, _, _: &InputEvent, cx| cx.notify());
        self.git.drafts.insert(
            path,
            CommitDraft {
                input,
                tag,
                _tag_subscription: tag_subscription,
                _subscription: subscription,
            },
        );
        cx.notify();
    }

    pub(super) fn git_feedback(
        &mut self,
        path: PathBuf,
        text: impl Into<String>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        self.git_notice(
            path,
            text,
            if error {
                NoticeLevel::Error
            } else {
                NoticeLevel::Info
            },
            if error {
                NoticePresentation::Toast
            } else {
                NoticePresentation::History
            },
            cx,
        );
    }

    pub(super) fn git_operation_started_feedback(
        &mut self,
        path: PathBuf,
        text: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        self.git_notice(path, text, NoticeLevel::Info, NoticePresentation::Toast, cx);
    }

    pub(super) fn git_result_feedback(
        &mut self,
        path: PathBuf,
        text: impl Into<String>,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        self.git_notice(
            path,
            text,
            if error {
                NoticeLevel::Error
            } else {
                NoticeLevel::Success
            },
            NoticePresentation::Toast,
            cx,
        );
    }

    fn git_commit_result_feedback(
        &mut self,
        path: PathBuf,
        text: impl Into<String>,
        committed: bool,
        error: bool,
        cx: &mut Context<Self>,
    ) {
        let (level, title) = match (committed, error) {
            (true, false) => (NoticeLevel::Success, "git.commit_succeeded"),
            (true, true) => (NoticeLevel::Warning, "git_ui.commit_follow_up_failed"),
            _ => (NoticeLevel::Error, "git_ui.commit_failed"),
        };
        self.notify_user(
            Notice::new(
                NoticeSource::Git,
                level,
                conduit::i18n::text_static(title),
                text,
            )
            .target(NoticeTarget::Workspace(path)),
            cx,
        );
    }

    fn git_notice(
        &mut self,
        path: PathBuf,
        text: impl Into<String>,
        level: NoticeLevel,
        presentation: NoticePresentation,
        cx: &mut Context<Self>,
    ) {
        self.notify_user(
            Notice::new(
                NoticeSource::Git,
                level,
                match level {
                    NoticeLevel::Error => conduit::i18n::text_static("git_ui.git_operation_failed"),
                    NoticeLevel::Success => {
                        conduit::i18n::text_static("git_ui.git_operation_completed")
                    }
                    _ => conduit::i18n::text_static("git_ui.git_notice"),
                },
                text,
            )
            .target(NoticeTarget::Workspace(path))
            .presentation(presentation),
            cx,
        );
    }

    pub(super) fn can_stage_files(&self) -> bool {
        self.writable
            && !self.closing
            && self.git.operation.is_none()
            && self.git.generation.is_none()
            && self.git.probe.is_none()
            && self.git.snapshot.is_some()
            && self
                .selected_workspace_path()
                .is_some_and(|path| !self.worktree_has_runs(&path))
    }

    fn highlight_git_file(
        &mut self,
        workspace: &Path,
        file: &str,
        additive: bool,
        cx: &mut Context<Self>,
    ) {
        if self.selected_workspace_path().as_deref() != Some(workspace) {
            return;
        }
        let selected = self
            .git
            .highlighted_files
            .entry(workspace.to_path_buf())
            .or_default();
        if additive {
            if !selected.remove(file) {
                selected.insert(file.to_owned());
            }
        } else {
            selected.clear();
            selected.insert(file.to_owned());
        }
        self.git
            .highlighted_file_anchor
            .insert(workspace.to_path_buf(), file.to_owned());
        cx.notify();
    }

    fn highlight_git_file_range(
        &mut self,
        workspace: &Path,
        file: &str,
        additive: bool,
        cx: &mut Context<Self>,
    ) {
        if self.selected_workspace_path().as_deref() != Some(workspace) {
            return;
        }
        let mut ordered_files = Vec::new();
        if let Some(snapshot) = &self.git.snapshot {
            for kind in GitChangeGroup::ALL {
                if self.git.collapsed_groups.contains(&(kind, None)) {
                    continue;
                }
                let mut files: Vec<_> = snapshot
                    .files
                    .iter()
                    .filter(|file| kind.contains(file))
                    .collect();
                if self.git.file_order == GitFileOrder::Review {
                    crate::review::risk::prioritize_changes(&mut files);
                }
                if self.git.file_order == GitFileOrder::Status && kind == GitChangeGroup::Changes {
                    for status in [
                        git::ChangeKind::Added,
                        git::ChangeKind::Modified,
                        git::ChangeKind::Deleted,
                    ] {
                        if !self.git.collapsed_groups.contains(&(kind, Some(status))) {
                            ordered_files.extend(
                                files
                                    .iter()
                                    .filter(|file| kind.change_kind(file) == status)
                                    .map(|file| &file.path),
                            );
                        }
                    }
                } else {
                    ordered_files.extend(files.iter().map(|file| &file.path));
                }
            }
        }
        let anchor = self
            .git
            .highlighted_file_anchor
            .entry(workspace.to_path_buf())
            .or_insert_with(|| file.to_owned())
            .clone();
        let Some(anchor_index) = ordered_files.iter().position(|path| *path == &anchor) else {
            self.highlight_git_file(workspace, file, additive, cx);
            return;
        };
        let Some(file_index) = ordered_files.iter().position(|path| *path == file) else {
            return;
        };
        let start = anchor_index.min(file_index);
        let end = anchor_index.max(file_index);
        let selected = self
            .git
            .highlighted_files
            .entry(workspace.to_path_buf())
            .or_default();
        if !additive {
            selected.clear();
        }
        selected.extend(
            ordered_files[start..=end]
                .iter()
                .map(|path| (*path).clone()),
        );
        cx.notify();
    }

    fn git_file_menu(
        &mut self,
        workspace: PathBuf,
        file: git::ChangedFile,
        menu: gpui_kit::component::menu::PopupMenu,
        cx: &mut Context<Self>,
    ) -> gpui_kit::component::menu::PopupMenu {
        if self.selected_workspace_path().as_ref() != Some(&workspace) {
            return menu;
        }
        if !self
            .git
            .highlighted_files
            .get(&workspace)
            .is_some_and(|set| set.contains(&file.path))
        {
            self.highlight_git_file(&workspace, &file.path, false, cx);
        }
        let files: Vec<_> = self.highlighted_git_files(&workspace).cloned().collect();
        let stage: Vec<_> = files
            .iter()
            .filter(|file| !file.conflicted() && (file.unstaged() || file.untracked()))
            .map(|file| file.path.clone())
            .collect();
        let unstage: Vec<_> = files
            .iter()
            .filter(|file| !file.conflicted() && file.staged())
            .map(|file| file.path.clone())
            .collect();
        let multiple = files.len() > 1;
        let can_stage = self.can_stage_files();
        let can_discard = can_stage
            && !files.is_empty()
            && files.iter().all(|file| !file.conflicted())
            && self
                .git
                .repository
                .as_ref()
                .is_none_or(|repo| repo.integration.is_none());
        let can_delete = self.can_delete_git_files(&workspace, &files);
        let can_untrack = self.can_untrack_git_files(&workspace, &files);
        let app = cx.entity();
        let stage_app = app.clone();
        let stage_workspace = workspace.clone();
        let unstage_app = app.clone();
        let unstage_workspace = workspace.clone();
        let discard_app = app.clone();
        let discard_workspace = workspace.clone();
        let discard_files = files.clone();
        let stash_app = app.clone();
        let stash_workspace = workspace.clone();
        let stash_files = files.clone();
        let untrack_app = app.clone();
        let untrack_workspace = workspace.clone();
        let untrack_files = files.clone();
        let can_stash = self.can_stash_files()
            && !files.is_empty()
            && files.iter().all(|file| !file.conflicted());
        menu.item(
            PopupMenuItem::new(if multiple {
                conduit::i18n::format(
                    "git_ui.stage_selected_files_640698",
                    &[("arg0", stage.len().to_string())],
                )
            } else {
                conduit::i18n::text_static("git_ui.stage").to_owned()
            })
            .icon(FullIconName::Plus)
            .disabled(!can_stage || stage.is_empty())
            .on_click(move |_, _, cx| {
                stage_app.update(cx, |this, cx| {
                    if this.selected_workspace_path().as_ref() == Some(&stage_workspace) {
                        this.stage_git_files(stage.clone(), cx);
                    }
                });
            }),
        )
        .item(
            PopupMenuItem::new(if multiple {
                conduit::i18n::format(
                    "git_ui.unstage_selected",
                    &[("arg0", unstage.len().to_string())],
                )
            } else {
                conduit::i18n::text_static("git_ui.unstage").to_owned()
            })
            .icon(FullIconName::Minus)
            .disabled(!can_stage || unstage.is_empty())
            .on_click(move |_, _, cx| {
                unstage_app.update(cx, |this, cx| {
                    if this.selected_workspace_path().as_ref() == Some(&unstage_workspace) {
                        this.unstage_git_files(unstage.clone(), cx);
                    }
                });
            }),
        )
        .item(
            PopupMenuItem::new(conduit::i18n::text_static("git.stash.action"))
                .icon(FullIconName::Archive)
                .disabled(!can_stash)
                .on_click(move |_, _, cx| {
                    stash_app.update(cx, |this, cx| {
                        if this.selected_workspace_path().as_ref() == Some(&stash_workspace) {
                            this.stash_git_files(stash_files.clone(), cx);
                        }
                    });
                }),
        )
        .separator()
        .item(
            PopupMenuItem::new(conduit::i18n::text_static(
                "git_ui.discard_file_changes_d200fe",
            ))
            .icon(FullIconName::Undo2)
            .disabled(!can_discard)
            .on_click(move |_, window, cx| {
                discard_app.update(cx, |this, cx| {
                    this.confirm_git_discard(
                        discard_workspace.clone(),
                        discard_files.clone(),
                        window,
                        cx,
                    );
                });
            }),
        )
        .item(
            PopupMenuItem::element(move |_, _| {
                div()
                    .debug_selector(|| "git-delete-files".into())
                    .text_color(rgb(palette().danger_text))
                    .child(conduit::i18n::text_static("git_ui.delete_files"))
            })
            .icon(Icon::new(FullIconName::Trash).text_color(rgb(palette().danger_text)))
            .disabled(!can_delete)
            .on_click(move |_, window, cx| {
                app.update(cx, |this, cx| {
                    this.confirm_git_delete(workspace.clone(), files.clone(), window, cx);
                });
            }),
        )
        .item(
            PopupMenuItem::new(conduit::i18n::text_static("git_ui.untrack_files"))
                .icon(FullIconName::Minus)
                .disabled(!can_untrack)
                .on_click(move |_, window, cx| {
                    untrack_app.update(cx, |this, cx| {
                        this.confirm_git_untrack(
                            untrack_workspace.clone(),
                            untrack_files.clone(),
                            window,
                            cx,
                        );
                    });
                }),
        )
    }

    fn can_delete_git_files(&self, workspace: &Path, files: &[git::ChangedFile]) -> bool {
        self.can_stage_files()
            && self.selected_workspace_path().as_deref() == Some(workspace)
            && self
                .git
                .repository
                .as_ref()
                .is_none_or(|repo| repo.integration.is_none())
            && !files.is_empty()
            && files.iter().all(|file| {
                !file.conflicted()
                    && match std::fs::symlink_metadata(workspace.join(&file.path)) {
                        Ok(meta) => !meta.is_dir(),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            file.index == 'D' || file.worktree == 'D'
                        }
                        Err(_) => false,
                    }
            })
    }

    fn can_untrack_git_files(&self, workspace: &Path, files: &[git::ChangedFile]) -> bool {
        self.can_stage_files()
            && self.selected_workspace_path().as_deref() == Some(workspace)
            && self
                .git
                .repository
                .as_ref()
                .is_none_or(|repo| repo.integration.is_none())
            && !files.is_empty()
            && files.iter().all(|file| {
                file.index != ' '
                    && file.index != '?'
                    && !file.conflicted()
                    && file.original.is_none()
                    && std::fs::symlink_metadata(workspace.join(&file.path))
                        .is_ok_and(|meta| !meta.is_dir())
            })
    }

    fn confirm_git_untrack(
        &mut self,
        workspace: PathBuf,
        files: Vec<git::ChangedFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_untrack_git_files(&workspace, &files) {
            return;
        }
        let target = self.git.snapshot.as_ref().unwrap().target.clone();
        let app = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let app = app.clone();
            let workspace = workspace.clone();
            let files = files.clone();
            let target = target.clone();
            let file_list = v_flex()
                .id("git-untrack-targets")
                .debug_selector(|| "git-untrack-targets".into())
                .w_full()
                .max_h(px(180.))
                .overflow_y_scroll()
                .px_2()
                .py_1()
                .gap(px(2.))
                .rounded_md()
                .border_1()
                .border_color(rgb(palette().border))
                .bg(rgb(palette().sidebar_bg))
                .text_color(rgb(palette().text))
                .text_size(ui_text_size(12.))
                .line_height(relative(1.35))
                .children(files.iter().map(|file| {
                    let path = file.path.clone();
                    div()
                        .debug_selector(move || format!("git-untrack-target-{path}"))
                        .flex_shrink_0()
                        .whitespace_normal()
                        .child(file.path.clone())
                }));
            dialog
                .confirm()
                .width(px(400.))
                .p_3()
                .gap_2()
                .text_size(ui_text_size(12.))
                .title(conduit::i18n::format(
                    "git_ui.untrack_files_targets",
                    &[("count", files.len().to_string())],
                ))
                .description(conduit::i18n::text_static("git_ui.untrack_files_confirm"))
                .child(file_list)
                .ok_text(conduit::i18n::text_static("git_ui.untrack_files"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(conduit::i18n::text_static("git_branches.cancel"))
                .on_ok(move |_, _, cx| {
                    app.update(cx, |this, cx| {
                        if !this.can_untrack_git_files(&workspace, &files) {
                            return false;
                        }
                        this.git.operation = Some(GitOperation {
                            worktree: git::worktree_root(&workspace),
                            probe: git::OperationProbe::start(
                                workspace.clone(),
                                git::Operation::UntrackFiles {
                                    files: files.clone(),
                                    target: target.clone(),
                                },
                            ),
                            draft: String::new(),
                            commit_push: None,
                            automatic_stage: false,
                            incoming_fetch: false,
                        });
                        this.git_feedback(
                            workspace.clone(),
                            conduit::i18n::text_static("git_ui.untracking_files"),
                            false,
                            cx,
                        );
                        true
                    })
                })
        });
    }

    fn highlighted_git_files(&self, workspace: &Path) -> impl Iterator<Item = &git::ChangedFile> {
        let selected = self.git.highlighted_files.get(workspace);
        self.git
            .snapshot
            .iter()
            .flat_map(|snapshot| &snapshot.files)
            .filter(move |file| selected.is_some_and(|paths| paths.contains(&file.path)))
    }

    fn copy_git_file_names(&self, cx: &mut Context<Self>) {
        let Some(workspace) = self.selected_workspace_path() else {
            return;
        };
        let names = self
            .highlighted_git_files(&workspace)
            .filter_map(|file| Path::new(&file.path).file_name()?.to_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !names.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(names));
        }
    }

    fn delete_highlighted_git_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(workspace) = self.selected_workspace_path() else {
            return;
        };
        let files = self.highlighted_git_files(&workspace).cloned().collect();
        self.confirm_git_delete(workspace, files, window, cx);
    }

    fn confirm_git_delete(
        &mut self,
        workspace: PathBuf,
        files: Vec<git::ChangedFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_delete_git_files(&workspace, &files) {
            return;
        }
        let target = self.git.snapshot.as_ref().unwrap().target.clone();
        let app = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let app = app.clone();
            let workspace = workspace.clone();
            let files = files.clone();
            let target = target.clone();
            let file_list = v_flex()
                .id("git-delete-targets")
                .debug_selector(|| "git-delete-targets".into())
                .w_full()
                .max_h(px(180.))
                .overflow_y_scroll()
                .px_2()
                .py_1()
                .gap(px(2.))
                .rounded_md()
                .border_1()
                .border_color(rgb(palette().border))
                .bg(rgb(palette().sidebar_bg))
                .text_color(rgb(palette().text))
                .text_size(ui_text_size(12.))
                .line_height(relative(1.35))
                .children(files.iter().map(|file| {
                    let path = file.path.clone();
                    div()
                        .debug_selector(move || format!("git-delete-target-{path}"))
                        .flex_shrink_0()
                        .whitespace_normal()
                        .child(file.path.clone())
                }));
            dialog
                .confirm()
                .width(px(400.))
                .p_3()
                .gap_2()
                .text_size(ui_text_size(12.))
                .title(conduit::i18n::format(
                    "git_ui.delete_files_targets",
                    &[("count", files.len().to_string())],
                ))
                .description(conduit::i18n::text_static("git_ui.delete_files_confirm"))
                .child(file_list)
                .ok_text(conduit::i18n::text_static("git_ui.confirm_delete_files"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(conduit::i18n::text_static("git_branches.cancel"))
                .on_ok(move |_, _, cx| {
                    app.update(cx, |this, cx| {
                        if !this.can_stage_files()
                            || this.selected_workspace_path().as_ref() != Some(&workspace)
                        {
                            return false;
                        }
                        this.git.operation = Some(GitOperation {
                            worktree: git::worktree_root(&workspace),
                            probe: git::OperationProbe::start(
                                workspace.clone(),
                                git::Operation::DeleteFiles {
                                    files: files.clone(),
                                    target: target.clone(),
                                },
                            ),
                            draft: String::new(),
                            commit_push: None,
                            automatic_stage: false,
                            incoming_fetch: false,
                        });
                        this.git_feedback(
                            workspace.clone(),
                            conduit::i18n::text_static("git_ui.deleting_files"),
                            false,
                            cx,
                        );
                        true
                    })
                })
        });
    }

    fn auto_stage_tracked_files(&mut self, cx: &mut Context<Self>) {
        if !self.can_stage_files() {
            // Keep the request until the current task or generation releases Git.
            return;
        }
        if self
            .selected_workspace_path()
            .is_none_or(|path| !self.background_git_ready(&path))
        {
            return;
        }
        // Attempt each refresh once, including failures and dirty submodules.
        self.git.auto_stage_after_refresh = false;
        if self.git.repository.as_ref().is_some_and(|repository| {
            repository.integration.is_some() || !repository.conflicts.is_empty()
        }) {
            return;
        }
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        let Some(snapshot) = &self.git.snapshot else {
            return;
        };
        // AA/DD are conflicts too, even though neither status column contains U.
        if snapshot.files.iter().any(|file| {
            file.index == 'U'
                || file.worktree == 'U'
                || matches!((file.index, file.worktree), ('A', 'A') | ('D', 'D'))
        }) {
            return;
        }
        let files: Vec<_> = snapshot
            .files
            .iter()
            // Refresh manually staged additions and rename/copy destinations
            // too. Intent-to-add has no staged content yet; the worker also
            // verifies exact index membership before writing.
            .filter(|file| file.unstaged() && file.index != '?' && file.worktree != 'A')
            .map(|file| file.path.clone())
            .collect();
        if files.is_empty() {
            return;
        }
        self.git.operation = Some(GitOperation {
            worktree: git::worktree_root(&path),
            probe: git::OperationProbe::start(
                path.clone(),
                git::Operation::StageTracked {
                    files,
                    target: snapshot.target.clone(),
                },
            ),
            draft: String::new(),
            commit_push: None,
            automatic_stage: true,
            incoming_fetch: false,
        });
        self.git_feedback(
            path,
            conduit::i18n::text_static("git_ui.automatically_staging_changes_to_tracked_files"),
            false,
            cx,
        );
    }

    pub(super) fn stage_git_files(&mut self, selected: Vec<String>, cx: &mut Context<Self>) {
        if !self.can_stage_files() {
            return;
        }
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        let Some(snapshot) = &self.git.snapshot else {
            return;
        };
        let mut files = vec![];
        for file in &snapshot.files {
            if selected.contains(&file.path)
                && !file.conflicted()
                && (file.unstaged() || file.untracked())
            {
                files.push(file.path.clone());
                if matches!(file.worktree, 'R' | 'C')
                    && let Some(original) = &file.original
                {
                    files.push(original.clone());
                }
            }
        }
        files.sort();
        files.dedup();
        if files.is_empty() {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.the_selected_files_have_no_unstaged_changes"),
                true,
                cx,
            );
            return;
        }
        let operation = git::Operation::Stage {
            files,
            target: snapshot.target.clone(),
        };
        self.git.operation = Some(GitOperation {
            worktree: git::worktree_root(&path),
            probe: git::OperationProbe::start(path.clone(), operation),
            draft: String::new(),
            commit_push: None,
            automatic_stage: false,
            incoming_fetch: false,
        });
        self.git_feedback(
            path,
            conduit::i18n::text_static("git_ui.staging_selected_files"),
            false,
            cx,
        );
    }

    pub(super) fn unstage_git_files(&mut self, selected: Vec<String>, cx: &mut Context<Self>) {
        if !self.can_stage_files() {
            return;
        }
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        let Some(snapshot) = &self.git.snapshot else {
            return;
        };
        let mut files = vec![];
        for file in &snapshot.files {
            if selected.contains(&file.path) && !file.conflicted() && file.staged() {
                files.push(file.path.clone());
                if let Some(original) = &file.original {
                    files.push(original.clone());
                }
            }
        }
        files.sort();
        files.dedup();
        if files.is_empty() {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.the_selected_files_have_no_staged_changes"),
                true,
                cx,
            );
            return;
        }
        let operation = git::Operation::Unstage {
            files,
            target: snapshot.target.clone(),
        };
        self.git.operation = Some(GitOperation {
            worktree: git::worktree_root(&path),
            probe: git::OperationProbe::start(path.clone(), operation),
            draft: String::new(),
            commit_push: None,
            automatic_stage: false,
            incoming_fetch: false,
        });
        self.git_feedback(
            path,
            conduit::i18n::text_static("git_ui.unstaging_selected_files"),
            false,
            cx,
        );
    }

    fn confirm_git_discard(
        &mut self,
        workspace: PathBuf,
        files: Vec<git::ChangedFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_stage_files() || self.selected_workspace_path().as_ref() != Some(&workspace) {
            return;
        }
        let Some(snapshot) = self.git.snapshot.as_ref() else {
            return;
        };
        if files.is_empty() || files.iter().any(|file| file.conflicted()) {
            return;
        }
        let target = snapshot.target.clone();
        let app = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let app = app.clone();
            let workspace = workspace.clone();
            let files = files.clone();
            let target = target.clone();
            let workspace_label = workspace
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| workspace.display().to_string());
            let mut tree = RollbackTreeNode::default();
            for file in &files {
                let mut parts = file
                    .path
                    .split('/')
                    .filter(|part| !part.is_empty())
                    .peekable();
                let mut node = &mut tree;
                while let Some(part) = parts.next() {
                    if parts.peek().is_some() {
                        node = node.directories.entry(part.to_owned()).or_default();
                    } else {
                        node.files.push(file.path.clone());
                    }
                }
            }
            let file_count = files.len();
            let operation_app = app.clone();
            let operation_workspace = workspace.clone();
            let operation_files = files.clone();
            let operation_target = target.clone();
            dialog
                .width(px(560.))
                .title(conduit::i18n::text_static("git_ui.rollback_changes"))
                .content(move |content, _, _| {
                    let mut path_rows = Vec::new();
                    rollback_tree_rows(&tree, "", 1, &mut path_rows);
                    let mut rows = vec![
                        h_flex()
                            .id("git-discard-workspace-row")
                            .h(px(26.))
                            .gap(px(6.))
                            .items_center()
                            .child(Icon::new(IconName::ChevronDown).size(px(12.)))
                            .child(rollback_selection_mark())
                            .child(Icon::new(FullIconName::Folder).small())
                            .child(workspace_label.clone())
                            .into_any_element(),
                    ];
                    rows.extend(path_rows);
                    let file_tree = v_flex()
                        .id("git-discard-targets")
                        .debug_selector(|| "git-discard-targets".into())
                        .w_full()
                        .h(px(250.))
                        .overflow_y_scroll()
                        .px_2()
                        .py_2()
                        .gap(px(1.))
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(palette().border))
                        .bg(rgb(palette().sidebar_bg))
                        .text_color(rgb(palette().text))
                        .text_size(ui_text_size(12.))
                        .children(rows);
                    content
                        .gap_2()
                        .child(file_tree)
                        .child(div().text_color(rgb(palette().loading)).child(
                            conduit::i18n::format(
                                "git_ui.rollback_file_count",
                                &[("count", file_count.to_string())],
                            ),
                        ))
                        .child(conduit::i18n::text_static(
                            "git_ui.rollback_changes_warning",
                        ))
                })
                .footer(
                    DialogFooter::new()
                        .child(DialogClose::new().trigger(|button| {
                            button
                                .outline()
                                .label(conduit::i18n::text_static("git_ui.close"))
                        }))
                        .child(
                            DialogAction::new().child(
                                Button::new("git-rollback-confirm")
                                    .primary()
                                    .label(conduit::i18n::text_static("git_ui.rollback")),
                            ),
                        ),
                )
                .button_props(DialogButtonProps::default().on_ok(move |_, _, cx| {
                    operation_app.update(cx, |this, cx| {
                        if !this.can_stage_files()
                            || this.selected_workspace_path().as_ref() != Some(&operation_workspace)
                        {
                            return false;
                        }
                        this.git.operation = Some(GitOperation {
                            worktree: git::worktree_root(&operation_workspace),
                            probe: git::OperationProbe::start(
                                operation_workspace.clone(),
                                git::Operation::DiscardFiles {
                                    files: operation_files.clone(),
                                    target: operation_target.clone(),
                                },
                            ),
                            draft: String::new(),
                            commit_push: None,
                            automatic_stage: false,
                            incoming_fetch: false,
                        });
                        this.git_feedback(
                            operation_workspace.clone(),
                            conduit::i18n::text_static("git_ui.discarding_file_changes"),
                            false,
                            cx,
                        );
                        true
                    })
                }))
        });
    }

    pub(super) fn git_staging_actions(
        &self,
        snapshot: &git::Snapshot,
        view: Entity<Self>,
    ) -> AnyElement {
        let path = self.selected_workspace_path().unwrap_or_default();
        let select_app = view.clone();
        let all_for_select: Vec<_> = snapshot
            .files
            .iter()
            .map(|file| file.path.clone())
            .collect();
        let all_selected = all_for_select.iter().all(|file| {
            self.git
                .selected_files
                .get(&path)
                .is_some_and(|set| set.contains(file))
        });
        let clean = snapshot.is_clean();
        let active_groups = GitChangeGroup::ALL.to_vec();
        let collapsed = active_groups
            .iter()
            .all(|kind| self.git.collapsed_groups.contains(&(*kind, None)));
        let file_order = self.git.file_order;
        let collapse_app = view.clone();
        // IntelliJ's commit toolbar acts on the highlighted row: show its diff
        // or roll it back.
        let highlighted: Vec<_> = snapshot
            .files
            .iter()
            .filter(|file| {
                self.git
                    .highlighted_files
                    .get(&path)
                    .is_some_and(|set| set.contains(&file.path))
            })
            .cloned()
            .collect();
        let single = (highlighted.len() == 1).then(|| highlighted[0].clone());
        let can_rollback = single.as_ref().is_some_and(|file| !file.conflicted())
            && self.can_stage_files()
            && self
                .git
                .repository
                .as_ref()
                .is_none_or(|repo| repo.integration.is_none());
        let pick_hint = conduit::i18n::text_static("git_ui.highlight_one_file");
        let diff_app = view.clone();
        let diff_file = single.clone();
        let diff_path = path.clone();
        let rollback_app = view.clone();
        let rollback_file = single.clone();
        let rollback_path = path.clone();
        let diff = Button::new("git-show-diff")
            .debug_selector(|| "git-show-diff".into())
            .ghost()
            .small()
            .compact()
            .icon(FullIconName::FileDiff)
            .tooltip(if single.is_some() {
                conduit::i18n::text_static("git_ui.show_diff")
            } else {
                pick_hint
            })
            .accessibility_label(conduit::i18n::text_static("git_ui.show_diff"))
            .disabled(single.is_none())
            .on_click(move |_, window, cx| {
                let Some(file) = diff_file.clone() else {
                    return;
                };
                diff_app.update(cx, |this, cx| {
                    if this.selected_workspace_path().as_ref() == Some(&diff_path) {
                        let conflicted = file.conflicted();
                        this.open_git_diff(file, window, cx);
                        if !conflicted {
                            this.set_active_diff_scope(git::FileDiffScope::All, window, cx);
                        }
                    }
                });
            });
        let rollback = Button::new("git-rollback")
            .debug_selector(|| "git-rollback".into())
            .ghost()
            .small()
            .compact()
            .icon(FullIconName::Undo2)
            .tooltip(if single.is_some() {
                conduit::i18n::text_static("git_ui.discard_file_changes_d200fe")
            } else {
                pick_hint
            })
            .accessibility_label(conduit::i18n::text_static("git_ui.discard_file_changes"))
            .disabled(!can_rollback)
            .on_click(move |_, window, cx| {
                let Some(file) = rollback_file.clone() else {
                    return;
                };
                rollback_app.update(cx, |this, cx| {
                    this.confirm_git_discard(rollback_path.clone(), vec![file], window, cx);
                });
            });
        let options = Button::new("git-group-options")
            .debug_selector(|| "git-group-options".into())
            .ghost()
            .small()
            .compact()
            .icon(IconName::Ellipsis)
            .tooltip(conduit::i18n::text_static("git_ui.more_actions"))
            .accessibility_label(conduit::i18n::text_static("git_ui.more_actions"))
            .dropdown_menu(move |mut menu, _, _| {
                let select_app = select_app.clone();
                let collapse_app = collapse_app.clone();
                let select_path = path.clone();
                let collapse_path = path.clone();
                let all_for_select = all_for_select.clone();
                let active_groups = active_groups.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(conduit::i18n::text_static(if all_selected {
                            "git_ui.deselect_all"
                        } else {
                            "git_ui.select_all_changed_files"
                        }))
                        .icon(FullIconName::ListChecks)
                        .disabled(clean)
                        .on_click(move |_, _, cx| {
                            select_app.update(cx, |this, cx| {
                                if this.selected_workspace_path().as_ref() != Some(&select_path) {
                                    return;
                                }
                                let set = this
                                    .git
                                    .selected_files
                                    .entry(select_path.clone())
                                    .or_default();
                                if all_selected {
                                    set.clear();
                                } else {
                                    set.extend(all_for_select.iter().cloned());
                                }
                                cx.notify();
                            });
                        }),
                    )
                    .separator()
                    .item(
                        PopupMenuItem::new(conduit::i18n::text_static(if collapsed {
                            "git_ui.expand_all_change_groups"
                        } else {
                            "git_ui.collapse_all_change_groups"
                        }))
                        .icon(if collapsed {
                            FullIconName::ChevronsUpDown
                        } else {
                            FullIconName::ChevronsDownUp
                        })
                        .on_click(move |_, _, cx| {
                            collapse_app.update(cx, |this, cx| {
                                if this.selected_workspace_path().as_ref() != Some(&collapse_path) {
                                    return;
                                }
                                if collapsed {
                                    this.git.collapsed_groups.clear();
                                } else {
                                    this.git
                                        .collapsed_groups
                                        .extend(active_groups.iter().map(|kind| (*kind, None)));
                                }
                                cx.notify();
                            });
                        }),
                    )
                    .separator();
                for (order, key) in [
                    (GitFileOrder::Path, "git.stash.sort_by_path"),
                    (GitFileOrder::Status, "git.stash.sort_by_kind"),
                    (GitFileOrder::Review, "review.order_first"),
                ] {
                    let app = view.clone();
                    let workspace = path.clone();
                    menu = menu.item(
                        PopupMenuItem::new(conduit::i18n::text_static(key))
                            .icon(FullIconName::ListFilter)
                            .checked(file_order == order)
                            .on_click(move |_, _, cx| {
                                app.update(cx, |this, cx| {
                                    if this.selected_workspace_path().as_ref() == Some(&workspace) {
                                        this.git.file_order = order;
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
                menu
            });
        h_flex()
            .flex_shrink_0()
            .items_center()
            .child(diff)
            .child(rollback)
            .child(options)
            .into_any_element()
    }

    /// Checked files that the commit will include, as they are on disk.
    fn checked_files<'a>(
        &self,
        path: &Path,
        snapshot: &'a git::Snapshot,
    ) -> Vec<&'a git::ChangedFile> {
        let selected = self.git.selected_files.get(path);
        snapshot
            .files
            .iter()
            .filter(|file| {
                !file.conflicted()
                    && (file.staged() || file.unstaged() || file.untracked())
                    && selected.is_some_and(|set| set.contains(&file.path))
            })
            .collect()
    }

    fn start_commit(&mut self, push: bool, cx: &mut Context<Self>) {
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        if self.closing
            || !self.writable
            || self.git.operation.is_some()
            || self.git.generation.is_some()
        {
            return;
        }
        if self.worktree_has_runs(&path) {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.wait_for_the_cli_task_to_finish"),
                true,
                cx,
            );
            return;
        }
        let Some(snapshot) = &self.git.snapshot else {
            return;
        };
        if self.git.probe.is_some() {
            return;
        }
        let selected = self.checked_files(&path, snapshot);
        if selected.is_empty() {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.select_files_to_commit"),
                true,
                cx,
            );
            return;
        }
        // Stage the worktree side of every checked file first, so the commit
        // matches the files on disk instead of an older staged portion.
        let mut stage = vec![];
        let mut files = vec![];
        for file in selected {
            if file.unstaged() || file.untracked() {
                stage.push(file.path.clone());
                if matches!(file.worktree, 'R' | 'C') {
                    stage.extend(file.original.iter().cloned());
                }
            }
            // A staged addition deleted on disk leaves nothing to commit.
            if !(file.index == 'A' && file.worktree == 'D') {
                files.push(file.path.clone());
            }
            if matches!(file.index, 'R') || matches!(file.worktree, 'R') {
                files.extend(file.original.iter().cloned());
            }
        }
        stage.sort();
        stage.dedup();
        files.sort();
        files.dedup();
        let message = self
            .git
            .drafts
            .get(&path)
            .map(|draft| draft.input.read(cx).value().to_string())
            .unwrap_or_default();
        if message.trim().is_empty() {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.enter_a_commit_message_or_generate_one"),
                true,
                cx,
            );
            return;
        }
        let tag = self
            .git
            .drafts
            .get(&path)
            .map(|draft| draft.tag.read(cx).value().to_string())
            .filter(|value| !value.is_empty());
        if let Some(name) = tag.as_deref()
            && self.git.remote_tags.get(&path).is_some_and(|remote| {
                snapshot.target.branch.as_ref() == Some(&remote.branch)
                    && remote.names.iter().any(|item| item == name)
            })
        {
            self.git_feedback(
                path,
                conduit::i18n::format(
                    "git_ui.the_last_query_found_tag_on_the",
                    &[("name", name.to_string())],
                ),
                true,
                cx,
            );
            return;
        }
        self.git.remote_tags_probe = None;
        let operation = git::Operation::Commit {
            stage,
            files: Some(files),
            message: message.clone(),
            target: snapshot.target.clone(),
            push,
            tag,
        };
        self.git.operation = Some(GitOperation {
            worktree: git::worktree_root(&path),
            probe: git::OperationProbe::start(path.clone(), operation),
            draft: message,
            commit_push: Some(push),
            automatic_stage: false,
            incoming_fetch: false,
        });
        self.git_feedback(
            path,
            if push {
                conduit::i18n::text_static("git_ui.committing_and_pushing")
            } else {
                conduit::i18n::text_static("git_ui.committing")
            },
            false,
            cx,
        );
    }

    fn refresh_remote_tags(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        if self.git.remote_tags_probe.is_some() {
            self.git.remote_tags_probe = None;
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.remote_tag_query_cancelled"),
                false,
                cx,
            );
            return;
        }
        if self.closing || self.git.operation.is_some() {
            return;
        }
        self.git.local_tags.remove(&path);
        self.refresh_git(cx);
        if self
            .git
            .repository
            .as_ref()
            .is_some_and(|repo| repo.remotes.is_empty())
        {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.refreshing_local_tag_cache"),
                false,
                cx,
            );
            return;
        }
        self.git.remote_tags_checked.insert(path.clone());
        self.git.remote_tags_probe = Some(git::RemoteTagsProbe::start(path.clone()));
        self.git_feedback(
            path,
            conduit::i18n::text_static("git_ui.refreshing_tag_cache"),
            false,
            cx,
        );
    }

    fn retry_tag(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        if self.closing
            || !self.writable
            || self.git.operation.is_some()
            || self.git.generation.is_some()
            || self.worktree_has_runs(&path)
        {
            return;
        }
        let Some(retry) = self.git.pending_tag_retry.get(&path).cloned() else {
            return;
        };
        self.git.remote_tags_probe = None;
        self.git.operation = Some(GitOperation {
            worktree: git::worktree_root(&path),
            probe: git::OperationProbe::start(path.clone(), git::Operation::RetryTag(retry)),
            draft: String::new(),
            commit_push: None,
            automatic_stage: false,
            incoming_fetch: false,
        });
        self.git_feedback(
            path,
            conduit::i18n::text_static("git_ui.retrying_tag_push"),
            false,
            cx,
        );
    }

    pub(super) fn incoming_commits(&self) -> Option<(usize, String)> {
        let repository = self.git.repository.as_ref()?;
        let count = repository.behind.filter(|count| *count > 0)?;
        let upstream = repository.upstream.as_ref()?;
        let mut tooltip = conduit::i18n::format(
            "git_log.tree.incoming_commits",
            &[("count", count.to_string()), ("upstream", upstream.clone())],
        );
        if self.store.git.auto_fetch_incoming
            && let Some(check) = &self.git.incoming_fetch
            && self.git.workspace.as_ref() == Some(&check.workspace)
            && repository.incoming_fetch_target().as_ref() == Some(&check.target)
        {
            if let Some(time) = check.last_success {
                tooltip.push('\n');
                tooltip.push_str(&conduit::i18n::format(
                    "git_log.tree.incoming_last_checked",
                    &[("time", time.format("%Y-%m-%d %H:%M").to_string())],
                ));
            }
            if check.failed {
                tooltip.push('\n');
                tooltip.push_str(conduit::i18n::text_static(
                    "git_log.tree.incoming_check_failed",
                ));
            }
        }
        Some((count, tooltip))
    }

    pub(super) fn pending_push_status(&self) -> Option<(usize, String)> {
        let repository = self
            .git
            .repository
            .as_ref()
            .filter(|repository| !repository.detached && repository.ahead > 0)?;
        let tooltip = match &repository.upstream {
            Some(upstream) => conduit::i18n::format(
                "git_ui.push_commits_to",
                &[
                    ("arg0", format!("{}", repository.ahead)),
                    ("arg1", upstream.to_string()),
                ],
            ),
            None => conduit::i18n::format(
                "git_ui.unpublished_local_commits_no_upstream_configured",
                &[("arg0", format!("{}", repository.ahead))],
            ),
        };
        Some((repository.ahead, tooltip))
    }

    pub(super) fn generate_commit_message(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        if self.closing
            || !self.writable
            || self.git.operation.is_some()
            || self.git.generation.is_some()
        {
            return;
        }
        if self.git.probe.is_some() {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.git_status_is_refreshing_try_generating_again"),
                true,
                cx,
            );
            return;
        }
        let Some(snapshot) = self.git.snapshot.as_ref() else {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.refresh_the_workspace_git_status_first"),
                true,
                cx,
            );
            return;
        };
        let selected = self.checked_files(&path, snapshot);
        if selected.is_empty() {
            self.git_feedback(
                path,
                conduit::i18n::text_static("git_ui.select_files_to_commit"),
                true,
                cx,
            );
            return;
        }
        // Git settings independently pin engine, provider and model; otherwise
        // follow the currently selected session.
        let (provider, model, route) = match self.generation_request(
            super::generation::GenerationKind::Git,
            self.selected_session,
        ) {
            Ok(selection) => selection,
            Err(error) => {
                self.git_feedback(
                    path,
                    conduit::i18n::format(
                        "git_ui.generation_provider_unavailable",
                        &[("error", format!("{:#}", error))],
                    ),
                    true,
                    cx,
                );
                return;
            }
        };
        let executable = match cli::resolve_for_launch(provider, &self.store.cli) {
            Ok(cli) => cli.path,
            Err(error) => {
                self.git_feedback(
                    path,
                    conduit::i18n::format(
                        "git_ui.unable_to_generate_commit_message",
                        &[("error", format!("{:#}", error))],
                    ),
                    true,
                    cx,
                );
                return;
            }
        };
        let original = self
            .git
            .drafts
            .get(&path)
            .map(|draft| draft.input.read(cx).value().to_string())
            .unwrap_or_default();
        let workspace = path.clone();
        let target = snapshot.target.clone();
        let files: Vec<_> = selected.into_iter().cloned().collect();
        let settings = self.store.git.clone();
        self.git.generation = Some(CommitGeneration {
            cancelled: false,
            path: path.clone(),
            runtime: ChatRuntime::start_text_with_prompt_in(
                provider,
                executable,
                move |cancel| {
                    let patch = git::generation_patch(&workspace, &target, &files, cancel)?;
                    let names: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
                    Ok(settings.generation_prompt(&names, &patch))
                },
                model,
                route,
                path.clone(),
            ),
            started: Instant::now(),
            original,
            last_diagnostic: None,
            parts: vec![],
            error: None,
            cleanup_error: None,
        });
        self.git_feedback(
            path,
            conduit::i18n::format(
                "git_ui.generating_commit_message_with",
                &[("arg0", provider.label().to_string())],
            ),
            false,
            cx,
        );
    }

    pub(super) fn poll_git_actions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ensure_commit_draft(window, cx);
        if self.git_navigation_open()
            && !self.closing
            && self.git.operation.is_none()
            && self.git.remote_tags_probe.is_none()
            && self
                .git
                .repository
                .as_ref()
                .is_some_and(|repo| !repo.remotes.is_empty())
            && let Some(path) = self.selected_workspace_path()
            && !self.git.remote_tags.contains_key(&path)
            && self.git.remote_tags_checked.insert(path.clone())
        {
            self.git.remote_tags_probe = Some(git::RemoteTagsProbe::start(path));
        }
        let remote_result =
            self.git
                .remote_tags_probe
                .as_ref()
                .and_then(|probe| match probe.events.try_recv() {
                    Ok(result) => Some((probe.path.clone(), result)),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((
                        probe.path.clone(),
                        Err(conduit::i18n::text_static("git_ui.remote_tag_reader_exited").into()),
                    )),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                });
        if let Some((path, result)) = remote_result {
            self.git.remote_tags_probe = None;
            if self.selected_workspace_path().as_ref() == Some(&path) {
                match result {
                    Ok(tags) => {
                        let count = tags.names.len();
                        let remote = tags.remote.clone();
                        self.git.remote_tags.insert(path.clone(), tags);
                        self.git_feedback(
                            path,
                            conduit::i18n::format(
                                "git_ui.read_remote_tags_from",
                                &[
                                    ("remote", remote.to_string()),
                                    ("count", format!("{}", count)),
                                ],
                            ),
                            false,
                            cx,
                        );
                    }
                    Err(error) => self.git_feedback(
                        path,
                        conduit::i18n::format(
                            "git_ui.failed_to_read_remote_tags",
                            &[("error", error.to_string())],
                        ),
                        true,
                        cx,
                    ),
                }
            }
        }
        let completed = self.git.operation.as_ref().and_then(|operation| {
            match operation.probe.events.try_recv() {
                Ok(result) => Some((result, true)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((
                    Err(conduit::i18n::text_static(
                        "git_ui.git_worker_exited_refresh_repository_status_to",
                    )
                    .into()),
                    false,
                )),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            }
        });
        if let Some((result, completed)) = completed {
            let operation = self.git.operation.take().unwrap();
            if !completed {
                let scope = git::repository_scope(&operation.worktree);
                for run in self.session_control.runs.values_mut() {
                    if let Some(pending) = &mut run.pending_save
                        && git::repository_scope(&run.worktree) == scope
                    {
                        pending.git_error = result.as_ref().err().cloned();
                    }
                }
            }
            if operation.incoming_fetch {
                let outcome = if result.is_ok() {
                    Some(true)
                } else if completed && operation.probe.cancellation_requested() {
                    // Yielding to a send is not a failed remote check.
                    None
                } else {
                    Some(false)
                };
                self.finish_incoming_fetch(operation.probe.path.clone(), outcome, cx);
                return;
            }
            let task_worktree = self.git.task_worktree.take();
            let task_cleanup = self.git.task_cleanup.take();
            let path = operation.probe.path.clone();
            if let Some(browser) = self.git.conflict_browsers.get(&path) {
                let error = match &result {
                    Ok(result) => result.error.clone(),
                    Err(error) => Some(error.clone()),
                };
                browser.update(cx, |browser, cx| browser.finished(error, window, cx));
            }
            match result {
                Ok(result) => {
                    if let Some(created) = result.parallel {
                        self.finish_trial(*created, operation.probe.cancellation_requested(), cx);
                    }
                    if let Some(created) = &result.worktree_created
                        && let Some(mut task) = task_worktree
                    {
                        task.origin = Some(task.workspace.clone());
                        task.workspace = created.clone();
                        task.id = 0;
                        task.sessions.clear();
                        task.status = crate::workflow::TaskStatus::Planned;
                        task.archived = false;
                        task.created_at = unix_now();
                        task.branch = None;
                        for criterion in &mut task.criteria {
                            criterion.done = false;
                        }
                        if let Err(error) = self.store.workflow.save_task(task) {
                            self.notify_feedback(
                                NoticeSource::Git,
                                NoticeLevel::Error,
                                error,
                                Some(NoticeTarget::Workspace(created.clone())),
                                cx,
                            );
                        }
                        self.persist();
                    }
                    if result.error.is_none()
                        && let Some(target) = task_cleanup
                        && let Some(index) =
                            self.store.workspaces.iter().position(|w| w.path == target)
                    {
                        self.remove_workspace(index, cx);
                    }
                    let tags_changed = result.retry_completed
                        || result.retry_tag.is_some()
                        || (result.committed
                            && self
                                .git
                                .drafts
                                .get(&path)
                                .is_some_and(|draft| !draft.tag.read(cx).value().is_empty()));
                    if tags_changed {
                        self.git.local_tags.remove(&path);
                        self.git.remote_tags.remove(&path);
                        self.git.remote_tags_checked.remove(&path);
                    }
                    if result.retry_completed {
                        self.git.pending_tag_retry.remove(&path);
                    }
                    if let Some(retry) = result.retry_tag.clone() {
                        self.git.pending_tag_retry.insert(path.clone(), retry);
                    }
                    if let Some(created) = &result.worktree_created
                        && !self
                            .store
                            .workspaces
                            .iter()
                            .any(|workspace| &workspace.path == created)
                    {
                        self.store.workspaces.push(Workspace {
                            path: created.clone(),
                            sessions: vec![],
                        });
                        self.persist();
                    }
                    if result.error.is_some()
                        && self.selected_workspace_path().as_ref() == Some(&path)
                        && !self.branch_navigation_open()
                    {
                        self.show_git_navigation(cx);
                    }
                    if result.committed
                        && let Some(draft) = self.git.drafts.get(&path)
                        && draft.input.read(cx).value().as_ref() == operation.draft
                    {
                        draft
                            .input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        if result.error.is_none() {
                            draft
                                .tag
                                .update(cx, |tag, cx| tag.set_value("", window, cx));
                        }
                    }
                    let text = match &result.error {
                        Some(error) if operation.commit_push.is_some() => {
                            format!("{}\n{}", result.message, error)
                        }
                        Some(error) => format!("{}：{}", result.message, error),
                        None => result.message,
                    };
                    if operation.automatic_stage {
                        self.git_feedback(path.clone(), text, result.error.is_some(), cx);
                    } else if operation.commit_push.is_some() {
                        self.git_commit_result_feedback(
                            path.clone(),
                            text,
                            result.committed,
                            result.error.is_some(),
                            cx,
                        );
                    } else {
                        self.git_result_feedback(path.clone(), text, result.error.is_some(), cx);
                    }
                }
                Err(error) => {
                    if operation.automatic_stage {
                        self.git_feedback(path.clone(), error, true, cx);
                    } else if operation.commit_push.is_some() {
                        self.git_commit_result_feedback(path.clone(), error, false, true, cx);
                    } else {
                        self.git_result_feedback(path.clone(), error, true, cx);
                    }
                }
            }
            if self.selected_workspace_path().as_ref() == Some(&path) {
                self.git.branch_probe = None;
                self.refresh_branches();
                self.refresh_git(cx);
                // Read back the operation result without immediately undoing an
                // explicit unstage or looping on an add failure/dirty submodule.
                // The next regular or manual refresh can auto-stage again.
                self.git.auto_stage_after_refresh = false;
            }
        }
        let mut generation_result = None;
        let mut cleanup_notice = None;
        if let Some(generation) = &mut self.git.generation {
            if generation.started.elapsed() > Duration::from_secs(120) && generation.error.is_none()
            {
                generation.error = Some(
                    conduit::i18n::text_static("git_ui.ai_generation_timed_out_please_retry")
                        .into(),
                );
                generation.runtime.cancel();
            }
            for _ in 0..1000 {
                let event = match generation.runtime.events.try_recv() {
                    Ok(event) => event,
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        generation_result = Some(Some(
                            generation
                                .error
                                .clone()
                                .or_else(|| generation.last_diagnostic.clone())
                                .unwrap_or_else(|| {
                                    conduit::i18n::text_static(
                                        "git_ui.ai_worker_exited_please_retry",
                                    )
                                    .into()
                                }),
                        ));
                        break;
                    }
                };
                match event {
                    Event::Text { key, text } => {
                        update_commit_text(&mut generation.parts, key, text, true)
                    }
                    Event::Delta { key, text } => {
                        update_commit_text(&mut generation.parts, key, text, false)
                    }
                    Event::Failure(error) => {
                        // A later successful reply may recover from this diagnostic.
                        generation.last_diagnostic = Some(error.diagnostic);
                    }
                    Event::CleanupBlocked(error) => {
                        generation.cleanup_error = Some(error.clone());
                        generation.error = Some(error.clone());
                        generation.runtime.cancel();
                        cleanup_notice = Some((generation.path.clone(), error));
                        self.closing = false;
                        cx.notify();
                    }
                    Event::Approval(approval) => {
                        generation.runtime.decide(approval.id, false);
                        generation.error = Some(
                            conduit::i18n::text_static(
                                "git_ui.ai_requested_tool_permission_and_was_stopped",
                            )
                            .into(),
                        );
                        generation.runtime.cancel();
                    }
                    Event::Tool { .. } | Event::ToolInput { .. } => {
                        generation.error = Some(
                            conduit::i18n::text_static(
                                "git_ui.ai_attempted_to_call_a_tool_generation",
                            )
                            .into(),
                        );
                        generation.runtime.cancel();
                    }
                    Event::Finished { error, cancelled } => {
                        generation.cancelled |=
                            cancelled && generation.error.is_none() && error.is_none();
                        generation_result =
                            Some(generation.error.clone().or(error).or_else(|| {
                                cancelled.then(|| {
                                    conduit::i18n::text_static("git_ui.generation_cancelled").into()
                                })
                            }));
                        break;
                    }
                    _ => {}
                }
                if generation
                    .parts
                    .iter()
                    .map(|(_, text)| text.len())
                    .sum::<usize>()
                    > 16 * 1024
                {
                    generation.error = Some(
                        conduit::i18n::text_static(
                            "git_ui.the_generated_commit_message_is_too_long",
                        )
                        .into(),
                    );
                    generation.runtime.cancel();
                }
            }
        }
        if let Some((path, error)) = cleanup_notice {
            self.git_feedback(path, error, true, cx);
        }
        if let Some(error) = generation_result {
            let generation = self.git.generation.take().unwrap();
            let text = generation
                .parts
                .into_iter()
                .map(|(_, text)| text)
                .collect::<Vec<_>>()
                .join("\n\n");
            let text = normalize_commit_message(&text);
            if generation.cleanup_error.is_some() {
                // Already delivered through the notification center when cleanup blocked.
            } else if generation.cancelled {
                self.git_feedback(
                    generation.path,
                    conduit::i18n::text_static("git_ui.generation_cancelled_draft_unchanged"),
                    false,
                    cx,
                );
            } else if let Some(error) = error {
                self.git_result_feedback(
                    generation.path,
                    conduit::i18n::format(
                        "git_ui.generation_failed",
                        &[
                            ("arg0", failure_summary(&error).to_string()),
                            ("arg1", failure_guidance(&error).to_string()),
                        ],
                    ),
                    true,
                    cx,
                );
            } else if text.trim().is_empty() {
                self.git_result_feedback(
                    generation.path,
                    generation
                        .last_diagnostic
                        .map(|error| {
                            conduit::i18n::format(
                                "git_ui.generation_failed",
                                &[
                                    ("arg0", failure_summary(&error).to_string()),
                                    ("arg1", failure_guidance(&error).to_string()),
                                ],
                            )
                        })
                        .unwrap_or_else(|| {
                            conduit::i18n::text_static(
                                "git_ui.ai_returned_no_commit_message_check_the",
                            )
                            .into()
                        }),
                    true,
                    cx,
                );
            } else if let Some(draft) = self.git.drafts.get(&generation.path) {
                if draft.input.read(cx).value().as_ref() == generation.original {
                    draft
                        .input
                        .update(cx, |input, cx| input.set_value(text.trim(), window, cx));
                    self.git_result_feedback(
                        generation.path,
                        conduit::i18n::text_static(
                            "git_ui.commit_message_generated_review_and_edit_it",
                        ),
                        false,
                        cx,
                    );
                } else {
                    self.git_result_feedback(
                        generation.path,
                        conduit::i18n::text_static("git_ui.the_draft_was_edited_and_was_not"),
                        true,
                        cx,
                    );
                }
            }
        }
    }

    pub(super) fn refresh_branches(&mut self) {
        if self.closing || self.git.branch_probe.is_some() {
            return;
        }
        self.git.last_branch_check = Instant::now();
        self.git.branch_probe = self.selected_workspace_path().map(BranchProbe::start);
    }

    pub(super) fn toggle_commit_generation(&mut self, cx: &mut Context<Self>) {
        let path = self.selected_workspace_path();
        if let Some(generation) = &mut self.git.generation {
            if path.as_ref() == Some(&generation.path) && !generation.cancelled {
                generation.cancelled = true;
                generation.runtime.cancel();
                cx.notify();
            }
        } else {
            self.generate_commit_message(cx);
        }
    }

    pub(super) fn commit_editor(&self, view: Entity<Self>, cx: &App) -> AnyElement {
        let Some(path) = self.selected_workspace_path() else {
            return div().into_any_element();
        };
        let Some(draft) = self.git.drafts.get(&path) else {
            return div().into_any_element();
        };
        let generating = self
            .git
            .generation
            .as_ref()
            .is_some_and(|generation| generation.path == path && !generation.cancelled);
        let stopping = self
            .git
            .generation
            .as_ref()
            .is_some_and(|generation| generation.path == path && generation.cancelled);
        let busy = self.git.operation.is_some() || self.git.generation.is_some();
        let commit_push = self
            .git
            .operation
            .as_ref()
            .filter(|operation| operation.probe.path == path)
            .and_then(|operation| operation.commit_push);
        let checked_count = self
            .git
            .snapshot
            .as_ref()
            .map_or(0, |snapshot| self.checked_files(&path, snapshot).len());
        let total_count = self.git.snapshot.as_ref().map_or(0, |snapshot| {
            snapshot
                .files
                .iter()
                .filter(|file| !file.conflicted())
                .count()
        });
        let blocked = if self.closing {
            Some(conduit::i18n::text_static("git_ui.closing_the_application"))
        } else if !self.writable {
            Some(conduit::i18n::text_static(
                "git_ui.application_data_is_read_only_resolve_the",
            ))
        } else if busy {
            Some(conduit::i18n::text_static(
                "git_ui.a_git_operation_or_ai_generation_is",
            ))
        } else if self.git.probe.is_some() {
            Some(conduit::i18n::text_static(
                "git_ui.refreshing_git_status_please_wait",
            ))
        } else if self
            .git
            .repository
            .as_ref()
            .is_some_and(|repository| repository.integration.is_some())
        {
            Some(conduit::i18n::text_static(
                "git_ui.a_merge_or_rebase_is_unfinished_resolve",
            ))
        } else if self.git.snapshot.is_none() {
            Some(conduit::i18n::text_static(
                "git_ui.git_status_has_not_loaded_refresh_to",
            ))
        } else if self
            .git
            .snapshot
            .as_ref()
            .is_some_and(|snapshot| snapshot.target.branch.is_none())
        {
            Some(conduit::i18n::text_static(
                "git_ui.head_is_detached_switch_to_or_create",
            ))
        } else if checked_count == 0 {
            Some(conduit::i18n::text_static("git_ui.select_files_to_commit"))
        } else {
            None
        };
        let can_generate = blocked.is_none();
        let commit_blocked = blocked
            .or_else(|| {
                self.worktree_has_runs(&path)
                    .then(|| conduit::i18n::text_static("git_ui.a_session_task_is_running_in_this"))
            })
            .or_else(|| {
                draft.input.read(cx).value().trim().is_empty().then_some(
                    conduit::i18n::text_static(
                        "git_ui.enter_a_commit_message_or_generate_one_c1c756",
                    ),
                )
            });
        let can_commit = commit_blocked.is_none();
        let generate_tip = if generating {
            conduit::i18n::text_static("git_ui.cancel_generation")
        } else if stopping {
            conduit::i18n::text_static("git.progress.stopping")
        } else {
            blocked.unwrap_or(conduit::i18n::text_static(
                "git_ui.generate_a_commit_message_using_the_configured",
            ))
        };
        let generate_app = view.clone();
        let commit_app = view.clone();
        let alternate_commit_app = view.clone();
        let tag_input = draft.tag.clone();
        let show_tag = self.git.tag_expanded.contains(&path)
            || !tag_input.read(cx).value().is_empty()
            || self.git.pending_tag_retry.contains_key(&path);
        // A typed tag or pending retry keeps the row visible until it is used.
        let tag_locked = !tag_input.read(cx).value().is_empty()
            || self.git.pending_tag_retry.contains_key(&path);
        let options_app = view.clone();
        let options_path = path.clone();
        let tag_for_generate = tag_input.clone();
        let local_tags = self.git.local_tags.get(&path).cloned().unwrap_or_default();
        let remote = self.git.remote_tags.get(&path);
        let remote_names = remote.map(|tags| tags.names.clone());
        let mut tags = local_tags.clone();
        if let Some(remote) = &remote_names {
            tags.extend(remote.iter().cloned());
        }
        tags.sort();
        tags.dedup();
        git::sort_tags(&mut tags);
        let candidate = git::next_tag(&tags, self.store.git.tag_increment, self.store.git.tag_step);
        let tag_query = tag_input.read(cx).value().to_lowercase();
        let local_set: std::collections::HashSet<_> =
            local_tags.iter().map(String::as_str).collect();
        let remote_set = remote_names.as_ref().map(|names| {
            names
                .iter()
                .map(String::as_str)
                .collect::<std::collections::HashSet<_>>()
        });
        // A draft for a new tag must not hide every existing tag in the menu.
        let has_matches = tags
            .iter()
            .any(|tag| tag.to_lowercase().contains(&tag_query));
        let filtered_tags: Vec<_> = tags
            .into_iter()
            .filter(|tag| !has_matches || tag.to_lowercase().contains(&tag_query))
            .take(100)
            .map(|tag| {
                let local = local_set.contains(tag.as_str());
                let status = match (&remote_set, local) {
                    (None, _) => conduit::i18n::text_static("git_ui.local_remote_not_queried"),
                    (Some(remote), true) if remote.contains(tag.as_str()) => {
                        conduit::i18n::text_static("git_ui.local_remote")
                    }
                    (Some(_), true) => conduit::i18n::text_static("git_ui.local_only"),
                    (Some(_), false) => conduit::i18n::text_static("git_ui.remote_only"),
                };
                (tag, status)
            })
            .collect();
        let refresh_app = view.clone();
        let refreshing_tags = self.git.remote_tags_probe.is_some();
        let tag_menu_input = tag_input.clone();
        let tag_row = h_flex()
            .w_full()
            .min_w_0()
            .h(px(30.))
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .child(
                div().flex_1().min_w_0().max_w(px(220.)).child(
                    Input::new(&tag_input)
                        .h(px(28.))
                        .text_size(ui_text_size(12.))
                        .aria_label("Git Tag")
                        .disabled(busy || self.closing || !self.writable),
                ),
            )
            .child(
                ChoicePicker::new("git-tag-list")
                    .debug_selector(|| "git-tag-list".into())
                    .ghost()
                    .w(px(32.))
                    .h(px(28.))
                    .menu_width(px(320.))
                    .tooltip(conduit::i18n::text_static(
                        "git_ui.view_existing_tags_up_to_100_type",
                    ))
                    .accessibility_label(conduit::i18n::text_static("git_ui.view_tags"))
                    .disabled(busy || self.closing || !self.writable)
                    .choices(move |mut list, _, cx| {
                        if filtered_tags.is_empty() {
                            list = list.item(
                                ChoiceItem::new(conduit::i18n::text_static(if refreshing_tags {
                                    "git_ui.loading_tags"
                                } else {
                                    "git_ui.no_tags_yet_enter_a_new_tag"
                                }))
                                .disabled(true),
                            );
                        }
                        for (tag, status) in filtered_tags {
                            let input = tag_menu_input.clone();
                            list = list.item(
                                ChoiceItem::new(tag.clone())
                                    .selector(format!("git-tag-option-{tag}"))
                                    .description(status)
                                    .checked(input.read(cx).value().as_str() == tag)
                                    .on_select(move |window, cx| {
                                        input.update(cx, |input, cx| {
                                            input.set_value(tag.clone(), window, cx)
                                        })
                                    }),
                            );
                        }
                        list
                    }),
            )
            .child(
                Button::new("git-tag-refresh-remote")
                    .debug_selector(|| "git-tag-refresh-remote".into())
                    .small()
                    .ghost()
                    .compact()
                    .icon(if refreshing_tags {
                        gpui_kit::assets::IconName::X
                    } else {
                        gpui_kit::assets::IconName::RefreshCw
                    })
                    .accessibility_label(if refreshing_tags {
                        conduit::i18n::text_static("git_ui.cancel_remote_tag_query")
                    } else {
                        conduit::i18n::text_static("git_ui.refresh_remote_tags")
                    })
                    .tooltip(if refreshing_tags {
                        conduit::i18n::text_static("git_ui.cancel_remote_tag_query")
                    } else {
                        conduit::i18n::text_static("git_ui.refresh_local_and_remote_tag_cache")
                    })
                    .disabled(self.closing || (busy && !refreshing_tags))
                    .on_click(move |_, _, cx| {
                        refresh_app.update(cx, |this, cx| this.refresh_remote_tags(cx))
                    }),
            )
            .child(
                Button::new("git-tag-generate")
                    .debug_selector(|| "git-tag-generate".into())
                    .small()
                    .ghost()
                    .label(conduit::i18n::text_static("git_ui.generate"))
                    .tooltip(conduit::i18n::text_static(
                        "git_ui.generate_the_next_version_from_known_local",
                    ))
                    .disabled(
                        busy || self.closing
                            || !self.writable
                            || candidate.is_err()
                            || self.git.probe.is_some()
                            || self.git.snapshot.is_none(),
                    )
                    .on_click(move |_, window, cx| {
                        if let Ok(tag) = &candidate {
                            tag_for_generate
                                .update(cx, |input, cx| input.set_value(tag.clone(), window, cx));
                        }
                    }),
            );
        let shortcut_app = view.clone();
        let mut editor = v_flex()
            .id("git-commit-editor")
            .debug_selector(|| "git-commit-editor".into())
            .key_context("GitCommitEditor")
            .on_action({
                let app = shortcut_app.clone();
                move |_: &CommitChanges, _, cx| {
                    app.update(cx, |this, cx| this.start_commit(false, cx))
                }
            })
            .on_action(move |_: &CommitAndPush, _, cx| {
                shortcut_app.update(cx, |this, cx| this.start_commit(true, cx))
            })
            .w_full()
            .h_full()
            .min_h_0()
            .min_w_0()
            .px_1()
            .pb_1()
            .gap_1()
            .child(
                h_flex()
                    .h(px(24.))
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new("git-generate-message")
                            .debug_selector(|| "git-generate-message".into())
                            .ghost()
                            .small()
                            .compact()
                            .size(px(24.))
                            .p_0()
                            .focus_ring(true)
                            .child(self.git.generation_icon.render(
                                "git-generation-icon",
                                generating,
                                16.,
                                cx,
                                |stop, scale, offset, opacity| {
                                    div()
                                        .absolute()
                                        .size_full()
                                        .left_0()
                                        .top(px(offset))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(opacity)
                                        .child(if stop {
                                            div()
                                                .size(px(10. * scale))
                                                .rounded(px(2.))
                                                .bg(rgb(palette().danger_text))
                                                .into_any_element()
                                        } else {
                                            Icon::new(FullIconName::Sparkles)
                                                .size(px(14. * scale))
                                                .into_any_element()
                                        })
                                        .into_any_element()
                                },
                            ))
                            .accessibility_label(conduit::i18n::text_static(if generating {
                                "git_ui.cancel_commit_message_generation"
                            } else {
                                "git_ui.generate_commit_message_with_ai"
                            }))
                            .tooltip(generate_tip)
                            .disabled(!generating && !can_generate)
                            .when(generating || can_generate, |button| button.cursor_pointer())
                            .on_click(move |_, _, cx| {
                                generate_app
                                    .update(cx, |this, cx| this.toggle_commit_generation(cx))
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .debug_selector(|| "git-commit-count".into())
                            .flex_shrink_0()
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(if checked_count > 0 {
                                palette().focus
                            } else {
                                palette().muted
                            }))
                            .child(conduit::i18n::format(
                                "git_ui.checked_of_total",
                                &[
                                    ("checked", checked_count.to_string()),
                                    ("total", total_count.to_string()),
                                ],
                            )),
                    ),
            )
            .child(
                v_flex()
                    .debug_selector(|| "git-commit-input".into())
                    .flex_1()
                    .min_h(px(40.))
                    .min_w_0()
                    .overflow_hidden()
                    .rounded(px(4.))
                    .bg(rgb(palette().surface))
                    .border_1()
                    .border_color(rgb(palette().border))
                    .when(generating, |input| {
                        input.child(
                            v_flex()
                                .debug_selector(|| "git-commit-skeleton".into())
                                .size_full()
                                .p_2()
                                .gap_2()
                                .children([0.82, 0.95, 0.6].into_iter().map(|width| {
                                    Skeleton::new()
                                        .h(px(10.))
                                        .w(relative(width))
                                        .rounded(px(3.))
                                        .flex_shrink_0()
                                })),
                        )
                    })
                    .when(!generating, |input| {
                        input.child(
                            div().size_full().min_h_0().child(
                                Textarea::new(&draft.input)
                                    .appearance(false)
                                    .bordered(false)
                                    .h(relative(1.))
                                    .text_size(ui_text_size(13.))
                                    .aria_label(conduit::i18n::text_static(
                                        "git_ui.git_commit_message",
                                    ))
                                    .disabled(
                                        self.closing
                                            || !self.writable
                                            || self.git.operation.as_ref().is_some_and(
                                                |operation| operation.probe.path == path,
                                            ),
                                    ),
                            ),
                        )
                    }),
            );
        if show_tag {
            editor = editor.child(tag_row);
        }
        if self.git.pending_tag_retry.contains_key(&path) {
            let mut row = h_flex()
                .w_full()
                .min_w_0()
                .h(px(24.))
                .flex_shrink_0()
                .gap_1()
                .items_center();
            if let Some(retry) = self.git.pending_tag_retry.get(&path) {
                let retry_app = view.clone();
                let tooltip = conduit::i18n::format(
                    "git_ui.push_only_to_ensure_the_remote_branch",
                    &[
                        ("arg0", retry.tag.to_string()),
                        (
                            "arg1",
                            (if retry.remote.is_empty() {
                                conduit::i18n::text_static("git_ui.current_upstream")
                            } else {
                                &retry.remote
                            })
                            .to_string(),
                        ),
                    ],
                );
                row = row.child(
                    Button::new("git-tag-retry")
                        .debug_selector(|| "git-tag-retry".into())
                        .small()
                        .ghost()
                        .compact()
                        .h(px(24.))
                        .icon(IconName::RefreshCw)
                        .accessibility_label(conduit::i18n::text_static("git_ui.retry_tag_push"))
                        .tooltip(tooltip)
                        .disabled(
                            busy || self.closing || !self.writable || self.worktree_has_runs(&path),
                        )
                        .on_click(move |_, _, cx| {
                            retry_app.update(cx, |this, cx| this.retry_tag(cx))
                        }),
                );
            }
            editor = editor.child(row);
        }
        editor
            .child(
                h_flex()
                    .debug_selector(|| "git-commit-actions".into())
                    .w_full()
                    .h(px(30.))
                    .flex_shrink_0()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("git-commit")
                            .debug_selector(|| "git-commit".into())
                            .label(conduit::i18n::text_static("files.commit"))
                            .tooltip(commit_blocked.map(str::to_owned).unwrap_or_else(|| {
                                conduit::i18n::format(
                                    "git_ui.commit_only_the_selected_staged_files_review",
                                    &[("checked_count", format!("{}", checked_count))],
                                )
                            }))
                            .primary()
                            .small()
                            .h(px(30.))
                            .disabled(!can_commit)
                            .loading(commit_push == Some(false))
                            .when(commit_push == Some(false), |button| {
                                button.icon(Spinner::new())
                            })
                            .when(can_commit, |button| button.cursor_pointer())
                            .on_click(move |_, _, cx| {
                                commit_app.update(cx, |this, cx| this.start_commit(false, cx))
                            }),
                    )
                    .child(
                        Button::new("git-commit-alternate")
                            .debug_selector(|| "git-commit-alternate".into())
                            .label(conduit::i18n::text_static("git_ui.commit_and_push"))
                            .small()
                            .h(px(30.))
                            .disabled(!can_commit)
                            .loading(commit_push == Some(true))
                            .when(commit_push == Some(true), |button| {
                                button.icon(Spinner::new())
                            })
                            .when(can_commit, |button| button.cursor_pointer())
                            .on_click(move |_, _, cx| {
                                alternate_commit_app
                                    .update(cx, |this, cx| this.start_commit(true, cx))
                            }),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("git-commit-options")
                            .debug_selector(|| "git-commit-options".into())
                            .ghost()
                            .small()
                            .compact()
                            .icon(FullIconName::EllipsisVertical)
                            .tooltip(conduit::i18n::text_static("git_ui.commit_options"))
                            .accessibility_label(conduit::i18n::text_static(
                                "git_ui.commit_options",
                            ))
                            .dropdown_menu(move |menu, _, _| {
                                let app = options_app.clone();
                                let workspace = options_path.clone();
                                menu.item(
                                    PopupMenuItem::new(conduit::i18n::text_static(
                                        "git_ui.release_tag",
                                    ))
                                    .icon(FullIconName::Tag)
                                    .checked(show_tag)
                                    .disabled(tag_locked)
                                    .on_click(
                                        move |_, _, cx| {
                                            app.update(cx, |this, cx| {
                                                if !this.git.tag_expanded.remove(&workspace) {
                                                    this.git.tag_expanded.insert(workspace.clone());
                                                }
                                                cx.notify();
                                            })
                                        },
                                    ),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn sync_git_workspace(&mut self, cx: &mut Context<Self>) {
        let path = self.selected_workspace_path();
        if self.git.workspace == path {
            return;
        }
        self.git.workspace = path;
        self.git.incoming_fetch = None;
        self.cancel_incoming_fetch();
        if let Some(probe) = self.git.remote_tags_probe.take()
            && !self.git.remote_tags.contains_key(&probe.path)
        {
            self.git.remote_tags_checked.remove(&probe.path);
        }
        self.git.branch_probe = None;
        self.git.repository = None;
        self.git.probe = None;
        self.git.auto_stage_after_refresh = false;
        self.git.snapshot = None;
        self.git.stash_probe = None;
        self.git.stashes = None;
        self.git.stash_error = None;
        self.clear_tree_git_status();
        self.git.error = None;
        self.refresh_branches();
        if self.git_navigation_open() {
            self.activate_git_navigation(cx);
        } else if self.git_status_visible() {
            self.refresh_git(cx);
        }
        cx.notify();
    }

    pub(super) fn poll_branches(&mut self, cx: &mut Context<Self>) {
        self.sync_git_workspace(cx);
        let update =
            self.git
                .branch_probe
                .as_ref()
                .and_then(|probe| match probe.events.try_recv() {
                    Ok(result) => Some((probe.path.clone(), result.ok())),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Some((probe.path.clone(), None))
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                });
        if let Some((path, repository)) = update {
            self.git.branch_probe = None;
            if self.selected_workspace_path().as_ref() != Some(&path) {
                return;
            }
            if let Some(repository) = &repository
                && let Some(check) = &self.git.incoming_fetch
                && repository.incoming_fetch_target().as_ref() != Some(&check.target)
            {
                self.cancel_incoming_fetch();
                self.git.incoming_fetch = None;
            }
            if self.git.repository != repository {
                let head_changed = self
                    .git
                    .repository
                    .as_ref()
                    .map(|repo| (&repo.current, repo.detached))
                    != repository
                        .as_ref()
                        .map(|repo| (&repo.current, repo.detached));
                let conflicts_changed = self
                    .git
                    .repository
                    .as_ref()
                    .map(|r| r.conflicts.as_slice())
                    .unwrap_or_default()
                    != repository
                        .as_ref()
                        .map(|r| r.conflicts.as_slice())
                        .unwrap_or_default();
                self.git.repository = repository;
                if ((head_changed && self.git_status_visible()) || conflicts_changed)
                    && !self.git_navigation_open()
                    && self.git.probe.is_none()
                {
                    self.refresh_git(cx);
                }
                cx.notify();
            }
        }
        // Pick up changes made in an external terminal, even with the dock closed.
        if self.git.last_branch_check.elapsed() >= BRANCH_REFRESH_INTERVAL {
            self.refresh_branches();
        }
        // Remote checks have their own schedule; local refreshes must not be
        // their trigger, and a deferred check should resume without another read.
        self.poll_incoming_fetch(cx);
    }

    pub(super) fn cancel_incoming_fetch(&self) {
        if let Some(operation) = &self.git.operation
            && operation.incoming_fetch
        {
            operation.probe.cancel();
        }
    }

    fn poll_incoming_fetch(&mut self, cx: &mut Context<Self>) {
        if self.git_navigation_open() || self.branch_navigation_open() {
            // Foreground Git controls share the operation interlock. Yield the
            // automatic fetch instead of making interaction wait on the network.
            self.cancel_incoming_fetch();
            return;
        }
        if !self.store.git.auto_fetch_incoming
            || !self.writable
            || self.closing
            || self.git.operation.is_some()
            || self.git.generation.is_some()
            || self.git.branch_probe.is_some()
        {
            return;
        }
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        let Some(repository) = &self.git.repository else {
            return;
        };
        if repository.integration.is_some() {
            return;
        }
        let Some(target) = repository.incoming_fetch_target() else {
            return;
        };
        let previous = self
            .git
            .incoming_fetch
            .as_ref()
            .filter(|check| check.workspace == path && check.target == target);
        if previous.is_some_and(|check| check.attempted_at.elapsed() < INCOMING_FETCH_INTERVAL)
            || !self.background_git_ready(&path)
        {
            return;
        }
        self.git.incoming_fetch = Some(super::git_state::IncomingFetch {
            workspace: path.clone(),
            target: target.clone(),
            attempted_at: Instant::now(),
            last_success: previous.and_then(|check| check.last_success),
            failed: previous.is_some_and(|check| check.failed),
        });
        self.git.operation = Some(GitOperation {
            worktree: git::worktree_root(&path),
            probe: git::OperationProbe::fetch_incoming(path, target),
            draft: String::new(),
            commit_push: None,
            automatic_stage: false,
            incoming_fetch: true,
        });
        cx.notify();
    }

    fn finish_incoming_fetch(
        &mut self,
        path: PathBuf,
        outcome: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if self.selected_workspace_path().as_ref() != Some(&path) {
            cx.notify();
            return;
        }
        // A later remote can fail or be cancelled after earlier refs changed.
        self.git.branch_probe = None;
        self.refresh_branches();
        let Some(succeeded) = outcome else {
            cx.notify();
            return;
        };
        if let Some(check) = &mut self.git.incoming_fetch
            && self.store.git.auto_fetch_incoming
            && check.workspace == path
        {
            check.failed = !succeeded;
            if succeeded {
                check.last_success = Some(Local::now());
            }
        }
        cx.notify();
    }

    fn preview_git_file(
        &mut self,
        file: git::ChangedFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conflicted = file.conflicted();
        self.open_git_diff(file, window, cx);
        if !conflicted {
            self.set_active_diff_scope(git::FileDiffScope::All, window, cx);
            self.git_files_focus.focus(window, cx);
        }
    }

    /// Open the read-only diff window for one file of the selected workspace.
    pub(super) fn open_git_diff(
        &mut self,
        file: git::ChangedFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if file.conflicted() {
            self.open_git_conflicts(window, cx);
            return;
        }
        let Some(workspace) = self.selected_workspace_path() else {
            self.notify_user(
                Notice::new(
                    NoticeSource::Git,
                    NoticeLevel::Warning,
                    conduit::i18n::text_static("git_ui.unable_to_view_diff"),
                    conduit::i18n::text_static("git_ui.select_a_workspace_before_viewing_diffs"),
                ),
                cx,
            );
            return;
        };
        self.open_diff_document(workspace, file, window, cx);
    }

    /// Read Git status in the background, then auto-stage tracked changes when idle.
    pub(super) fn refresh_git(&mut self, cx: &mut Context<Self>) {
        if self.git.last_branch_check.elapsed() >= Duration::from_secs(1) {
            self.refresh_branches();
        }
        self.mark_git_refresh();
        self.git.probe = None;
        let Some(path) = self.selected_workspace_path() else {
            self.git.auto_stage_after_refresh = false;
            self.git.error =
                Some(conduit::i18n::text_static("git_ui.no_workspace_selected").into());
            cx.notify();
            return;
        };
        self.git.error = None;
        let cached_tags = self.git.local_tags.get(&path).cloned();
        self.git.probe = Some(GitProbe::start(path, cached_tags));
        self.git.auto_stage_after_refresh = !self.git.stash_active;
        if self.git.stash_active {
            self.refresh_git_stashes();
        }
        cx.notify();
    }

    /// Collect a finished Git probe; stale snapshots for another workspace are
    /// dropped so switching sessions cannot show the previous directory's diff.
    pub(super) fn poll_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_git_stashes(cx);
        let update = self
            .git
            .probe
            .as_ref()
            .and_then(|probe| match probe.events.try_recv() {
                Ok(result) => Some((probe.path.clone(), result)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((
                    probe.path.clone(),
                    Err(
                        conduit::i18n::text_static("git_ui.git_reader_exited_please_retry")
                            .to_string(),
                    ),
                )),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            });
        let Some((path, result)) = update else {
            if self.git.probe.is_none() && self.git.auto_stage_after_refresh {
                self.auto_stage_tracked_files(cx);
            }
            return;
        };
        self.git.probe = None;
        let auto_stage = self.git.auto_stage_after_refresh;
        if self.selected_workspace_path().as_deref() != Some(path.as_path()) {
            self.git.auto_stage_after_refresh = false;
            return;
        }
        match result {
            Ok(snapshot) => {
                // Like IntelliJ's default changelist: tracked changes that just
                // appeared are included; unversioned files stay opt-in.
                let known = self.git.known_files.entry(path.clone()).or_default();
                let selected = self.git.selected_files.entry(path.clone()).or_default();
                selected.extend(
                    snapshot
                        .files
                        .iter()
                        .filter(|file| {
                            !file.untracked() && !file.conflicted() && !known.contains(&file.path)
                        })
                        .map(|file| file.path.clone()),
                );
                *known = snapshot
                    .files
                    .iter()
                    .map(|file| file.path.clone())
                    .collect();
                selected.retain(|p| {
                    snapshot
                        .files
                        .iter()
                        .any(|f| f.path == *p && (f.staged() || f.unstaged() || f.untracked()))
                });
                if let Some(highlighted) = self.git.highlighted_files.get_mut(&path) {
                    highlighted.retain(|path| snapshot.files.iter().any(|file| file.path == *path));
                }
                if self
                    .git
                    .highlighted_file_anchor
                    .get(&path)
                    .is_some_and(|anchor| !snapshot.files.iter().any(|file| file.path == *anchor))
                {
                    self.git.highlighted_file_anchor.remove(&path);
                }
                self.refresh_diff_documents(&path, &snapshot, window, cx);
                self.update_tree_git_status(&path, &snapshot);
                self.git
                    .local_tags
                    .insert(path.clone(), snapshot.tags.clone());
                self.git.snapshot = Some(snapshot);
                self.git.error = None;
                self.discover_git_conflicts(window, cx);
                if auto_stage {
                    self.auto_stage_tracked_files(cx);
                }
            }
            Err(error) => {
                self.git.auto_stage_after_refresh = false;
                self.git.snapshot = None;
                self.clear_tree_git_status();
                self.git.error = Some(error);
            }
        }
        cx.notify();
    }

    /// Staging groups own optional change-type subgroups; selection stays path based.
    fn git_change_group(
        &self,
        kind: GitChangeGroup,
        status: Option<git::ChangeKind>,
        mut files: Vec<&git::ChangedFile>,
        view: Entity<Self>,
        cx: &App,
    ) -> AnyElement {
        let selected_palette = theme::git_row_selected_palette();
        if self.git.file_order == GitFileOrder::Review {
            crate::review::risk::prioritize_changes(&mut files);
        }
        let key = (kind, status);
        let id = status.map_or_else(
            || format!("{kind:?}"),
            |status| format!("{kind:?}-{status:?}"),
        );
        let label = status.map_or_else(|| kind.label(), git::ChangeKind::label);
        let collapsed = self.git.collapsed_groups.contains(&key);
        let toggle_id = id.clone();
        let select_id = id.clone();
        let app = view.clone();
        let workspace = self.selected_workspace_path().unwrap_or_default();
        let selected_count = files
            .iter()
            .filter(|file| {
                self.git
                    .selected_files
                    .get(&workspace)
                    .is_some_and(|set| set.contains(&file.path))
            })
            .count();
        let group_files: Vec<_> = files.iter().map(|file| file.path.clone()).collect();
        let select_group_app = view.clone();
        let group_checked = selected_count == files.len();
        let label_app = view.clone();
        let mut group = v_flex().w_full().flex_shrink_0().child(
            h_flex()
                .w_full()
                .min_w_0()
                .h(px(24.))
                .flex_shrink_0()
                .items_center()
                .bg(rgb(palette().surface_strong))
                .rounded(px(3.))
                .child(
                    Button::new(SharedString::from(format!("git-group-{id}")))
                        .debug_selector(move || format!("git-group-{toggle_id}"))
                        .ghost()
                        .small()
                        .compact()
                        .w(px(24.))
                        .h(px(24.))
                        .px_1()
                        .cursor_pointer()
                        .tooltip(conduit::i18n::format(
                            "git_ui.click_to_changes",
                            &[(
                                "arg0",
                                (if collapsed {
                                    conduit::i18n::text_static("chat.expand")
                                } else {
                                    conduit::i18n::text_static("chat.collapse")
                                })
                                .to_string(),
                            )],
                        ))
                        .accessibility_label(conduit::i18n::format(
                            "git_ui.changes_click_to",
                            &[
                                ("arg0", label.to_string()),
                                ("arg1", format!("{}", files.len())),
                                (
                                    "arg2",
                                    (if collapsed {
                                        conduit::i18n::text_static("chat.expand")
                                    } else {
                                        conduit::i18n::text_static("chat.collapse")
                                    })
                                    .to_string(),
                                ),
                            ],
                        ))
                        .on_click(move |_, _, cx| {
                            app.update(cx, |this, cx| {
                                if !this.git.collapsed_groups.remove(&key) {
                                    this.git.collapsed_groups.insert(key);
                                }
                                cx.notify();
                            })
                        })
                        .child(
                            self.git
                                .group_icons
                                .borrow_mut()
                                .entry(key)
                                .or_default()
                                .render(
                                    "git-group-chevron",
                                    collapsed,
                                    14.,
                                    cx,
                                    |collapsed, scale, offset, opacity| {
                                        div()
                                            .absolute()
                                            .size_full()
                                            .left_0()
                                            .top(px(offset))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .opacity(opacity)
                                            .child(
                                                Icon::new(if collapsed {
                                                    IconName::ChevronRight
                                                } else {
                                                    IconName::ChevronDown
                                                })
                                                .size(px(14. * scale)),
                                            )
                                            .into_any_element()
                                    },
                                ),
                        ),
                )
                .child(
                    Checkbox::new(SharedString::from(format!("git-select-group-{id}")))
                        .debug_selector(move || format!("git-select-group-{select_id}"))
                        .checked(group_checked)
                        .accessibility_label(conduit::i18n::format(
                            "git_ui.select_group",
                            &[("arg0", label.to_string())],
                        ))
                        .tooltip(conduit::i18n::format(
                            "git_ui.selected_files_tracked_changes_are_staged_automatically",
                            &[
                                ("selected_count", format!("{}", selected_count)),
                                ("arg0", format!("{}", files.len())),
                            ],
                        ))
                        .on_click(move |checked, _, cx| {
                            select_group_app.update(cx, |this, cx| {
                                if this.selected_workspace_path().as_ref() != Some(&workspace) {
                                    return;
                                }
                                let selected = this
                                    .git
                                    .selected_files
                                    .entry(workspace.clone())
                                    .or_default();
                                for file in &group_files {
                                    if *checked {
                                        selected.insert(file.clone());
                                    } else {
                                        selected.remove(file);
                                    }
                                }
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("git-group-label-{id}")))
                        .ghost()
                        .small()
                        .compact()
                        .flex_1()
                        .min_w_0()
                        .px_2()
                        .accessibility_label(conduit::i18n::format(
                            "git_ui.files_click_to",
                            &[
                                ("arg0", label.to_string()),
                                ("arg1", format!("{}", files.len())),
                                (
                                    "arg2",
                                    (if collapsed {
                                        conduit::i18n::text_static("chat.expand")
                                    } else {
                                        conduit::i18n::text_static("chat.collapse")
                                    })
                                    .to_string(),
                                ),
                            ],
                        ))
                        .on_click(move |_, _, cx| {
                            label_app.update(cx, |this, cx| {
                                if !this.git.collapsed_groups.remove(&key) {
                                    this.git.collapsed_groups.insert(key);
                                }
                                cx.notify();
                            });
                        })
                        .child(
                            h_flex()
                                .w_full()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .text_size(ui_text_size(12.))
                                        .font_semibold()
                                        .child(label),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(ui_text_size(11.))
                                        .text_color(rgb(palette().muted))
                                        .child(if selected_count > 0 {
                                            conduit::i18n::format(
                                                "git_ui.files_selected",
                                                &[
                                                    ("arg0", format!("{}", files.len())),
                                                    (
                                                        "selected_count",
                                                        format!("{}", selected_count),
                                                    ),
                                                ],
                                            )
                                        } else {
                                            conduit::i18n::format(
                                                "git_ui.file_count",
                                                &[("count", files.len().to_string())],
                                            )
                                        }),
                                ),
                        ),
                ),
        );
        if !collapsed
            && status.is_none()
            && self.git.file_order == GitFileOrder::Status
            && kind == GitChangeGroup::Changes
        {
            let mut subgroups = v_flex().w_full().flex_shrink_0().pl(px(16.));
            for status in [
                git::ChangeKind::Added,
                git::ChangeKind::Modified,
                git::ChangeKind::Deleted,
            ] {
                let files: Vec<_> = files
                    .iter()
                    .copied()
                    .filter(|file| kind.change_kind(file) == status)
                    .collect();
                if !files.is_empty() {
                    subgroups = subgroups.child(self.git_change_group(
                        kind,
                        Some(status),
                        files,
                        view.clone(),
                        cx,
                    ));
                }
            }
            group = group.child(subgroups);
        } else if !collapsed {
            let mut rows = v_flex().w_full().flex_shrink_0().pl(px(16.));
            for file in files {
                let file_kind = kind.change_kind(file);
                let target = file.clone();
                let workspace = self.selected_workspace_path().unwrap_or_default();
                let checked = self
                    .git
                    .selected_files
                    .get(&workspace)
                    .is_some_and(|set| set.contains(&file.path));
                let highlighted = self
                    .git
                    .highlighted_files
                    .get(&workspace)
                    .is_some_and(|set| set.contains(&file.path));
                let row_palette = if highlighted {
                    selected_palette
                } else {
                    palette()
                };
                let row_app = view.clone();
                let row_workspace = workspace.clone();
                let row_path = file.path.clone();
                let select_app = view.clone();
                let select_path = file.path.clone();
                let menu_app = view.clone();
                let menu_file = file.clone();
                let menu_workspace = workspace.clone();
                let file_path = Path::new(&file.path);
                let filename = file_path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                let parent = file_path
                    .parent()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let attention = (self.git.file_order == GitFileOrder::Review)
                    .then(|| crate::review::risk::Assessment::from_change(file).change_details())
                    .flatten();
                let mut accessibility = conduit::i18n::format(
                    "git_ui.open_file_diff",
                    &[("arg0", file.path.to_string())],
                );
                let state = if file.conflicted() {
                    "git_ui.file_conflict"
                } else if file.untracked() {
                    "git_ui.file_untracked"
                } else if file.staged() && file.unstaged() {
                    "git_ui.file_staged_and_unstaged"
                } else if file.staged() {
                    "git_ui.staged"
                } else {
                    "git_ui.file_unstaged"
                };
                let mut tooltip = format!(
                    "{}\n{} · {}",
                    file.path,
                    file_kind.label(),
                    conduit::i18n::text_static(state)
                );
                if let Some(details) = &attention {
                    accessibility.push_str(&format!("\n{details}"));
                    tooltip.push_str(&format!("\n{details}"));
                }
                rows = rows.child(
                    h_flex()
                        .id(SharedString::from(format!(
                            "git-file-{kind:?}-{}",
                            file.path
                        )))
                        .role(Role::Button)
                        .aria_selected(highlighted)
                        .debug_selector({
                            let path = file.path.clone();
                            move || format!("git-change-file-{kind:?}-{path}")
                        })
                        .aria_label(accessibility)
                        .w_full()
                        .min_w_0()
                        .gap(px(6.))
                        .items_center()
                        .h(px(22.))
                        .flex_shrink_0()
                        .px_2()
                        .rounded(px(3.))
                        .cursor_pointer()
                        .tooltip({
                            move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(tooltip.clone())
                                    .build(window, cx)
                            }
                        })
                        .when(highlighted, |row| row.bg(rgb(row_palette.highlight_bg)))
                        .hover(move |style| {
                            style.bg(rgb(if highlighted {
                                row_palette.highlight_bg
                            } else {
                                row_palette.surface_hover
                            }))
                        })
                        .on_click(move |event, window, cx| {
                            if event.click_count() != 1 {
                                return;
                            }
                            row_app.update(cx, |this, cx| {
                                if this.selected_workspace_path().as_ref() != Some(&row_workspace) {
                                    return;
                                }
                                this.git_files_focus.focus(window, cx);
                                if event.modifiers().shift {
                                    this.highlight_git_file_range(
                                        &row_workspace,
                                        &row_path,
                                        event.modifiers().control,
                                        cx,
                                    );
                                } else {
                                    this.highlight_git_file(
                                        &row_workspace,
                                        &row_path,
                                        event.modifiers().control,
                                        cx,
                                    );
                                    if !event.modifiers().control
                                        && !event.modifiers().platform
                                        && !event.modifiers().alt
                                    {
                                        this.preview_git_file(target.clone(), window, cx);
                                    }
                                }
                            });
                        })
                        .context_menu(move |menu, _, cx| {
                            menu_app.update(cx, |this, cx| {
                                this.git_file_menu(
                                    menu_workspace.clone(),
                                    menu_file.clone(),
                                    menu,
                                    cx,
                                )
                            })
                        })
                        .child(
                            Checkbox::new(SharedString::from(format!(
                                "git-select-{kind:?}-{}",
                                file.path
                            )))
                            .debug_selector({
                                let path = file.path.clone();
                                move || format!("git-select-{kind:?}-{path}")
                            })
                            .checked(checked)
                            .disabled(
                                file.conflicted()
                                    || !(file.staged() || file.unstaged() || file.untracked()),
                            )
                            .accessibility_label(conduit::i18n::format(
                                "git_ui.select",
                                &[("arg0", file.path.to_string())],
                            ))
                            .on_click(move |checked, _, cx| {
                                cx.stop_propagation();
                                select_app.update(cx, |this, cx| {
                                    let set = this
                                        .git
                                        .selected_files
                                        .entry(workspace.clone())
                                        .or_default();
                                    if *checked {
                                        set.insert(select_path.clone());
                                    } else {
                                        set.remove(&select_path);
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            Icon::new(file_ref::icon_for(Path::new(&file.path)))
                                .size(px(14.))
                                .text_color(rgb(row_palette.activity_running)),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .flex_shrink_1()
                                .truncate()
                                .text_size(ui_text_size(12.))
                                .text_color(rgb(match file_kind {
                                    git::ChangeKind::Added => row_palette.git_added_text,
                                    git::ChangeKind::Modified => row_palette.git_modified_text,
                                    git::ChangeKind::Deleted => row_palette.git_deleted_text,
                                }))
                                .child(filename),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_size(11.))
                                .text_color(rgb(row_palette.muted))
                                .child(parent),
                        )
                        .when(attention.is_some(), |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(ui_text_size(10.))
                                    .text_color(rgb(row_palette.muted))
                                    .child(conduit::i18n::text_static("review.order_badge")),
                            )
                        })
                        .when_some(file.original.clone(), |row, original| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .max_w(px(132.))
                                    .truncate()
                                    .text_size(ui_text_size(10.))
                                    .text_color(rgb(row_palette.faint))
                                    .child(format!("← {original}")),
                            )
                        }),
                );
            }
            group = group.child(rows);
        }
        group.into_any_element()
    }

    /// Git status and staging list in the contextual left navigation.
    pub(super) fn git_panel(&self, view: Entity<Self>, cx: &App) -> AnyElement {
        let retry = |id: &'static str| -> AnyElement {
            let app = view.clone();
            Button::new(id)
                .label(conduit::i18n::text_static("git_diff.reload"))
                .small()
                .ghost()
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    app.update(cx, |this, cx| this.refresh_git(cx));
                })
                .into_any_element()
        };
        let mut body = sidebar::navigation_content()
            .id("git-panel-body")
            .debug_selector(|| "git-panel-body".into())
            .track_focus(&self.git_files_focus)
            .key_context("GitFileList")
            .on_key_down({
                let app = view.clone();
                move |event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key != "enter"
                        || !app.read(cx).git_files_focus.is_focused(window)
                    {
                        return;
                    }
                    app.update(cx, |this, cx| {
                        let Some(workspace) = this.selected_workspace_path() else {
                            return;
                        };
                        let file = {
                            let mut files = this.highlighted_git_files(&workspace);
                            files.next().cloned().filter(|_| files.next().is_none())
                        };
                        if let Some(file) = file {
                            this.preview_git_file(file, window, cx);
                            cx.stop_propagation();
                        }
                    });
                }
            })
            .on_action({
                let app = view.clone();
                move |_: &CopyGitFileNames, _, cx| {
                    app.update(cx, |this, cx| this.copy_git_file_names(cx));
                }
            })
            .on_action({
                let app = view.clone();
                move |_: &DeleteGitFiles, window, cx| {
                    app.update(cx, |this, cx| this.delete_highlighted_git_files(window, cx));
                }
            })
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1()
            .pb_1();
        if let Some(error) = &self.git.error {
            return body
                .child(
                    v_flex()
                        .w_full()
                        .p_3()
                        .gap_2()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(rgb(palette().danger_border))
                        .bg(rgb(palette().danger_bg))
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .font_semibold()
                                .text_color(rgb(palette().danger_text))
                                .child(conduit::i18n::text_static(
                                    "git_ui.unable_to_read_git_status",
                                )),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(11.))
                                .line_height(relative(1.5))
                                .text_color(rgb(palette().danger_text))
                                .child(error.clone()),
                        )
                        .child(h_flex().justify_end().child(retry("git-refresh-error"))),
                )
                .into_any_element();
        }
        let Some(snapshot) = &self.git.snapshot else {
            // Keep the initial read quiet; refreshes continue showing the last snapshot.
            if self.git.probe.is_some() {
                return body.into_any_element();
            }
            return body
                .child(
                    div()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(palette().faint))
                        .child(conduit::i18n::text_static(
                            "git_ui.read_workspace_git_status_when_opening_the",
                        )),
                )
                .into_any_element();
        };
        if let Some(banner) = self.git_integration_banner(view.clone()) {
            body = body.child(banner);
        }
        if snapshot.is_clean() {
            body = body.child(
                v_flex()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .py_10()
                    .child(
                        Icon::new(IconName::CircleCheck)
                            .with_size(px(20.))
                            .text_color(rgb(palette().faint)),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(conduit::i18n::text_static(
                                "git_ui.no_uncommitted_changes_in_this_workspace",
                            )),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(10.))
                            .text_color(rgb(palette().faint))
                            .child(conduit::i18n::text_static(
                                "git_ui.after_editing_files_in_the_terminal_refresh",
                            )),
                    ),
            );
        } else {
            if self.git.file_order == GitFileOrder::Review {
                body = body.child(
                    div()
                        .id("git-review-order-scope")
                        .debug_selector(|| "git-review-order-scope".into())
                        .px_2()
                        .py_1()
                        .text_size(ui_text_size(11.))
                        .text_color(rgb(palette().muted))
                        .child(conduit::i18n::text_static("review.order_scope")),
                );
            }
            let mut groups = v_flex().w_full().flex_shrink_0().gap(px(2.));
            for kind in GitChangeGroup::ALL {
                let files: Vec<_> = snapshot
                    .files
                    .iter()
                    .filter(|file| kind.contains(file))
                    .collect();
                if files.is_empty() {
                    continue;
                }
                groups = groups.child(self.git_change_group(kind, None, files, view.clone(), cx));
            }
            body = body.child(groups);
            if !snapshot.notes.is_empty() {
                body = body.child(v_flex().w_full().flex_shrink_0().gap_1().pt_1().children(
                    snapshot.notes.iter().map(|note| {
                        div()
                            .text_size(ui_text_size(10.))
                            .line_height(relative(1.4))
                            .text_color(rgb(palette().faint))
                            .child(note.clone())
                    }),
                ));
            }
        }
        let branch_tooltip = format!(
            "{}\n{}",
            snapshot.branch,
            conduit::i18n::format(
                "git_ui.staged_unstaged_untracked",
                &[
                    ("arg0", snapshot.staged_count().to_string()),
                    ("arg1", snapshot.unstaged_count().to_string()),
                    ("arg2", snapshot.untracked_count().to_string()),
                ],
            ),
        );
        v_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .child(
                h_flex()
                    .h(px(26.))
                    .flex_shrink_0()
                    .min_w_0()
                    .px_2()
                    .gap_1()
                    .items_center()
                    .text_size(ui_text_size(11.))
                    .text_color(rgb(palette().muted))
                    .child(Icon::new(gpui_kit::assets::IconName::GitBranch).size(px(13.)))
                    .child(
                        div()
                            .id("git-sidebar-branch-label")
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .child(snapshot.branch.clone())
                            .id("git-branch-context-label")
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(branch_tooltip.clone())
                                    .build(window, cx)
                            }),
                    ),
            )
            .child(body)
            .into_any_element()
    }
}

pub(super) fn normalize_commit_message(text: &str) -> String {
    let text = text.trim();
    let text = if text.starts_with("```") && text.ends_with("```") {
        text.split_once('\n')
            .map(|(_, body)| body.strip_suffix("```").unwrap_or(body).trim())
            .unwrap_or(text)
    } else {
        text
    };
    text.to_string()
}
