//! Context menus, branch forms and persistent integration recovery controls.
use super::*;
use gpui_kit::component::{checkbox::Checkbox, dialog::DialogEntrance, menu::PopupMenu};
mod push;

pub(super) struct BranchMenuInteraction {
    menu: Option<WeakEntity<PopupMenu>>,
    pub(super) menu_ref: Option<String>,
    pub(super) local_expanded: bool,
    pub(super) remote_expanded: bool,
}

impl Default for BranchMenuInteraction {
    fn default() -> Self {
        Self {
            menu: None,
            menu_ref: None,
            local_expanded: true,
            remote_expanded: false,
        }
    }
}

#[derive(Clone)]
pub(super) struct BranchMenuHost {
    pub(super) workspace: PathBuf,
    pub(super) interaction: Entity<BranchMenuInteraction>,
}

impl BranchMenuHost {
    fn attach(&self, full_ref: String, window: &mut Window, cx: &mut Context<PopupMenu>) {
        let menu = cx.entity().downgrade();
        self.interaction.update(cx, |state, cx| {
            state.menu = Some(menu.clone());
            state.menu_ref = Some(full_ref);
            cx.notify();
        });
        let host = self.clone();
        window
            .subscribe(&cx.entity(), cx, move |_, _: &DismissEvent, window, cx| {
                host.interaction.update(cx, |state, cx| {
                    if state.menu.as_ref() == Some(&menu) {
                        state.menu = None;
                        state.menu_ref = None;
                        cx.notify();
                    }
                });
                window.refresh();
            })
            .detach();
    }
}

#[derive(Clone)]
pub(super) enum FormKind {
    Create,
    Rename,
    Push,
    Worktree,
    Confirm(git::BranchAction),
}

#[derive(Clone)]
enum MenuAction {
    Run(git::BranchAction),
    Form(FormKind),
    Compare(git::ComparisonKind),
}

impl MenuAction {
    fn branch_action(&self) -> Option<git::BranchAction> {
        match self {
            Self::Run(action) | Self::Form(FormKind::Confirm(action)) => Some(action.clone()),
            Self::Form(FormKind::Create) => Some(git::BranchAction::Create {
                name: String::new(),
                checkout: false,
            }),
            Self::Form(FormKind::Rename) => Some(git::BranchAction::Rename(String::new())),
            Self::Form(FormKind::Push) => Some(git::BranchAction::Push {
                remote: String::new(),
                destination: String::new(),
                set_upstream: false,
            }),
            Self::Form(FormKind::Worktree) => Some(git::BranchAction::Worktree {
                path: PathBuf::new(),
                new_branch: Some(String::new()),
            }),
            Self::Compare(_) => None,
        }
    }
}

pub(super) fn branch_name_tag(name: String, max_width: f32) -> AnyElement {
    branch_tag(name, max_width, false)
}

pub(super) fn branch_tag(name: String, max_width: f32, current: bool) -> AnyElement {
    branch_tag_element(name, px(max_width), current)
}

fn branch_tag_element(name: String, max_width: Pixels, current: bool) -> AnyElement {
    let tooltip = name.clone();
    let tag = h_flex()
        .id(SharedString::from(format!("git-branch-tag-{name}")))
        .min_w_0()
        .max_w(max_width)
        .items_center()
        .gap(px(4.))
        .px(px(7.))
        .py(px(2.))
        .rounded(px(5.))
        .border_1()
        .border_color(rgb(palette().border))
        .bg(rgb(palette().surface_strong))
        .when(current, |tag| {
            tag.bg(linear_gradient(
                90.,
                linear_color_stop(rgb(0xb9ddff), 0.),
                linear_color_stop(rgb(0xffffff), 1.),
            ))
            .border_color(rgb(0xb9d8f4))
        })
        .text_size(ui_text_size(11.))
        .text_color(rgb(if current { 0x234764 } else { palette().text }))
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(tooltip.clone()).build(window, cx)
        })
        .child(
            Icon::new(FullIconName::GitBranch)
                .size(px(12.))
                .flex_shrink_0()
                .text_color(rgb(if current { 0x467397 } else { palette().muted })),
        )
        .child(div().min_w_0().truncate().child(name));
    tag.into_any_element()
}

/// Keep the full accessible action name while rendering branch references as tags.
fn branch_action_item(
    label: String,
    names: Vec<(String, bool)>,
    disabled_reason: Option<String>,
) -> PopupMenuItem {
    branch_action_item_styled(label, names, disabled_reason, false)
}

fn branch_action_item_styled(
    label: String,
    names: Vec<(String, bool)>,
    disabled_reason: Option<String>,
    danger: bool,
) -> PopupMenuItem {
    use gpui_kit::base::TestSupportExt as _;
    let disabled = disabled_reason.is_some();
    PopupMenuItem::element(move |_, _| {
        // Dim the whole label, including tags that set their own foreground/background.
        let mut content = h_flex()
            .min_w_0()
            .gap(px(4.))
            .when(danger, |row| row.text_color(rgb(palette().danger_text)))
            .when(disabled, |row| {
                row.text_color(rgb(palette().text)).opacity(0.45)
            });
        let mut rest = label.as_str();
        while let Some((offset, name, current)) = names
            .iter()
            .filter_map(|(name, current)| {
                rest.find(&format!("'{name}'"))
                    .map(|offset| (offset, name, *current))
            })
            .min_by_key(|(offset, _, _)| *offset)
        {
            if offset > 0 {
                content = content.child(rest[..offset].trim().to_string());
            }
            content = content.child(branch_tag(name.clone(), 170., current));
            rest = &rest[offset + name.len() + 2..];
        }
        if !rest.is_empty() {
            content = content.child(rest.trim().to_string());
        }
        h_flex()
            .id("git-branch-action-label")
            .role(Role::MenuItem)
            .aria_label(
                disabled_reason
                    .as_ref()
                    .map_or_else(|| label.clone(), |reason| format!("{label}: {reason}")),
            )
            .test_support()
            .flex_1()
            .min_w_0()
            .gap(px(12.))
            .justify_between()
            .child(content)
            .when_some(disabled_reason.clone(), |row, reason| {
                row.cursor(CursorStyle::OperationNotAllowed)
                    .child(
                        Icon::new(FullIconName::Lock)
                            .size(px(12.))
                            .flex_shrink_0()
                            .text_color(rgb(palette().muted)),
                    )
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(reason.clone()).build(window, cx)
                    })
            })
    })
    .disabled(disabled)
}

