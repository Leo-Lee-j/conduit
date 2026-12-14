//! Remote workspaces and sessions drawn with the local sidebar row styles.
//! Host badges distinguish remote workspaces. Session actions stay host-scoped.
use super::*;
use gpui_kit::component::menu::PopupMenuItem;

/// Element IDs need numbers; a stable hash keeps remote rows distinct.
fn remote_element_id(host: &str, item: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    (host, item).hash(&mut hash);
    hash.finish()
}

fn host_badge(name: String, online: bool, detail: String, selector: String) -> AnyElement {
    h_flex()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex_shrink_0()
        .max_w(px(112.))
        .h(px(18.))
        .px(px(6.))
        .gap_1()
        .items_center()
        .rounded(px(5.))
        .bg(rgb(palette().surface_strong))
        .text_size(ui_text_size(11.))
        .text_color(rgb(palette().muted))
        .child(
            Icon::new(FullIconName::Network)
                .size(px(11.))
                .flex_shrink_0(),
        )
        .child(div().min_w_0().truncate().child(name))
        .when(!online, |badge| {
            badge.child(
                div()
                    .size(px(6.))
                    .flex_shrink_0()
                    .rounded_full()
                    .bg(rgb(palette().danger_text)),
            )
        })
        .tooltip(move |window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
        })
        .into_any_element()
}

