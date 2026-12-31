use super::*;

fn is_primary_branch(branch: &git::BranchInfo, remotes: &[String]) -> bool {
    let name = if branch.remote {
        remotes
            .iter()
            .filter_map(|remote| branch.name.strip_prefix(&format!("{remote}/")))
            .min_by_key(|name| name.len())
            .unwrap_or(&branch.name)
    } else {
        &branch.name
    };
    matches!(name, "main" | "master")
}

/// Presentation-only folders; leaf rows keep the original branch and repository index.
struct BranchFolder<'a> {
    path: String,
    depth: usize,
    folders: std::collections::BTreeMap<&'a str, BranchFolder<'a>>,
    branches: Vec<(usize, &'a git::BranchInfo)>,
}

impl<'a> BranchFolder<'a> {
    fn new(path: String, depth: usize) -> Self {
        Self {
            path,
            depth,
            folders: Default::default(),
            branches: Vec::new(),
        }
    }

    fn insert(&mut self, name: &'a str, index: usize, branch: &'a git::BranchInfo) {
        if let Some((prefix, rest)) = name.split_once('/') {
            self.folders
                .entry(prefix)
                .or_insert_with(|| Self::new(format!("{}/{prefix}", self.path), self.depth + 1))
                .insert(rest, index, branch);
        } else {
            self.branches.push((index, branch));
        }
    }
}