fn branch_menu_notice(reason: String) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| {
        v_flex()
            .max_w(px(320.))
            .my(px(4.))
            .p(px(8.))
            .gap(px(4.))
            .rounded(px(5.))
            .bg(rgb(palette().surface_strong))
            .text_size(ui_text_size(12.))
            .text_color(rgb(palette().text))
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(Icon::new(FullIconName::Lock).size(px(13.)))
                    .child(conduit::i18n::text_static("git_branches.unavailable")),
            )
            .child(div().whitespace_normal().child(reason.clone()))
    })
    .disabled(true)
}

pub(super) fn branch_menu(
    mut menu: PopupMenu,
    app: Entity<ConduitApp>,
    selected: git::BranchInfo,
    host: BranchMenuHost,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    host.attach(selected.full_ref.clone(), window, cx);
    let workspace = host.workspace.clone();
    let state = app.read(cx);
    let Some(repository) = state
        .git
        .repository
        .clone()
        .filter(|_| state.selected_workspace_path().as_ref() == Some(&workspace))
    else {
        return menu;
    };
    let write_blocked = state.git_write_blocked().or_else(|| {
        repository.integration.is_some().then(|| {
            conduit::i18n::text_static("git_branches.continue_or_abort_the_git_operation_in")
        })
    });
    let current = repository.context.current_ref.as_ref() == Some(&selected.full_ref);
    let action_blocked = |action| {
        state
            .branch_run_conflicts(
                &workspace,
                &git::BranchRequest {
                    expected: repository.context.clone(),
                    selected: Some(selected.clone()),
                    action,
                },
            )
            .err()
    };
    let track_blocked = action_blocked(git::BranchAction::Track(None));
    let rename_blocked = action_blocked(git::BranchAction::Rename(String::new()));
    let delete_blocked = action_blocked(git::BranchAction::Delete);
    let occupied_elsewhere = selected
        .occupied
        .as_ref()
        .is_some_and(|path| fs_canonical(path) != fs_canonical(&git::worktree_root(&workspace)));
    let occupied_reason = selected.occupied.as_ref().map(|path| {
        conduit::i18n::format(
            "git_branches.in_use_by_worktree",
            &[("arg0", display_path(path))],
        )
    });
    let occupied_elsewhere_reason = occupied_reason.clone().filter(|_| occupied_elsewhere);
    let local = !selected.remote;
    let can_integrate =
        repository.context.current_ref.is_some() && repository.context.head.is_some() && !current;
    if let Some(reason) = write_blocked
        .filter(|_| state.git.operation.is_none())
        .map(str::to_owned)
        .or_else(|| occupied_elsewhere_reason.clone())
    {
        menu = menu
            .item(branch_menu_notice(reason))
            .item(PopupMenuItem::separator());
    }
    menu = menu
        .min_w(px(260.))
        .max_w(px((f32::from(window.viewport_size().width) - 48.).min(620.)))
        .max_h(px(
            (f32::from(window.viewport_size().height) - 48.).max(180.)
        ))
        .scrollable(true);
    let name = selected.name.clone();
    let head = repository.current.clone();
    let label = |key: &str| {
        conduit::i18n::format(key, &[("name", name.clone()), ("current", head.clone())])
    };
    // Grouped like IntelliJ's branch popup: switch, compare, integrate, sync.
    let mut entries: Vec<(usize, String, MenuAction, Option<String>)> = Vec::new();
    if !current {
        entries.push((
            0,
            label("git_branches.menu_checkout"),
            MenuAction::Run(git::BranchAction::Checkout),
            occupied_elsewhere_reason.clone(),
        ));
    }
    entries.push((
        0,
        label("git_branches.menu_new_branch_from"),
        MenuAction::Form(FormKind::Create),
        None,
    ));
    if can_integrate && !occupied_elsewhere {
        entries.push((
            0,
            label("git_branches.menu_checkout_and_rebase"),
            MenuAction::Form(FormKind::Confirm(git::BranchAction::CheckoutRebase)),
            None,
        ));
    }
    if !current && !occupied_elsewhere {
        entries.push((
            0,
            label("git_branches.menu_checkout_and_update"),
            MenuAction::Run(git::BranchAction::CheckoutUpdate { rebase: false }),
            None,
        ));
    }
    entries.push((
        0,
        label("git_branches.menu_new_worktree_from"),
        MenuAction::Form(FormKind::Worktree),
        None,
    ));
    if repository.context.head.is_some() {
        entries.push((
            1,
            label("git_branches.menu_compare_with"),
            MenuAction::Compare(git::ComparisonKind::Branches),
            current.then(|| conduit::i18n::text("git_branches.cannot_compare_current_branch")),
        ));
        entries.push((
            1,
            label("git_branches.menu_diff_with_working_tree"),
            MenuAction::Compare(git::ComparisonKind::WorkingTree),
            None,
        ));
    }
    if can_integrate {
        entries.push((
            2,
            label("git_branches.menu_rebase_onto"),
            MenuAction::Form(FormKind::Confirm(git::BranchAction::Rebase)),
            None,
        ));
        entries.push((
            2,
            label("git_branches.menu_merge_into"),
            MenuAction::Form(FormKind::Confirm(git::BranchAction::Merge)),
            None,
        ));
    }
    if local {
        entries.push((
            3,
            label("git_branches.menu_update"),
            MenuAction::Run(git::BranchAction::Update { rebase: false }),
            occupied_elsewhere_reason.clone().or_else(|| {
                selected
                    .upstream
                    .is_none()
                    .then(|| conduit::i18n::text("git.branches.branch_has_no_valid_upstream"))
            }),
        ));
        entries.push((
            3,
            label("git_branches.menu_push"),
            MenuAction::Form(FormKind::Push),
            (repository.remotes.is_empty() && selected.upstream_remote.as_deref() != Some("."))
                .then(|| conduit::i18n::text("git.no_remote_configured_unable_to_push_a")),
        ));
    }
    let mut last_group = None;
    for (group, label, action, reason) in entries {
        if last_group.is_some_and(|last| last != group) {
            menu = menu.item(PopupMenuItem::separator());
        }
        last_group = Some(group);
        let view = app.clone();
        let branch = selected.clone();
        let path = workspace.clone();
        let snapshot = repository.clone();
        let read_only = matches!(action, MenuAction::Compare(_));
        let disabled_reason = if read_only {
            reason
        } else {
            write_blocked
                .or_else(|| action.branch_action().and_then(action_blocked))
                .map(str::to_owned)
                .or(reason)
        };
        menu = menu.item(
            branch_action_item(
                label,
                vec![
                    (selected.name.clone(), current),
                    (repository.current.clone(), true),
                ],
                disabled_reason,
            )
            .on_click(move |_, window, cx| {
                view.update(cx, |this, cx| {
                    let request = git::BranchRequest {
                        expected: snapshot.context.clone(),
                        selected: Some(branch.clone()),
                        action: git::BranchAction::Checkout,
                    };
                    match &action {
                        MenuAction::Run(action) => {
                            let request = git::BranchRequest {
                                action: action.clone(),
                                ..request
                            };
                            if this
                                .branch_run_conflicts(&path, &request)
                                .is_ok_and(|runs| !runs.is_empty())
                            {
                                open_form(
                                    cx.entity(),
                                    path.clone(),
                                    snapshot.clone(),
                                    request,
                                    FormKind::Confirm(action.clone()),
                                    window,
                                    cx,
                                );
                            } else {
                                this.start_branch_operation(path.clone(), request, cx);
                            }
                        }
                        MenuAction::Form(kind) => open_form(
                            cx.entity(),
                            path.clone(),
                            snapshot.clone(),
                            request,
                            kind.clone(),
                            window,
                            cx,
                        ),
                        MenuAction::Compare(kind) => this.open_git_comparison(
                            path.clone(),
                            git::ComparisonRequest {
                                selected: branch.clone(),
                                expected: snapshot.context.clone(),
                                kind: *kind,
                            },
                            window,
                            cx,
                        ),
                    }
                });
            }),
        );
    }
    if local {
        let upstream_app = app.clone();
        let branch = selected.clone();
        let path = workspace.clone();
        let snapshot = repository.clone();
        let upstream_menu = PopupMenu::build(window, cx, move |menu, window, _| {
            let mut menu =
                menu.scrollable(true).max_h(px(
                    (f32::from(window.viewport_size().height) - 48.).clamp(120., 320.)
                ));
            for target in std::iter::once(None).chain(
                snapshot
                    .branch_info
                    .iter()
                    .filter(|b| b.remote)
                    .map(|b| Some(b.full_ref.clone())),
            ) {
                let label = target
                    .as_deref()
                    .and_then(|s| s.strip_prefix("refs/remotes/"))
                    .unwrap_or(conduit::i18n::text_static("git_branches.untrack"))
                    .to_string();
                let view = upstream_app.clone();
                let path = path.clone();
                let request = git::BranchRequest {
                    expected: snapshot.context.clone(),
                    selected: Some(branch.clone()),
                    action: git::BranchAction::Track(target.clone()),
                };
                menu = menu.item(
                    if target.is_some() {
                        let name = label.clone();
                        PopupMenuItem::element(move |_, _| {
                            use gpui_kit::base::TestSupportExt as _;
                            div()
                                .id("git-upstream-label")
                                .role(Role::MenuItem)
                                .aria_label(name.clone())
                                .test_support()
                                .child(branch_name_tag(name.clone(), 220.))
                        })
                    } else {
                        PopupMenuItem::new(label)
                    }
                    .checked(branch.upstream == target)
                    .on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| {
                            this.start_branch_operation(path.clone(), request.clone(), cx);
                        });
                    }),
                );
            }
            menu
        });
        let upstream_reason = write_blocked
            .or(track_blocked)
            .map(str::to_owned)
            .or_else(|| occupied_elsewhere_reason.clone());
        menu = menu
            .item(PopupMenuItem::separator())
            .item(if upstream_reason.is_some() {
                branch_action_item(
                    conduit::i18n::text("git_branches.menu_tracked_branch"),
                    vec![],
                    upstream_reason,
                )
            } else {
                PopupMenuItem::submenu(
                    conduit::i18n::text("git_branches.menu_tracked_branch"),
                    upstream_menu,
                )
            });
        for (label, kind, reason) in [
            (
                "git_branches.menu_rename",
                FormKind::Rename,
                occupied_elsewhere_reason,
            ),
            (
                "git_branches.menu_delete",
                FormKind::Confirm(git::BranchAction::Delete),
                if current {
                    Some(conduit::i18n::text(
                        "git.branches.cannot_delete_the_current_branch",
                    ))
                } else {
                    occupied_reason
                },
            ),
        ] {
            let view = app.clone();
            let path = workspace.clone();
            let snapshot = repository.clone();
            let branch = selected.clone();
            let danger = !matches!(kind, FormKind::Rename);
            menu = menu.item(
                branch_action_item_styled(
                    conduit::i18n::text(label),
                    vec![],
                    write_blocked
                        .or(if matches!(kind, FormKind::Rename) {
                            rename_blocked
                        } else {
                            delete_blocked
                        })
                        .map(str::to_owned)
                        .or(reason),
                    danger,
                )
                .on_click(move |_, window, cx| {
                    view.update(cx, |_, cx| {
                        let request = git::BranchRequest {
                            expected: snapshot.context.clone(),
                            selected: Some(branch.clone()),
                            action: git::BranchAction::Checkout,
                        };
                        open_form(
                            cx.entity(),
                            path.clone(),
                            snapshot.clone(),
                            request,
                            kind.clone(),
                            window,
                            cx,
                        );
                    });
                }),
            );
        }
    }
    menu
}

