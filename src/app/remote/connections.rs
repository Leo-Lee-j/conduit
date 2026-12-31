//! One dialog for both directions. Inputs belong to the dialog, not the service.
use super::*;
use crate::remote::hosts::HostStatus;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectionTab {
    Hosts,
    LocalAccess,
}

pub(super) struct ConnectionDialog {
    tab: ConnectionTab,
    focus: FocusHandle,
    visited_both: bool,
    manual_address: Entity<InputState>,
    pub(super) form: Option<desktop::HostForm>,
}

impl ConnectionDialog {
    pub(super) fn close_form(&mut self, window: &mut Window, cx: &mut App) {
        self.focus.focus(window, cx);
        self.form = None;
    }
}

impl ConduitApp {
    fn active_remote_server(&self) -> Option<&Serving> {
        self.remote
            .server
            .as_ref()
            .filter(|server| server.host.active())
    }

    pub(in crate::app) fn remote_navigation_button(&self, cx: &mut Context<Self>) -> Button {
        let active = self.active_remote_server().is_some();
        let title = self.remote_settings_text(if active { "active_title" } else { "title" });
        Button::new("navigation-remote")
            .debug_selector(|| "navigation-remote".into())
            .ghost()
            .small()
            .compact()
            .focus_ring(true)
            .w(px(32.))
            .h(px(32.))
            .flex_shrink_0()
            .icon(FullIconName::Network)
            .selected(active)
            .tooltip(title.clone())
            .accessibility_label(title)
            .disabled(!active && !self.remote_writable())
            .cursor_pointer()
            .on_click(cx.listener(|app, _, window, cx| app.open_remote_connections(window, cx)))
    }

    fn open_remote_connections(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.active_remote_server().is_some() || self.remote.tailscale_task.is_some() {
            self.remote_setup_dialog(window, cx);
        } else {
            self.open_remote_hosts(window, cx);
        }
    }

    pub(in crate::app) fn open_remote_hosts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remote_connections_dialog(ConnectionTab::Hosts, window, cx);
    }

    pub(super) fn remote_setup_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remote_connections_dialog(ConnectionTab::LocalAccess, window, cx);
    }

    fn prepare_connection_tab(&mut self, tab: ConnectionTab, cx: &mut Context<Self>) {
        match tab {
            ConnectionTab::Hosts => {
                self.poll_remote_desktop(cx);
                self.scan_remote_lan(cx);
            }
            ConnectionTab::LocalAccess if self.active_remote_server().is_none() => {
                self.start_remote_tailscale(false, cx);
            }
            ConnectionTab::LocalAccess => {}
        }
    }

    fn remote_connections_dialog(
        &mut self,
        tab: ConnectionTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remote.pairing_qr = None;
        self.prepare_connection_tab(tab, cx);
        let state = cx.new(|cx| ConnectionDialog {
            tab,
            focus: cx.focus_handle(),
            visited_both: false,
            manual_address: cx.new(|cx| {
                InputState::new(window, cx).placeholder("https://desktop.example.ts.net")
            }),
            form: None,
        });
        let view = cx.entity();
        window.open_dialog(cx, move |dialog, window, _| {
            let closing = view.clone();
            let view = view.clone();
            let state = state.clone();
            dialog
                .w(px(
                    (f32::from(window.viewport_size().width) - 48.).clamp(0., 580.)
                ))
                .title(remote_dialog_title())
                .on_close(move |_, _, cx| {
                    closing.update(cx, |app, cx| {
                        app.remote.pairing_qr = None;
                        cx.notify();
                    })
                })
                .content(move |content, window, cx| {
                    let app = view.read(cx);
                    let current = state.read(cx);
                    let mut tabs = TabBar::new("remote-connection-tabs")
                        .segmented()
                        .flex_shrink_0()
                        .selected_index(usize::from(current.tab == ConnectionTab::LocalAccess));
                    for (target, key, selector) in [
                        (ConnectionTab::Hosts, "connect_hosts", "remote-tab-hosts"),
                        (
                            ConnectionTab::LocalAccess,
                            "allow_access",
                            "remote-tab-access",
                        ),
                    ] {
                        let view = view.clone();
                        let state = state.clone();
                        tabs = tabs.child(
                            Tab::new()
                                .debug_selector(move || selector.into())
                                .label(app.remote_settings_text(key))
                                .on_click(move |_, window, cx| {
                                    state.update(cx, |state, cx| {
                                        if state.tab == target {
                                            return;
                                        }
                                        // Keep Escape routed to the dialog when a focused input disappears.
                                        state.focus.focus(window, cx);
                                        state.tab = target;
                                        view.update(cx, |app, cx| {
                                            // Returning to a tab must not restart a probe or clear its feedback.
                                            if !state.visited_both {
                                                state.visited_both = true;
                                                app.prepare_connection_tab(target, cx);
                                            }
                                            cx.notify();
                                        });
                                    });
                                }),
                        );
                    }
                    let body = match current.tab {
                        ConnectionTab::Hosts => {
                            app.remote_hosts_panel(view.clone(), state.clone(), window, cx)
                        }
                        ConnectionTab::LocalAccess => app.remote_access_panel(
                            view.clone(),
                            current.manual_address.clone(),
                            window,
                        ),
                    };
                    content.child(
                        v_flex()
                            .track_focus(&current.focus)
                            .gap_3()
                            .child(tabs)
                            .child(body),
                    )
                })
        });
    }

    pub(in crate::app) fn remote_settings_section(
        &self,
        view: Entity<Self>,
        disabled: bool,
    ) -> SettingGroup {
        let server = self.active_remote_server();
        let status = server
            .map(|s| s.host.origin().to_owned())
            .unwrap_or_else(|| self.remote_settings_text("off"));
        let online = self
            .remote
            .hosts
            .hosts
            .values()
            .filter(|host| host.status == HostStatus::Ready)
            .count();
        let devices = server.map_or(0, |s| s.host.paired_devices().len());
        let manage = self.remote_settings_text("manage");
        let disabled = server.is_none() && (disabled || !self.remote_writable());
        settings::settings_section(self.remote_settings_text("title")).items(vec![
            SettingItem::new(
                self.remote_settings_text("status"),
                settings::value_field(status),
            ),
            SettingItem::new(
                self.remote_settings_text("connected_hosts"),
                settings::value_field(online.to_string()),
            ),
            SettingItem::new(
                self.remote_settings_text("device_count"),
                settings::value_field(devices.to_string()),
            ),
            SettingItem::new(
                self.remote_settings_text("access"),
                SettingField::render(move |_, _, _| {
                    let view = view.clone();
                    Button::new("remote-manage-connections")
                        .debug_selector(|| "remote-manage-connections".into())
                        .small()
                        .label(manage.clone())
                        .disabled(disabled)
                        .on_click(move |_, window, cx| {
                            view.update(cx, |app, cx| app.open_remote_connections(window, cx));
                        })
                }),
            ),
        ])
    }
}