pub(crate) struct BranchTree {
    view: WeakEntity<GitLogView>,
    _subscription: Subscription,
}
impl BranchTree {
    pub(super) fn new(view: WeakEntity<GitLogView>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(
            &view.upgrade().expect("branch manager exists"),
            |_, _, cx| cx.notify(),
        );
        Self {
            view,
            _subscription: subscription,
        }
    }
}
impl Render for BranchTree {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.view
            .update(cx, |view, cx| view.render_tree(cx))
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl GitLogView {
    fn favorite_refs(&self, cx: &App) -> HashSet<String> {
        self.favorite_scope
            .as_ref()
            .and_then(|scope| {
                self.app
                    .upgrade()
                    .and_then(|app| app.read(cx).store.git.favorite_branches.get(scope).cloned())
            })
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    fn toggle_favorite(&self, reference: String, cx: &mut Context<Self>) {
        let (Some(app), Some(scope)) = (self.app.upgrade(), self.favorite_scope.clone()) else {
            return;
        };
        app.update(cx, |app, cx| {
            let favorites = app.store.git.favorite_branches.entry(scope).or_default();
            if favorites.contains(&reference) {
                favorites.retain(|r| r != &reference);
            } else {
                favorites.push(reference);
            }
            app.persist();
            cx.notify();
        });
        cx.notify();
    }

    fn group_header(
        &self,
        id: String,
        label: String,
        expanded: bool,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let click_id = id.clone();
        h_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .w_full()
            .h(px(30.))
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .min_w_0()
            .pl(px(12. + depth as f32 * 16.))
            .pr_2()
            .cursor_pointer()
            .text_size(ui_text_size(12.))
            .text_color(rgb(palette().muted))
            .hover(|row| row.bg(rgb(palette().surface_hover)))
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(px(13.))
                .flex_shrink_0(),
            )
            .when(depth > 0, |row| {
                row.child(
                    Icon::new(if expanded {
                        IconName::FolderOpen
                    } else {
                        IconName::Folder
                    })
                    .size(px(13.)),
                )
            })
            .child(div().flex_1().min_w_0().truncate().child(label))
            .on_click(cx.listener(move |this, _, _, cx| {
                match click_id.as_str() {
                    "git-branches-local-section" => this.interaction.update(cx, |s, cx| {
                        s.local_expanded = !s.local_expanded;
                        cx.notify();
                    }),
                    "git-branches-remote-section" => this.interaction.update(cx, |s, cx| {
                        s.remote_expanded = !s.remote_expanded;
                        cx.notify();
                    }),
                    _ => {
                        if !this.collapsed.remove(&click_id) {
                            this.collapsed.insert(click_id.clone());
                        }
                    }
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn branch_folder(
        &self,
        folder: &BranchFolder<'_>,
        favorites: &HashSet<String>,
        searching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut rows = v_flex().w_full().min_w_0().flex_shrink_0();
        let primary = |branch: &git::BranchInfo| {
            self.repository
                .as_ref()
                .is_some_and(|repository| is_primary_branch(branch, &repository.remotes))
        };
        for (index, branch) in folder.branches.iter().filter(|(_, branch)| primary(branch)) {
            rows = rows.child(self.branch_row(*index, branch, folder.depth, favorites, cx));
        }
        for (name, child) in &folder.folders {
            let id = format!("git-branch-folder-{}", child.path);
            let expanded = searching || !self.collapsed.contains(&id);
            rows = rows.child(self.group_header(id, (*name).into(), expanded, child.depth, cx));
            if expanded {
                rows = rows.child(self.branch_folder(child, favorites, searching, cx));
            }
        }
        for (index, branch) in folder
            .branches
            .iter()
            .filter(|(_, branch)| !primary(branch))
        {
            rows = rows.child(self.branch_row(*index, branch, folder.depth, favorites, cx));
        }
        rows.into_any_element()
    }

    fn branch_row(
        &self,
        index: usize,
        branch: &git::BranchInfo,
        depth: usize,
        favorites: &HashSet<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(app) = self.app.upgrade() else {
            return div().into_any_element();
        };
        let current = self
            .repository
            .as_ref()
            .and_then(|r| r.context.current_ref.as_ref())
            == Some(&branch.full_ref);
        let incoming = (current && !branch.remote)
            .then(|| app.read(cx).incoming_commits())
            .flatten();
        let selected = self.query.reference.as_ref() == Some(&branch.full_ref);
        let menu_active = self.interaction.read(cx).menu_ref.as_ref() == Some(&branch.full_ref);
        let favorite = favorites.contains(&branch.full_ref);
        let primary = self
            .repository
            .as_ref()
            .is_some_and(|repository| is_primary_branch(branch, &repository.remotes));
        let group: SharedString = format!("git-branch-row-{index}").into();
        let reference = branch.full_ref.clone();
        let star_ref = reference.clone();
        let host = self.host();
        let button_host = host.clone();
        let button_info = branch.clone();
        let button_app = app.clone();
        let menu_info = branch.clone();
        let name = branch.name.clone();
        let caption = name.rsplit('/').next().unwrap_or(&name).to_string();
        let hint = format!(
            "{}{}{}",
            name,
            branch
                .upstream
                .as_ref()
                .map(|u| conduit::i18n::format(
                    "git_log.tree.tracking",
                    &[("arg0", u.trim_start_matches("refs/remotes/").to_string())]
                ))
                .unwrap_or_default(),
            branch
                .occupied
                .as_ref()
                .map(|p| format!(" · {}", display_path(p)))
                .unwrap_or_default()
        );
        h_flex()
            .id(("git-branch-row", index))
            .debug_selector(move || format!("git-branch-row-{index}"))
            .group(group.clone())
            .relative()
            .h(px(30.))
            .flex_shrink_0()
            .w_full()
            .min_w_0()
            .pl(px(40. + depth as f32 * 16.))
            .pr(px(60.))
            .gap_1()
            .items_center()
            .cursor_pointer()
            .when(selected || menu_active, |row| {
                row.bg(rgb(palette().surface_hover))
            })
            .hover(|row| row.bg(rgb(palette().surface_hover)))
            .on_click(
                cx.listener(move |this, _, _, cx| this.select_ref(Some(reference.clone()), cx)),
            )
            .context_menu(move |menu, window, cx| {
                git_branches::branch_menu(
                    menu,
                    app.clone(),
                    menu_info.clone(),
                    host.clone(),
                    window,
                    cx,
                )
            })
            // Primary branches retain their yellow star even when checked out.
            .child(
                Icon::new(if primary {
                    FullIconName::Star
                } else if current {
                    FullIconName::Check
                } else if favorite {
                    FullIconName::Star
                } else {
                    FullIconName::GitBranch
                })
                .size(px(13.))
                .flex_shrink_0()
                .text_color(rgb(if primary {
                    palette().warning_accent
                } else if current {
                    palette().git_added_text
                } else if favorite {
                    palette().warning_accent
                } else {
                    palette().muted
                })),
            )
            .child(
                h_flex()
                    .id(("git-branch-name", index))
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .text_size(ui_text_size(12.))
                    .when(current, |row| row.font_semibold())
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(hint.clone()).build(window, cx)
                    })
                    .child(div().min_w_0().truncate().child(caption)),
            )
            .when_some(incoming, |row, (count, tooltip)| {
                row.child(
                    div()
                        .id(("git-branch-incoming", index))
                        .debug_selector(move || format!("git-branch-incoming-{index}"))
                        .aria_label(tooltip.clone())
                        .flex_shrink_0()
                        .rounded(px(4.))
                        .px(px(4.))
                        .bg(rgb(palette().surface_strong))
                        .text_color(rgb(palette().focus))
                        .text_size(ui_text_size(11.))
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(tooltip.clone())
                                .build(window, cx)
                        })
                        .child(if count > 99 {
                            "↓99+".into()
                        } else {
                            format!("↓{count}")
                        }),
                )
            })
            .child(
                h_flex()
                    .absolute()
                    .right(px(4.))
                    .top(px(3.))
                    .gap_1()
                    .w(px(52.))
                    .h(px(24.))
                    .child(
                        Button::new(("git-branch-favorite", index))
                            .debug_selector(move || format!("git-branch-favorite-{index}"))
                            .ghost()
                            .small()
                            .compact()
                            .w(px(24.))
                            .h(px(24.))
                            .flex_shrink_0()
                            .icon(FullIconName::Star)
                            .selected(favorite)
                            .opacity(0.)
                            .group_hover(group.clone(), |style| style.opacity(1.))
                            .focus(|style| style.opacity(1.))
                            .tooltip(if favorite {
                                conduit::i18n::text_static("git_log.tree.unfavorite")
                            } else {
                                conduit::i18n::text_static("git_log.tree.favorite_branch")
                            })
                            .accessibility_label(if favorite {
                                conduit::i18n::text_static("git_log.tree.unfavorite_branch")
                            } else {
                                conduit::i18n::text_static("git_log.tree.favorite_branch")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_favorite(star_ref.clone(), cx);
                            })),
                    )
                    .child(
                        div().size(px(24.)).flex_shrink_0().child(
                            Button::new(("git-branch-actions", index))
                                .debug_selector(move || format!("git-branch-actions-{index}"))
                                .ghost()
                                .small()
                                .compact()
                                .w(px(24.))
                                .h(px(24.))
                                .flex_shrink_0()
                                .icon(FullIconName::Ellipsis)
                                .selected(menu_active)
                                .opacity(if menu_active { 1. } else { 0. })
                                .group_hover(group, |style| style.opacity(1.))
                                .focus(|style| style.opacity(1.))
                                .tooltip(conduit::i18n::format(
                                    "git_log.tree.branch_actions_for",
                                    &[("name", name.to_string())],
                                ))
                                .accessibility_label(conduit::i18n::format(
                                    "git_log.tree.branch_actions_for",
                                    &[("name", name.to_string())],
                                ))
                                .dropdown_menu(move |menu, window, cx| {
                                    git_branches::branch_menu(
                                        menu,
                                        button_app.clone(),
                                        button_info.clone(),
                                        button_host.clone(),
                                        window,
                                        cx,
                                    )
                                }),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_tree(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let favorites = self.favorite_refs(cx);
        let search = self.branch_search.read(cx).value().to_lowercase();
        let searching = !search.is_empty();
        let picker = self.app.upgrade().map(|app| {
            let path = self.workspace.clone().unwrap_or_default();
            let label = self
                .workspace
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| {
                    conduit::i18n::text_static("git_log.tree.select_workspace").into()
                });
            app.update(cx, |app, cx| {
                app.navigation_workspace_picker("branches-workspace", label, path, cx)
            })
        });
        let mut list = v_flex()
            .id("git-branches")
            .debug_selector(|| "git-branches".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll();
        let all_selected = self.query.reference.is_none();
        list = list.child(
            h_flex()
                .id("git-log-all-branches")
                .debug_selector(|| "git-log-all-branches".into())
                .h(px(30.))
                .flex_shrink_0()
                .px_3()
                .items_center()
                .gap_2()
                .cursor_pointer()
                .text_size(ui_text_size(12.))
                .when(all_selected, |row| row.bg(rgb(palette().surface_hover)))
                .hover(|row| row.bg(rgb(palette().surface_hover)))
                .child(
                    Icon::new(FullIconName::GitFork)
                        .size(px(13.))
                        .flex_shrink_0(),
                )
                .child(conduit::i18n::text_static("git_log.tree.all_branches"))
                .on_click(cx.listener(|this, _, _, cx| this.select_ref(None, cx))),
        );
        if let Some(repository) = &self.repository {
            list = list.child(
                h_flex()
                    .id("git-log-head")
                    .debug_selector(|| "git-log-head".into())
                    .h(px(30.))
                    .flex_shrink_0()
                    .px_3()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .text_size(ui_text_size(12.))
                    .when(self.query.reference.as_deref() == Some("HEAD"), |row| {
                        row.bg(rgb(palette().surface_hover))
                    })
                    .hover(|row| row.bg(rgb(palette().surface_hover)))
                    .child(
                        Icon::new(FullIconName::GitCommitHorizontal)
                            .size(px(13.))
                            .flex_shrink_0(),
                    )
                    .child(div().min_w_0().truncate().child(format!(
                        "HEAD · {}{}",
                        repository.current,
                        if repository.detached {
                            conduit::i18n::text_static("git_log.tree.detached")
                        } else {
                            conduit::i18n::text_static("git_log.tree.current_branch")
                        }
                    )))
                    .on_click(
                        cx.listener(|this, _, _, cx| this.select_ref(Some("HEAD".into()), cx)),
                    ),
            );
            let mut branches: Vec<_> = repository
                .branch_info
                .iter()
                .enumerate()
                .filter(|(_, b)| b.name.to_lowercase().contains(&search))
                .map(|(i, b)| (i, b.clone()))
                .collect();
            branches.sort_by_key(|(_, b)| {
                (
                    !is_primary_branch(b, &repository.remotes),
                    !favorites.contains(&b.full_ref),
                    repository.context.current_ref.as_ref() != Some(&b.full_ref),
                    b.name.clone(),
                )
            });
            let local_expanded = self.interaction.read(cx).local_expanded || searching;
            let remote_expanded = self.interaction.read(cx).remote_expanded || searching;
            list = list.child(self.group_header(
                "git-branches-local-section".into(),
                conduit::i18n::text_static("git_log.tree.local_branches").into(),
                local_expanded,
                0,
                cx,
            ));
            if local_expanded {
                let mut folder = BranchFolder::new("refs/heads".into(), 0);
                for (index, branch) in branches.iter().filter(|(_, b)| !b.remote) {
                    folder.insert(&branch.name, *index, branch);
                }
                list = list.child(self.branch_folder(&folder, &favorites, searching, cx));
            }
            list = list.child(self.group_header(
                "git-branches-remote-section".into(),
                conduit::i18n::text_static("git_log.tree.remote_branches").into(),
                remote_expanded,
                0,
                cx,
            ));
            if remote_expanded {
                let mut remotes: std::collections::BTreeMap<String, BranchFolder<'_>> =
                    Default::default();
                for (index, branch) in branches.iter().filter(|(_, b)| b.remote) {
                    let remote = repository
                        .remotes
                        .iter()
                        .filter(|r| branch.name.starts_with(&format!("{r}/")))
                        .max_by_key(|r| r.len())
                        .cloned()
                        .unwrap_or_else(|| {
                            branch.name.split('/').next().unwrap_or("remote").into()
                        });
                    let name = branch
                        .name
                        .strip_prefix(&format!("{remote}/"))
                        .unwrap_or(&branch.name);
                    remotes
                        .entry(remote.clone())
                        .or_insert_with(|| BranchFolder::new(format!("refs/remotes/{remote}"), 1))
                        .insert(name, *index, branch);
                }
                for (remote, folder) in remotes {
                    let id = format!("git-remote-{remote}");
                    let expanded = !self.collapsed.contains(&id) || searching;
                    list = list.child(self.group_header(id, remote, expanded, 1, cx));
                    if expanded {
                        list = list.child(self.branch_folder(&folder, &favorites, searching, cx));
                    }
                }
            }
            if repository.truncated {
                list = list.child(div().p_2().text_size(ui_text_size(11.)).child(
                    conduit::i18n::text_static("git_log.tree.branch_display_limit_reached"),
                ));
            }
        } else {
            list = list.child(
                div()
                    .p_3()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(palette().muted))
                    .child(if self.workspace.is_none() {
                        conduit::i18n::text_static("git_log.tree.add_or_select_a_workspace_to_view")
                    } else {
                        conduit::i18n::text_static("git_log.tree.detecting_git_repository")
                    }),
            );
        }
        let expanded = !self.collapsed.contains("git-tags-section") || searching;
        list = list.child(self.group_header(
            "git-tags-section".into(),
            conduit::i18n::text_static("git_log.tree.tags").into(),
            expanded,
            0,
            cx,
        ));
        if expanded && let Some(history) = &self.history {
            for (index, reference) in history
                .tags
                .iter()
                .enumerate()
                .filter(|(_, r)| r.to_lowercase().contains(&search))
            {
                let selected = self.query.reference.as_ref() == Some(reference);
                let value = reference.clone();
                list = list.child(
                    h_flex()
                        .id(("git-log-tag", index))
                        .debug_selector(move || format!("git-log-tag-{index}"))
                        .h(px(28.))
                        .flex_shrink_0()
                        .w_full()
                        .min_w_0()
                        .pl_5()
                        .pr_2()
                        .gap_2()
                        .items_center()
                        .cursor_pointer()
                        .when(selected, |row| row.bg(rgb(palette().surface_hover)))
                        .hover(|row| row.bg(rgb(palette().surface_hover)))
                        .child(Icon::new(FullIconName::Tag).size(px(12.)))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_size(12.))
                                .child(reference.trim_start_matches("refs/tags/").to_string()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.select_ref(Some(value.clone()), cx)
                        })),
                );
            }
            if history.tags_truncated {
                list = list.child(
                    div()
                        .flex_shrink_0()
                        .p_2()
                        .text_size(ui_text_size(11.))
                        .child(conduit::i18n::text_static(
                            "git_log.tree.showing_the_first_1_000_tags_only",
                        )),
                );
            }
        }
        let integration = self
            .app
            .upgrade()
            .and_then(|app| app.read(cx).git_integration_banner(app.clone()));
        sidebar::navigation_pane()
            .min_h_0()
            .id("git-branch-navigation")
            .debug_selector(|| "git-branch-navigation".into())
            .child(
                sidebar::navigation_header()
                    .debug_selector(|| "git-branch-header".into())
                    .px_2()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(palette().border))
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .font_semibold()
                            .child(conduit::i18n::text_static("git_log.tree.branches")),
                    )
                    .child(div().flex_1())
                    .children(picker),
            )
            .child(
                div()
                    .p_2()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(rgb(palette().border))
                    .debug_selector(|| "git-branch-search".into())
                    .child(
                        Input::new(&self.branch_search)
                            .h(px(30.))
                            .focus_bordered(false),
                    ),
            )
            .children(integration)
            .child(list)
            .into_any_element()
    }
}