fn fs_canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

impl ConduitApp {
    pub(super) fn task_worktree(
        &mut self,
        id: u64,
        workspace: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.selected_workspace_path().as_deref() != Some(workspace) {
            return Err(conduit::i18n::text("workflow.missing"));
        }
        if let Some(reason) = self.git_write_blocked() {
            return Err(reason.into());
        }
        let task = self
            .store
            .workflow
            .tasks
            .iter()
            .find(|t| t.id == id && t.workspace == workspace && !t.archived)
            .cloned()
            .ok_or_else(|| conduit::i18n::text("workflow.missing"))?;
        if self.store.workflow.tasks.len() >= 500 {
            return Err(conduit::i18n::text("workflow.limit"));
        }
        let repository = self
            .git
            .repository
            .clone()
            .filter(|_| self.git.workspace.as_deref() == Some(workspace))
            .ok_or_else(|| conduit::i18n::text("workflow.refresh_git"))?;
        let selected = repository
            .branch_info
            .iter()
            .find(|b| Some(&b.full_ref) == repository.context.current_ref.as_ref())
            .cloned()
            .ok_or_else(|| conduit::i18n::text("workflow.refresh_git"))?;
        let request = git::BranchRequest {
            expected: repository.context.clone(),
            selected: Some(selected),
            action: git::BranchAction::Worktree {
                path: PathBuf::new(),
                new_branch: None,
            },
        };
        window.close_dialog(cx);
        let (title, form) = make_form(
            cx.entity(),
            workspace.into(),
            repository,
            request,
            FormKind::Worktree,
            window,
            cx,
        );
        form.update(cx, |form, cx| {
            form.task = Some(task);
            form.fields[1].1.update(cx, |input, cx| {
                input.set_value(format!("task/{id}"), window, cx)
            });
            let path = git::worktree_root(workspace)
                .parent()
                .unwrap_or(workspace)
                .join(format!("task-{id}"));
            form.fields[0].1.update(cx, |input, cx| {
                input.set_value(display_path(&path), window, cx)
            });
        });
        open_form_dialog(title, form, window, cx);
        Ok(())
    }