impl ConduitApp {
    pub(super) fn render_remote_sidebar_row(
        &self,
        row: &cache::Row,
        last_child: bool,
        list_height: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let app_entity = cx.entity();
        let expanded_header = matches!(row, cache::Row::RemoteWorkspace { .. }) && !last_child;
        let element = match row {
            cache::Row::RemoteWorkspace {
                path,
                host,
                workspace,
                count,
            } => {
                let summary = self.remote_host_summary(host);
                let name = self.remote_workspace_name(host, workspace);
                let entry = self.sidebar.remote_entry(path);
                let collapsed = entry.is_some_and(|entry| entry.collapsed);
                let running = entry.is_some_and(|entry| entry.running);
                let id = remote_element_id(host, workspace);
                let toggle_path = path.clone();
                let (manage_host, manage_workspace) = (host.clone(), workspace.clone());
                let refresh_host = host.clone();
                let (menu_manage, menu_refresh) = (app_entity.clone(), app_entity.clone());
                let row_background = rgb(palette().sidebar_bg);
                let host_name = summary
                    .as_ref()
                    .map_or_else(|| host.clone(), |summary| summary.name.clone());
                h_flex()
                    .id(("remote-workspace", id))
                    .debug_selector({
                        let selector = format!("remote-workspace-row-{host}-{workspace}");
                        move || selector.clone()
                    })
                    .role(Role::TreeItem)
                    .aria_label(format!("{name} · {host_name}"))
                    .aria_expanded(!collapsed)
                    .group("workspace-row")
                    .relative()
                    .h(px(ROW_HEIGHT))
                    .flex_shrink_0()
                    .pl(px(TREE_AXIS - TREE_TOGGLE_SIZE / 2.))
                    .pr_2()
                    .gap(px(4.))
                    .items_center()
                    .rounded(px(8.))
                    .text_size(ui_text_size(13.))
                    .text_color(rgb(palette().text))
                    .cursor_pointer()
                    .hover(move |style| {
                        style.bg(opaque_fading_background(
                            rgb(palette().surface_hover),
                            row_background,
                        ))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_remote_workspace(&toggle_path, cx);
                    }))
                    .context_menu(move |menu, _, _| {
                        let (manage_host, manage_workspace) =
                            (manage_host.clone(), manage_workspace.clone());
                        let refresh_host = refresh_host.clone();
                        let (menu_manage, menu_refresh) =
                            (menu_manage.clone(), menu_refresh.clone());
                        menu.min_w(px(150.))
                            .item(
                                PopupMenuItem::new(conduit::i18n::text(
                                    "remote_desktop.manage_sessions",
                                ))
                                .icon(FullIconName::MessageSquare)
                                .on_click(move |_, window, cx| {
                                    menu_manage.update(cx, |this, cx| {
                                        this.open_remote_workspace_manager(
                                            &manage_host,
                                            &manage_workspace,
                                            window,
                                            cx,
                                        )
                                    });
                                }),
                            )
                            .item(
                                PopupMenuItem::new(conduit::i18n::text("remote_desktop.refresh"))
                                    .icon(FullIconName::RefreshCw)
                                    .on_click(move |_, _, cx| {
                                        menu_refresh.update(cx, |this, cx| {
                                            this.refresh_remote_host(&refresh_host, cx)
                                        });
                                    }),
                            )
                    })
                    .child(
                        h_flex()
                            .size(px(TREE_TOGGLE_SIZE))
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(if collapsed {
                                    IconName::Folder
                                } else {
                                    IconName::FolderOpen
                                })
                                .size(px(TREE_MARK_SIZE))
                                .text_color(rgb(palette().muted)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_semibold()
                            .truncate()
                            .child(name),
                    )
                    .when_some(summary, |row, summary| {
                        row.child(host_badge(
                            summary.name,
                            summary.online,
                            summary.detail,
                            format!("remote-host-badge-{host}-{workspace}"),
                        ))
                    })
                    .child(
                        h_flex()
                            .min_w(px(22.))
                            .h(px(18.))
                            .flex_shrink_0()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .when(running, |row| {
                                row.child(session_activity_dot(
                                    "remote-workspace-activity",
                                    id,
                                    true,
                                ))
                            })
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().faint))
                            .child(count.to_string()),
                    )
                    .into_any_element()
            }
            cache::Row::RemoteSession { host, session, .. } => {
                let Some(summary) = self.remote_session_summary(host, session) else {
                    return div().h(px(row.height())).into_any_element();
                };
                let id = remote_element_id(host, session);
                let active = self.remote_session_shown(host, session);
                let row_palette = if active {
                    theme::sidebar_session_selected_palette(None)
                } else {
                    palette()
                };
                let (open_host, open_session) = (host.clone(), session.clone());
                let (menu_host, menu_session) = (host.clone(), session.clone());
                let title = if summary.title.trim().is_empty() {
                    conduit::i18n::text_static("files.new_session").to_string()
                } else {
                    single_line_title(&summary.title)
                };
                h_flex()
                    .id(("remote-session", id))
                    .debug_selector({
                        let selector = format!("remote-session-row-{host}-{session}");
                        move || selector.clone()
                    })
                    .role(Role::TreeItem)
                    .aria_selected(active)
                    .aria_label(title.clone())
                    .group("session-row")
                    .relative()
                    .h(px(row.height()))
                    .flex_shrink_0()
                    .pl(px(TREE_AXIS - TREE_MARK_SIZE / 2.))
                    .pr(px(8.))
                    .gap_2()
                    .items_center()
                    .rounded(px(8.))
                    .text_size(ui_text_size(13.))
                    .text_color(rgb(if active {
                        row_palette.text
                    } else {
                        theme::sidebar_session_text_color()
                    }))
                    .when(active, |row| row.bg(rgb(row_palette.highlight_bg)))
                    .cursor_pointer()
                    .hover(move |style| {
                        if active {
                            style.bg(rgb(row_palette.highlight_bg))
                        } else {
                            style
                                .bg(fading_background(rgb(row_palette.surface_hover)))
                                .text_color(rgb(row_palette.text))
                        }
                    })
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_remote_session_row(&open_host, &open_session, window, cx);
                    }))
                    .context_menu(move |menu, _, cx| {
                        app_entity.read(cx).remote_session_menu(
                            menu,
                            app_entity.clone(),
                            &menu_host,
                            &menu_session,
                            cx,
                        )
                    })
                    .child(session_tree_guide(
                        format!("remote-session-guide-{id}"),
                        TREE_AXIS,
                        if last_child {
                            row.height() / 2.
                        } else {
                            list_height
                        },
                    ))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .size(px(TREE_MARK_SIZE))
                                    .flex_shrink_0()
                                    .rounded_full()
                                    .when_some(summary.provider, |mark, provider| {
                                        mark.child(provider_icon(provider).size_full())
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .line_height(px(16.))
                                    .when(active, |title| title.font_weight(FontWeight::SEMIBOLD))
                                    .child(title),
                            )
                            .when(summary.pinned, |row| {
                                row.child(
                                    Icon::new(FullIconName::Pin)
                                        .size(px(12.))
                                        .text_color(rgb(row_palette.faint)),
                                )
                            })
                            .when(summary.running, |row| {
                                row.child(session_activity_dot(
                                    "remote-session-activity",
                                    id,
                                    !summary.waiting,
                                ))
                            })
                            .when_some(session_age_label(summary.activity), |row, age| {
                                row.child(
                                    div()
                                        .flex_shrink_0()
                                        .whitespace_nowrap()
                                        .line_height(px(16.))
                                        .text_size(ui_text_size(12.))
                                        .text_color(rgb(row_palette.faint))
                                        .child(age),
                                )
                            }),
                    )
                    .into_any_element()
            }
            cache::Row::RemoteMore {
                host,
                workspace,
                total,
                ..
            } => {
                let limit = self.store.ui.sessions_per_workspace.clamp(1, 30);
                let label = conduit::i18n::format(
                    "sidebar.show_more_remaining",
                    &[("arg0", total.saturating_sub(limit).to_string())],
                );
                let (open_host, open_workspace) = (host.clone(), workspace.clone());
                let id = remote_element_id(host, workspace);
                Button::new(("remote-workspace-more", id))
                    .debug_selector({
                        let selector = format!("remote-workspace-more-{host}-{workspace}");
                        move || selector.clone()
                    })
                    .tooltip(label.clone())
                    .accessibility_label(label.clone())
                    .small()
                    .compact()
                    .ghost()
                    .h(px(row.height()))
                    .w_full()
                    .pl(px(TREE_AXIS - TREE_MARK_SIZE / 2.))
                    .pr_2()
                    .text_color(rgb(palette().muted))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_2()
                            .child(
                                h_flex()
                                    .size(px(TREE_MARK_SIZE))
                                    .flex_shrink_0()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .border_1()
                                    .border_color(rgb(palette().faint))
                                    .child(Icon::new(FullIconName::ChevronDown).size(px(12.))),
                            )
                            .child(div().min_w_0().truncate().child(label)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_remote_workspace_manager(&open_host, &open_workspace, window, cx);
                    }))
                    .into_any_element()
            }
            cache::Row::RemoteHost { host, .. } => {
                let summary = self.remote_host_summary(host);
                let (name, status, detail) = summary.map_or_else(
                    || (host.clone(), String::new(), String::new()),
                    |summary| (summary.name, summary.status, summary.detail),
                );
                let id = remote_element_id(host, "");
                h_flex()
                    .id(("remote-host", id))
                    .debug_selector({
                        let selector = format!("remote-host-row-{host}");
                        move || selector.clone()
                    })
                    .role(Role::TreeItem)
                    .aria_label(format!("{name} · {status}"))
                    .h(px(ROW_HEIGHT))
                    .flex_shrink_0()
                    .pl(px(TREE_AXIS - TREE_TOGGLE_SIZE / 2.))
                    .pr_2()
                    .gap(px(4.))
                    .items_center()
                    .rounded(px(8.))
                    .text_size(ui_text_size(13.))
                    .text_color(rgb(palette().muted))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(palette().surface_hover)))
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.remote_desktop_dialog(window, cx);
                    }))
                    .child(
                        h_flex()
                            .size(px(TREE_TOGGLE_SIZE))
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .child(Icon::new(FullIconName::Network).size(px(TREE_MARK_SIZE))),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().faint))
                            .child(status),
                    )
                    .into_any_element()
            }
            _ => unreachable!("only remote rows are routed here"),
        };
        div()
            .relative()
            .w_full()
            .h(px(list_height))
            .when(expanded_header, |wrapper| {
                wrapper.child(
                    tree_guide(
                        format!("remote-workspace-guide-{}", row.path().unwrap().display()),
                        TREE_AXIS,
                        list_height - (ROW_HEIGHT + TREE_MARK_SIZE) / 2.,
                    )
                    .top(px((ROW_HEIGHT + TREE_MARK_SIZE) / 2.)),
                )
            })
            .when(matches!(row, cache::Row::RemoteMore { .. }), |wrapper| {
                wrapper.child(tree_guide(
                    format!("remote-more-guide-{}", row.path().unwrap().display()),
                    TREE_AXIS,
                    (row.height() - TREE_MARK_SIZE) / 2.,
                ))
            })
            .child(element)
            .into_any_element()
    }
}
