//! One logical focus for the virtual tree; rows do not become thousands of Tab stops.
use super::*;
use gpui_kit::component::menu::PopupMenu;

impl ConduitApp {
    pub(super) fn sidebar_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sidebar.menu.is_some() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        self.refresh_sidebar();
        let rows: Vec<_> = self
            .sidebar
            .rows
            .iter()
            .filter(|row| {
                row.is_remote()
                    || matches!(
                        row,
                        cache::Row::Project { .. }
                            | cache::Row::Workspace { .. }
                            | cache::Row::Session { .. }
                            | cache::Row::More { .. }
                    )
            })
            .cloned()
            .collect();
        if rows.is_empty() {
            return;
        }
        let current = self
            .sidebar
            .keyboard_row
            .as_ref()
            .and_then(|row| {
                rows.iter()
                    .position(|candidate| candidate.same_identity(row))
            })
            .or_else(|| {
                rows.iter().position(|row| match row {
                    cache::Row::Session { id, .. } => {
                        self.active_remote.is_none() && Some(*id) == self.selected_session
                    }
                    #[cfg(feature = "remote")]
                    cache::Row::RemoteSession { host, session, .. } => {
                        self.remote_session_shown(host, session)
                    }
                    _ => false,
                })
            })
            .unwrap_or(0);
        let next = match key {
            "up" => current.saturating_sub(1),
            "down" => (current + 1).min(rows.len() - 1),
            "home" => 0,
            "end" => rows.len() - 1,
            "enter" | "left" | "right" | "f10" | "menu" => current,
            _ => return,
        };
        if key == "f10" && !modifiers.shift {
            return;
        }
        cx.stop_propagation();
        let row = rows[next].clone();
        self.sidebar.keyboard_row = Some(row.clone());
        if matches!(key, "menu" | "f10") {
            self.open_sidebar_keyboard_menu(&row, window, cx);
        }
        match &row {
            #[cfg(feature = "remote")]
            cache::Row::RemoteHost { .. } if key == "enter" => {
                self.remote_desktop_dialog(window, cx)
            }
            #[cfg(feature = "remote")]
            cache::Row::RemoteWorkspace { path, .. } => {
                let collapsed = self
                    .sidebar
                    .remote_entry(path)
                    .is_some_and(|entry| entry.collapsed);
                if key == "enter" || (key == "left" && !collapsed) || (key == "right" && collapsed)
                {
                    self.toggle_remote_workspace(path, cx);
                } else if key == "right"
                    && let Some(child) = rows
                        .get(current + 1)
                        .filter(|child| child.path() == Some(path))
                {
                    self.sidebar.keyboard_row = Some(child.clone());
                }
            }
            #[cfg(feature = "remote")]
            cache::Row::RemoteSession { path, .. } | cache::Row::RemoteMore { path, .. }
                if key == "left" =>
            {
                self.sidebar.keyboard_row = rows
                    .iter()
                    .find(|row| matches!(row,cache::Row::RemoteWorkspace{path:p,..} if p==path))
                    .cloned();
            }
            #[cfg(feature = "remote")]
            cache::Row::RemoteSession { host, session, .. } if key == "enter" => {
                self.open_remote_session_row(host, session, window, cx)
            }
            #[cfg(feature = "remote")]
            cache::Row::RemoteMore { path, .. } if matches!(key, "enter" | "right") => {
                self.toggle_remote_sessions(path, cx)
            }
            cache::Row::Project { key: path, .. } => {
                let expanded = self.sidebar.expanded_projects.contains(path);
                if key == "enter" || (key == "left" && expanded) || (key == "right" && !expanded) {
                    self.set_sidebar_project_expanded(path, !expanded, window, cx);
                } else if key == "right" && expanded {
                    self.sidebar.keyboard_row = rows
                        .get(current + 1)
                        .filter(|row| {
                            matches!(row, cache::Row::Workspace { path: child, .. }
                            if self.sidebar.projects.parent(child) == Some(path))
                        })
                        .cloned();
                }
            }
            cache::Row::Session { id, path } => {
                if key == "enter" {
                    self.switch_sidebar_session(*id, window, cx);
                }
                if key == "left" {
                    self.sidebar.keyboard_row = self
                        .sidebar
                        .rows
                        .iter()
                        .find(
                            |row| matches!(row, cache::Row::Workspace { path: p, .. } if p == path),
                        )
                        .cloned();
                }
            }
            cache::Row::Workspace { path, last, .. } => {
                if key == "left" {
                    if self.workspace_collapsed(path) {
                        if let Some(parent) = self.sidebar.projects.parent(path) {
                            self.sidebar.keyboard_row = self.sidebar.rows.iter().find(|row| {
                                matches!(row, cache::Row::Project { key, .. } if key == parent)
                            }).cloned();
                        }
                    } else {
                        self.set_workspace_collapsed(path, true);
                    }
                }
                if key == "right" {
                    self.set_workspace_collapsed(path, false);
                }
                if key == "enter"
                    && let Some(index) = self.sidebar.workspace_index(path)
                {
                    self.activate_sidebar_workspace(index, *last, window, cx);
                }
            }
            cache::Row::More { path, expanded, .. } if key == "enter" || key == "right" => {
                self.set_sidebar_sessions_expanded(path, !expanded, window, cx);
            }
            _ => {}
        }
        if self.sidebar.menu.is_none() {
            if let Some(focus) = &self.sidebar.focus {
                focus.focus(window, cx);
            }
            self.refresh_sidebar();
            if let Some(index) = self.sidebar.keyboard_row.as_ref().and_then(|row| {
                self.sidebar
                    .rows
                    .iter()
                    .position(|candidate| candidate.same_identity(row))
            }) {
                self.sidebar.reveal_keyboard_row(index);
            }
        }
        self.sidebar_view.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn open_sidebar_keyboard_menu(
        &mut self,
        row: &cache::Row,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focus) = self.sidebar.focus.clone() else {
            return;
        };
        let app = cx.entity();
        let menu = match row {
            cache::Row::Session { id, .. } => PopupMenu::build(window, cx, |menu, _, _| {
                session_menu(menu, app, *id, self).action_context(focus)
            }),
            #[cfg(feature = "remote")]
            cache::Row::RemoteWorkspace {
                host, workspace, ..
            } => PopupMenu::build(window, cx, |menu, _, cx| {
                self.remote_workspace_menu(menu, app, host, workspace, cx)
                    .action_context(focus)
            }),
            #[cfg(feature = "remote")]
            cache::Row::RemoteSession { host, session, .. } => {
                PopupMenu::build(window, cx, |menu, _, cx| {
                    self.remote_session_menu(menu, app, host, session, cx)
                        .action_context(focus)
                })
            }
            _ => return,
        };
        self.sidebar.menu_subscription = Some(cx.subscribe_in(
            &menu,
            window,
            |this, _, _: &gpui_kit::DismissEvent, window, cx| {
                this.sidebar.menu = None;
                if let Some(focus) = &this.sidebar.focus {
                    focus.focus(window, cx);
                }
                this.sidebar_view.update(cx, |_, cx| cx.notify());
                cx.notify();
            },
        ));
        menu.focus_handle(cx).focus(window, cx);
        self.sidebar.menu = Some(menu);
    }
}