    pub(super) fn cleanup_task_worktree(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self
            .store
            .workflow
            .tasks
            .iter()
            .find(|t| t.id == id && t.archived && t.origin.is_some())
            .cloned()
        else {
            return;
        };
        let parent = task.origin.unwrap();
        let target = task.workspace;
        let host = cx.weak_entity();
        window.close_dialog(cx);
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let target = target.clone();
            let parent = parent.clone();
            let host = host.clone();
            let displayed = target.display().to_string();
            dialog
                .confirm()
                .title(conduit::i18n::text_static("workflow.cleanup"))
                .ok_text(conduit::i18n::text_static("workflow.cleanup_confirm"))
                .cancel_text(conduit::i18n::text_static("catalog.cancel"))
                .description(
                    v_flex()
                        .gap_2()
                        .child(conduit::i18n::text_static("workflow.cleanup_hint"))
                        .child(displayed),
                )
                .on_ok(move |_, _, cx| {
                    host.update(cx, |app, cx| {
                        if app.selected_workspace_path().as_ref() != Some(&target)
                            || app.terminals.workspace_busy(&target)
                            || app
                                .store
                                .workflow
                                .tasks
                                .iter()
                                .any(|t| t.workspace == target && !t.archived)
                        {
                            return false;
                        }
                        let Some(repository) = app
                            .git
                            .repository
                            .as_ref()
                            .filter(|_| app.git.workspace.as_ref() == Some(&target))
                        else {
                            return false;
                        };
                        let request = git::BranchRequest {
                            expected: repository.context.clone(),
                            selected: None,
                            action: git::BranchAction::RemoveWorktree {
                                parent: parent.clone(),
                            },
                        };
                        let started = app.start_branch_operation(target.clone(), request, cx);
                        if started {
                            app.git.task_cleanup = Some(target.clone());
                        }
                        started
                    })
                    .unwrap_or(false)
                })
        });
    }

    pub(super) fn branch_operation_blocked(&self, path: &Path) -> Option<&'static str> {
        self.git_write_blocked().or_else(|| {
            self.worktree_has_runs(path)
                .then(|| conduit::i18n::text_static("git_branches.a_cli_task_is_running_in_this"))
        })
    }

    /// Return the exact turns that need a warning, or a non-overridable conflict.
    fn branch_run_conflicts(
        &self,
        path: &Path,
        request: &git::BranchRequest,
    ) -> Result<Vec<String>, &'static str> {
        let mut turns = Vec::new();
        for run in self.session_control.runs.values() {
            match request.run_conflict(path, &run.worktree, run.branch.as_deref()) {
                Some(git::RunConflict::Block) => {
                    return Err(conduit::i18n::text_static(
                        "git_branches.a_cli_task_is_running_in_this",
                    ));
                }
                Some(git::RunConflict::Confirm) => turns.push(run.runtime.identity().to_owned()),
                None => {}
            }
        }
        Ok(turns)
    }

    pub(super) fn git_write_blocked(&self) -> Option<&'static str> {
        if self.closing || !self.writable {
            Some(conduit::i18n::text_static(
                "git_branches.the_application_is_currently_read_only",
            ))
        } else if self.git.operation.is_some() {
            Some(conduit::i18n::text_static(
                "git_branches.a_git_operation_is_already_running_wait",
            ))
        } else if self.git.generation.is_some() {
            Some(conduit::i18n::text_static(
                "git_branches.finish_or_cancel_commit_message_generation_first",
            ))
        } else {
            None
        }
    }

    pub(super) fn start_branch_operation(
        &mut self,
        path: PathBuf,
        request: git::BranchRequest,
        cx: &mut Context<Self>,
    ) -> bool {
        self.start_reviewed_branch_operation(path, request, &[], cx)
    }

    fn start_reviewed_branch_operation(
        &mut self,
        path: PathBuf,
        request: git::BranchRequest,
        warned: &[String],
        cx: &mut Context<Self>,
    ) -> bool {
        let updating = matches!(&request.action, git::BranchAction::Update { .. });
        let blocked =
            self.git_write_blocked()
                .or_else(|| match self.branch_run_conflicts(&path, &request) {
                    Err(reason) => Some(reason),
                    Ok(turns) if turns.iter().any(|id| !warned.contains(id)) => Some(
                        conduit::i18n::text_static("git_branches.a_cli_task_is_running_in_this"),
                    ),
                    Ok(_) => None,
                });
        if let Some(reason) = blocked {
            self.git_feedback(path, reason, true, cx);
            return false;
        }
        if self.selected_workspace_path().as_ref() != Some(&path) {
            self.git_feedback(
                path,
                conduit::i18n::text_static(
                    "git_branches.the_workspace_has_changed_reopen_the_branch",
                ),
                true,
                cx,
            );
            return false;
        }
        if !self.branch_navigation_open() {
            self.show_git_navigation(cx);
        }
        self.git.operation = Some(GitOperation {
            worktree: git::worktree_root(&path),
            probe: git::OperationProbe::start(
                path.clone(),
                git::Operation::Branch(Box::new(request)),
            ),
            draft: String::new(),
            commit_push: None,
            automatic_stage: false,
            incoming_fetch: false,
        });
        self.git.task_worktree = None;
        self.git.task_cleanup = None;
        let message = conduit::i18n::text_static("git_branches.running_git_branch_operation");
        if updating {
            self.git_operation_started_feedback(path, message, cx);
        } else {
            self.git_feedback(path, message, false, cx);
        }
        true
    }

    pub(super) fn git_integration_banner(&self, app: Entity<Self>) -> Option<AnyElement> {
        let repository = self.git.repository.as_ref()?;
        let state = repository.integration?;
        let path = self.selected_workspace_path()?;
        let supported = matches!(
            state,
            git::IntegrationState::Merge | git::IntegrationState::Rebase
        );
        let blocked = self.branch_operation_blocked(&path).is_some();
        let mut banner = v_flex()
            .w_full()
            .p_2()
            .gap_2()
            .rounded(px(8.))
            .bg(rgb(palette().warning_bg))
            .text_size(ui_text_size(12.))
            .text_color(rgb(palette().warning_text))
            .child(conduit::i18n::format(
                "git_branches.in_progress_conflicted_files",
                &[
                    ("arg0", state.label().to_string()),
                    ("arg1", format!("{}", repository.conflicts.len())),
                ],
            ))
            .child(div().text_size(ui_text_size(11.)).child(if supported {
                conduit::i18n::text_static("git_conflicts.banner_hint")
            } else {
                conduit::i18n::text_static("git_branches.finish_or_abort_this_operation_in_the")
            }));
        for conflict in repository.conflicts.iter().take(20) {
            banner = banner.child(div().truncate().child(conflict.clone()));
        }
        if !repository.conflicts.is_empty() {
            let app = app.clone();
            banner = banner.child(
                Button::new("git-resolve-conflicts")
                    .small()
                    .label(conduit::i18n::text("git_conflicts.title"))
                    .on_click(move |_, window, cx| {
                        app.update(cx, |app, cx| app.open_git_conflicts(window, cx));
                    }),
            );
        }
        if repository.conflicts.len() > 20 {
            banner = banner.child(conduit::i18n::text_static(
                "git_branches.run_git_status_in_the_terminal_to",
            ));
        }
        if supported {
            let mut buttons = h_flex().gap_2();
            for (label, action) in [
                (
                    conduit::i18n::text_static("git_branches.continue"),
                    git::BranchAction::Continue(state),
                ),
                (
                    conduit::i18n::text_static("git_branches.abort"),
                    git::BranchAction::Abort(state),
                ),
            ] {
                let view = app.clone();
                let path = path.clone();
                let request = git::BranchRequest {
                    expected: repository.context.clone(),
                    selected: None,
                    action: action.clone(),
                };
                let snapshot = repository.clone();
                let continuing = matches!(action, git::BranchAction::Continue(_));
                buttons = buttons.child(
                    Button::new(SharedString::from(format!("git-recovery-{label}")))
                        .debug_selector(move || {
                            if continuing {
                                "git-recovery-continue".into()
                            } else {
                                "git-recovery-abort".into()
                            }
                        })
                        .label(label)
                        .small()
                        .ghost()
                        .disabled(
                            blocked
                                || (matches!(action, git::BranchAction::Continue(_))
                                    && !repository.conflicts.is_empty()),
                        )
                        .on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| {
                                if matches!(action, git::BranchAction::Abort(_)) {
                                    open_form(
                                        cx.entity(),
                                        path.clone(),
                                        snapshot.clone(),
                                        request.clone(),
                                        FormKind::Confirm(action.clone()),
                                        window,
                                        cx,
                                    );
                                } else {
                                    this.start_branch_operation(path.clone(), request.clone(), cx);
                                }
                            });
                        }),
                );
            }
            banner = banner.child(buttons);
        }
        Some(banner.into_any_element())
    }
}

fn worktree_target_path(parent: &Path, branch: &str) -> String {
    let name = branch
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("worktree");
    display_path(&parent.join(name))
}

struct BranchForm {
    task: Option<crate::workflow::WorkItem>,
    app: WeakEntity<ConduitApp>,
    workspace: PathBuf,
    request: git::BranchRequest,
    kind: FormKind,
    focus: FocusHandle,
    fields: Vec<(String, Entity<InputState>)>,
    toggle: bool,
    warned_turns: Vec<String>,
    helper: String,
    error: Option<String>,
    push_review: Option<Entity<push::PushReview>>,
    _subscriptions: Vec<Subscription>,
}

pub(super) fn open_form(
    app: Entity<ConduitApp>,
    workspace: PathBuf,
    repository: git::Repository,
    request: git::BranchRequest,
    kind: FormKind,
    window: &mut Window,
    cx: &mut Context<ConduitApp>,
) {
    let (title, form) = make_form(app, workspace, repository, request, kind, window, cx);
    open_form_dialog(title, form, window, cx);
}

fn open_form_dialog(
    title: &'static str,
    form: Entity<BranchForm>,
    window: &mut Window,
    cx: &mut Context<ConduitApp>,
) {
    let (compact, max_width) = match form.read(cx).kind {
        FormKind::Create | FormKind::Rename => (true, 320.),
        FormKind::Worktree => (true, 420.),
        FormKind::Push => (true, 960.),
        _ => (false, 560.),
    };
    let focus = form.focus_handle(cx);
    window.open_dialog(cx, move |dialog, window, _| {
        let viewport = window.viewport_size();
        let confirm = form.clone();
        dialog
            .title(
                div()
                    .when(compact, |title| title.text_size(ui_text_size(13.)))
                    .child(title),
            )
            .w(px((f32::from(viewport.width) - 48.).clamp(280., max_width)))
            .when(compact, |dialog| {
                dialog.centered().entrance(DialogEntrance::Fade).p_3()
            })
            .on_ok(move |_, _, cx| confirm.update(cx, |form, cx| form.submit(cx)))
            .content({
                let form = form.clone();
                move |content, _, _| content.child(form.clone())
            })
    });
    if compact {
        focus.focus(window, cx);
    }
}

fn make_form(
    app: Entity<ConduitApp>,
    workspace: PathBuf,
    repository: git::Repository,
    request: git::BranchRequest,
    kind: FormKind,
    window: &mut Window,
    cx: &mut Context<ConduitApp>,
) -> (&'static str, Entity<BranchForm>) {
    let selected = request
        .selected
        .as_ref()
        .map(|b| b.name.as_str())
        .unwrap_or("HEAD");
    let (title, helper, fields, toggle) = match &kind {
        FormKind::Create => (
            conduit::i18n::text_static("git_branches.new_branch"),
            conduit::i18n::format(
                "git_branches.create_a_branch_from",
                &[("selected", selected.to_string())],
            ),
            vec![(
                conduit::i18n::text_static("git_branches.branch_name"),
                String::new(),
            )],
            true,
        ),
        FormKind::Rename => (
            conduit::i18n::text_static("git_branches.rename_branch"),
            conduit::i18n::text_static("git_branches.only_the_local_branch_will_be_renamed").into(),
            vec![(
                conduit::i18n::text_static("git_branches.branch_name"),
                selected.into(),
            )],
            false,
        ),
        FormKind::Push => {
            let branch = request.selected.as_ref().unwrap();
            let remote = branch
                .upstream_remote
                .clone()
                .or_else(|| {
                    repository
                        .remotes
                        .iter()
                        .find(|r| r.as_str() == "origin")
                        .cloned()
                })
                .or_else(|| repository.remotes.first().cloned())
                .unwrap_or_default();
            let destination = branch
                .upstream_ref
                .as_deref()
                .and_then(|r| r.strip_prefix("refs/heads/"))
                .unwrap_or(selected)
                .to_string();
            (
                conduit::i18n::text_static("git_branches.push_branch"),
                conduit::i18n::format(
                    "git_push.review_branch",
                    &[("branch", selected.to_string())],
                ),
                vec![
                    (conduit::i18n::text_static("git_branches.remote"), remote),
                    (
                        conduit::i18n::text_static("git_branches.target_branch"),
                        destination,
                    ),
                ],
                branch.upstream.is_none(),
            )
        }
        FormKind::Worktree => {
            let branch_name = format!(
                "{}-worktree",
                selected.rsplit('/').next().unwrap_or("branch")
            );
            let parent = git::worktree_root(&workspace)
                .parent()
                .unwrap_or(&workspace)
                .to_path_buf();
            (
                conduit::i18n::text_static("git_branches.create_worktree"),
                conduit::i18n::format(
                    "git_branches.create_a_separate_working_directory_from_and",
                    &[("selected", selected.to_string())],
                ),
                vec![
                    (
                        conduit::i18n::text_static("git_branches.target_directory_absolute_path"),
                        worktree_target_path(&parent, &branch_name),
                    ),
                    (
                        conduit::i18n::text_static("git_branches.new_branch_name_optional"),
                        branch_name,
                    ),
                ],
                false,
            )
        }
        FormKind::Confirm(action) => {
            let (title, helper) = match action {
                git::BranchAction::Checkout
                | git::BranchAction::CheckoutUpdate { .. }
                | git::BranchAction::Update { .. } => (
                    match action {
                        git::BranchAction::Checkout => {
                            conduit::i18n::text_static("git_branches.menu_checkout")
                        }
                        git::BranchAction::CheckoutUpdate { .. } => {
                            conduit::i18n::text_static("git_branches.menu_checkout_and_update")
                        }
                        _ => conduit::i18n::text_static("git_branches.menu_update"),
                    },
                    selected.to_owned(),
                ),
                git::BranchAction::Delete => (
                    conduit::i18n::text_static("git_branches.delete_local_branch"),
                    conduit::i18n::format(
                        "git_branches.delete_normal_deletion_rejects_unmerged_branches_the",
                        &[("selected", selected.to_string())],
                    ),
                ),
                git::BranchAction::Merge => (
                    conduit::i18n::text_static("git_branches.merge_branch"),
                    conduit::i18n::format(
                        "git_branches.merge_into_if_conflicts_occur_resolve_them",
                        &[
                            ("selected", selected.to_string()),
                            ("arg0", repository.current.to_string()),
                        ],
                    ),
                ),
                git::BranchAction::Rebase => (
                    conduit::i18n::text_static("git_branches.rebase_current_branch"),
                    conduit::i18n::format(
                        "git_branches.rebase_onto_this_rewrites_the_current_branch",
                        &[
                            ("arg0", repository.current.to_string()),
                            ("selected", selected.to_string()),
                        ],
                    ),
                ),
                git::BranchAction::CheckoutRebase => (
                    conduit::i18n::text_static("git_branches.switch_and_rebase"),
                    conduit::i18n::format(
                        "git_branches.switch_to_then_rebase_it_onto_this",
                        &[
                            ("selected", selected.to_string()),
                            ("arg0", repository.current.to_string()),
                        ],
                    ),
                ),
                git::BranchAction::Abort(state) => (
                    conduit::i18n::text_static("git_branches.abort_git_operation"),
                    conduit::i18n::format(
                        "git_branches.abort_the_ongoing_git_will_try_to",
                        &[("arg0", state.label().to_string())],
                    ),
                ),
                _ => (
                    conduit::i18n::text_static("git_branches.git_operation"),
                    conduit::i18n::text_static("git_branches.run_this_operation").into(),
                ),
            };
            (title, helper, vec![], false)
        }
    };
    let form = cx.new(|cx| {
        let fields: Vec<_> = fields
            .into_iter()
            .map(|(label, value)| {
                (
                    label.into(),
                    cx.new(|cx| {
                        InputState::new(window, cx)
                            .placeholder(label)
                            .default_value(value)
                    }),
                )
            })
            .collect();
        let push_review = matches!(kind, FormKind::Push).then(|| {
            cx.new(|cx| {
                let mut review = push::PushReview::new(workspace.clone(), request.clone());
                review.reload(
                    fields[0].1.read(cx).value().trim().to_string(),
                    fields[1].1.read(cx).value().trim().to_string(),
                    cx,
                );
                review
            })
        });
        let mut subscriptions: Vec<_> = fields
            .iter()
            .map(|(_, input)| {
                cx.subscribe(input, |this: &mut BranchForm, _, event: &InputEvent, cx| {
                    this.error = None;
                    if matches!(event, InputEvent::Change)
                        && let Some(review) = &this.push_review
                    {
                        let remote = this.fields[0].1.read(cx).value().trim().to_string();
                        let destination = this.fields[1].1.read(cx).value().trim().to_string();
                        review.update(cx, |review, cx| review.reload(remote, destination, cx));
                    }
                    cx.notify();
                })
            })
            .collect();
        if let Some(review) = &push_review {
            subscriptions.push(cx.observe(review, |_, _, cx| cx.notify()));
        }
        BranchForm {
            task: None,
            app: app.downgrade(),
            workspace,
            request,
            kind,
            focus: cx.focus_handle(),
            fields,
            toggle,
            warned_turns: Vec::new(),
            helper,
            error: None,
            push_review,
            _subscriptions: subscriptions,
        }
    });
    (title, form)
}

impl Focusable for BranchForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields
            .first()
            .map(|(_, input)| input.focus_handle(cx))
            .unwrap_or_else(|| self.focus.clone())
    }
}

impl BranchForm {
    fn close(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
    }

    fn browse_worktree_parent(&self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                conduit::i18n::text_static(
                    "git_branches.choose_the_parent_directory_for_the_worktree",
                )
                .into(),
            ),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = chosen.await
                && let Some(parent) = paths.first()
            {
                let parent = parent.clone();
                let _ = this.update_in(cx, |this, window, cx| {
                    let branch = this.fields[1].1.read(cx).value().to_string();
                    this.fields[0].1.update(cx, |input, cx| {
                        input.set_value(worktree_target_path(&parent, &branch), window, cx);
                        input.focus_handle(cx).focus(window, cx);
                    });
                });
            }
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let values: Vec<_> = self
            .fields
            .iter()
            .map(|(_, field)| field.read(cx).value().to_string().trim().to_string())
            .collect();
        let action = match &self.kind {
            FormKind::Create => git::BranchAction::Create {
                name: values[0].clone(),
                checkout: self.toggle,
            },
            FormKind::Rename => git::BranchAction::Rename(values[0].clone()),
            FormKind::Push => git::BranchAction::Push {
                remote: values[0].clone(),
                destination: values[1].clone(),
                set_upstream: self.toggle,
            },
            FormKind::Worktree => git::BranchAction::Worktree {
                path: PathBuf::from(&values[0]),
                new_branch: (!values[1].is_empty()).then(|| values[1].clone()),
            },
            FormKind::Confirm(action) => action.clone(),
        };
        if values.first().is_some_and(|s| s.is_empty())
            || (matches!(self.kind, FormKind::Push) && values[1].is_empty())
        {
            self.error = Some(
                conduit::i18n::text_static("git_branches.complete_the_required_fields").into(),
            );
            cx.notify();
            return false;
        }
        if let Some(review) = &self.push_review
            && !review.read(cx).ready(&values[0], &values[1])
        {
            return false;
        }
        let request = git::BranchRequest {
            action,
            ..self.request.clone()
        };
        let started = self
            .app
            .update(cx, |this, cx| {
                let started = this.start_reviewed_branch_operation(
                    self.workspace.clone(),
                    request,
                    &self.warned_turns,
                    cx,
                );
                if started {
                    this.git.task_worktree = self.task.clone();
                }
                started
            })
            .unwrap_or(false);
        if !started {
            self.error = Some(
                conduit::i18n::text_static(
                    "git_branches.operation_did_not_start_check_whether_the",
                )
                .into(),
            );
            cx.notify();
        }
        started
    }
}

impl Render for BranchForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let worktree = matches!(self.kind, FormKind::Worktree);
        let compact = worktree
            || matches!(
                self.kind,
                FormKind::Create | FormKind::Rename | FormKind::Push
            );
        let mut body = v_flex()
            .id("branch-form")
            .debug_selector(|| "branch-form".into())
            .w_full()
            .gap_3()
            .text_size(ui_text_size(13.))
            .when(compact, |body| {
                body.key_context("GitBranchForm")
                    .track_focus(&self.focus)
                    .gap_2()
                    .font_normal()
                    .text_size(ui_text_size(12.))
                    .on_action(cx.listener(|this, _: &CancelBranchForm, window, cx| {
                        cx.stop_propagation();
                        this.close(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &SubmitBranchForm, window, cx| {
                        cx.stop_propagation();
                        if this.submit(cx) {
                            this.close(window, cx);
                        }
                    }))
            })
            .child(
                div()
                    .text_color(rgb(palette().muted))
                    .when(compact, |helper| helper.line_height(relative(1.35)))
                    .child(self.helper.clone()),
            );
        let mut push_fields = h_flex().w_full().min_w_0().gap_3();
        for (index, (label, input)) in self.fields.iter().enumerate() {
            let directory = worktree && index == 0;
            let field = v_flex()
                .gap_1()
                .when(
                    !compact || worktree || self.push_review.is_some(),
                    |field| field.child(label.clone()),
                )
                .child(
                    h_flex()
                        .id(("branch-form-field-row", index))
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap_2()
                        .when(directory, |row| {
                            row.debug_selector(|| "worktree-path-row".into())
                        })
                        .child(
                            Input::new(input)
                                .aria_label(label.clone())
                                .flex_1()
                                .min_w_0()
                                // Input::h only sizes multiline editors.
                                .when(compact, |input| input.small().h_7())
                                .when(!compact, |input| input.h_8()),
                        )
                        .when(directory, |row| {
                            row.child(
                                Button::new("worktree-browse")
                                    .debug_selector(|| "worktree-browse".into())
                                    .icon(FullIconName::FolderOpen)
                                    .tooltip(conduit::i18n::text_static(
                                        "git_branches.choose_parent_directory",
                                    ))
                                    .accessibility_label(conduit::i18n::text_static(
                                        "git_branches.choose_parent_directory",
                                    ))
                                    .small()
                                    .ghost()
                                    .w(px(28.))
                                    .h(px(28.))
                                    .min_w_0()
                                    .p_0()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browse_worktree_parent(window, cx)
                                    })),
                            )
                        }),
                );
            if self.push_review.is_some() {
                push_fields = push_fields.child(field.flex_1().min_w_0());
            } else {
                body = body.child(field);
            }
        }
        if let Some(review) = &self.push_review {
            body = body.child(push_fields).child(review.clone());
        }
        let toggle = match self.kind {
            FormKind::Create => Some(if self.toggle && !compact {
                conduit::i18n::text_static("git_branches.switch_after_creation")
            } else {
                conduit::i18n::text_static("git_branches.switch_after_creation_77d27c")
            }),
            FormKind::Push => Some(if self.toggle && !compact {
                conduit::i18n::text_static("git_branches.set_upstream")
            } else {
                conduit::i18n::text_static("git_branches.set_upstream_7cb6a8")
            }),
            _ => None,
        };
        if let Some(label) = toggle {
            body = if compact {
                body.child(
                    Checkbox::new("branch-form-toggle")
                        .debug_selector(|| "branch-form-toggle".into())
                        .label(label)
                        .small()
                        .checked(self.toggle)
                        .h(px(20.))
                        .items_center()
                        .on_click(cx.listener(|this, checked, _, cx| {
                            this.toggle = *checked;
                            cx.notify();
                        })),
                )
            } else {
                body.child(
                    Button::new("branch-form-toggle")
                        .label(label)
                        .small()
                        .ghost()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.toggle = !this.toggle;
                            cx.notify();
                        })),
                )
            };
        }
        // Only a warning actually displayed for these turns authorizes submit.
        self.warned_turns.clear();
        let action = match &self.kind {
            FormKind::Create if self.toggle => Some(git::BranchAction::Create {
                name: String::new(),
                checkout: true,
            }),
            FormKind::Confirm(action) => Some(action.clone()),
            _ => None,
        };
        if let Some(action) = action
            && let Some(app) = self.app.upgrade()
        {
            let request = git::BranchRequest {
                action,
                ..self.request.clone()
            };
            self.warned_turns = app
                .read(cx)
                .branch_run_conflicts(&self.workspace, &request)
                .unwrap_or_default();
        }
        if !self.warned_turns.is_empty() {
            body = body.child(
                div()
                    .id("branch-run-warning")
                    .debug_selector(|| "branch-run-warning".into())
                    .text_color(rgb(palette().danger_text))
                    .child(conduit::i18n::text_static(
                        "git_branches.running_worktree_warning",
                    )),
            );
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .id("branch-form-error")
                    .debug_selector(|| "branch-form-error".into())
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        let submit = Button::new("branch-form-submit")
            .debug_selector(|| "branch-form-submit".into())
            .label(match self.kind {
                FormKind::Create | FormKind::Worktree => {
                    conduit::i18n::text_static("git_branches.create")
                }
                FormKind::Rename => conduit::i18n::text_static("git_branches.save"),
                FormKind::Push => conduit::i18n::text_static("git_push.push"),
                _ => conduit::i18n::text_static("git_branches.confirm"),
            })
            .small()
            .primary()
            .disabled(self.push_review.as_ref().is_some_and(|review| {
                !review.read(cx).ready(
                    self.fields[0].1.read(cx).value().trim(),
                    self.fields[1].1.read(cx).value().trim(),
                )
            }))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.submit(cx) {
                    this.close(window, cx);
                }
            }));
        body.child(
            h_flex()
                .gap_2()
                .justify_end()
                .child(
                    Button::new("branch-form-cancel")
                        .debug_selector(|| "branch-form-cancel".into())
                        .label(conduit::i18n::text_static("git_branches.cancel"))
                        .small()
                        .ghost()
                        .when(compact, |button| button.h(px(28.)))
                        .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
                )
                .child(submit.when(compact, |button| button.h(px(28.)))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{display_path, worktree_target_path};
    #[cfg(windows)]
    use std::path::Path;

    #[test]
    fn worktree_target_paths_preserve_unicode_and_use_the_branch_leaf() {
        let parent = std::env::temp_dir().join("中文 工作空间");
        assert_eq!(
            worktree_target_path(&parent, "feature/紧凑布局"),
            display_path(&parent.join("紧凑布局"))
        );
        assert_eq!(
            worktree_target_path(&parent, ""),
            display_path(&parent.join("worktree"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn worktree_target_paths_hide_windows_verbatim_prefixes() {
        for (parent, expected) in [
            (r"\\?\C:\中文 工作空间", r"C:\中文 工作空间\新分支"),
            (
                r"\\?\UNC\server\共享 工作空间",
                r"\\server\共享 工作空间\新分支",
            ),
        ] {
            assert_eq!(
                worktree_target_path(Path::new(parent), "feature/新分支"),
                expected
            );
        }
    }
}
