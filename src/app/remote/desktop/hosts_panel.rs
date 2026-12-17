//! Controller side of the remote connections dialog.
use super::super::connections::ConnectionDialog;
use super::*;

pub(in crate::app::remote) struct HostForm {
    name: Entity<InputState>,
    link: Entity<InputState>,
    origin: Option<String>,
}

fn muted(value: String) -> Div {
    div()
        .text_xs()
        .text_color(rgb(palette().muted))
        .child(value)
}

impl ConduitApp {
    fn edit_host_pairing(
        &mut self,
        dialog: &Entity<ConnectionDialog>,
        name: String,
        origin: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote.desktop.job.is_some()
            || self.remote.desktop.load_failed
            || !self.remote_writable()
        {
            return;
        }
        self.remote.desktop.error = None;
        dialog.update(cx, |dialog, cx| {
            dialog.form = Some(HostForm {
                name: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(text("name"))
                        .default_value(name)
                }),
                link: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(text("pair_link"))
                        .masked(true)
                }),
                origin,
            });
        });
        cx.notify();
    }

    fn host_pair_form(
        &self,
        view: Entity<Self>,
        dialog: Entity<ConnectionDialog>,
        form: &HostForm,
        disabled: bool,
    ) -> Div {
        let cancel = view.clone();
        let cancel_dialog = dialog.clone();
        let name = form.name.clone();
        let link = form.link.clone();
        let origin = form.origin.clone();
        v_flex()
            .gap_2()
            .when_some(origin.clone(), |body, address| {
                body.child(div().font_semibold().child(address))
            })
            .child(text("pair_help"))
            .child(
                div()
                    .id("remote-host-name")
                    .debug_selector(|| "remote-host-name".into())
                    .child(Input::new(&name)),
            )
            .child(
                div()
                    .id("remote-host-link")
                    .debug_selector(|| "remote-host-link".into())
                    .child(Input::new(&link)),
            )
            .child(muted(text("transport_help")))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("remote-host-cancel")
                            .ghost()
                            .label(text("cancel_pair"))
                            .debug_selector(|| "remote-host-cancel".into())
                            .on_click(move |_, window, cx| {
                                cancel_dialog
                                    .update(cx, |dialog, cx| dialog.close_form(window, cx));
                                cancel.update(cx, |app, cx| {
                                    app.remote.desktop.error = None;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("remote-desktop-pair")
                            .primary()
                            .disabled(disabled)
                            .debug_selector(|| "remote-desktop-pair".into())
                            .label(text("pair"))
                            .on_click(move |_, window, cx| {
                                let name = name.read(cx).value().to_string();
                                let value = link.read(cx).value().to_string();
                                let started = view.update(cx, |app, cx| {
                                    app.pair_remote_desktop(name, value, origin.as_deref(), cx)
                                });
                                link.update(cx, |input, cx| input.set_value("", window, cx));
                                if started {
                                    dialog.update(cx, |dialog, cx| dialog.close_form(window, cx));
                                }
                            }),
                    ),
            )
    }

    fn saved_host_row(
        &self,
        saved: &SavedHost,
        view: Entity<Self>,
        dialog: Entity<ConnectionDialog>,
        disabled: bool,
    ) -> Div {
        let profile = saved.profile.clone();
        let host = self.remote.hosts.hosts.get(&profile.id);
        let status = host.map(|h| &h.status).unwrap_or(&HostStatus::Disconnected);
        let detail = match host {
            Some(host) if host.status == HostStatus::Ready => conduit::i18n::format(
                "remote_desktop.workspace_count",
                &[("count", host.snapshot.workspaces.len().to_string())],
            ),
            _ => host.and_then(|h| h.error.clone()).unwrap_or_default(),
        };
        let selector = format!("remote-host-actions-{}", profile.id.0);
        h_flex()
            .w_full()
            .gap_2()
            .py_1()
            .child(
                div()
                    .size(px(7.))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(rgb(match status {
                        HostStatus::Ready => palette().activity_running,
                        HostStatus::Failed(_) | HostStatus::Stale => palette().danger_text,
                        _ => palette().muted,
                    })),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_semibold()
                                    .child(profile.name.clone()),
                            )
                            .child(muted(status_text(status)).flex_shrink_0()),
                    )
                    .child(muted(profile.origin.clone()).truncate())
                    .when(!detail.is_empty(), |row| {
                        row.child(muted(detail).whitespace_normal())
                    }),
            )
            .child(
                Button::new(SharedString::from(selector.clone()))
                    .small()
                    .ghost()
                    .debug_selector(move || selector.clone())
                    .icon(FullIconName::Ellipsis)
                    .accessibility_label(text("actions"))
                    .tooltip(text("actions"))
                    .dropdown_menu(move |menu, _, _| {
                        let refresh = view.clone();
                        let pair = view.clone();
                        let remove = view.clone();
                        let id = profile.id.clone();
                        let remove_id = id.clone();
                        let name = profile.name.clone();
                        let origin = profile.origin.clone();
                        let dialog = dialog.clone();
                        menu.item(
                            PopupMenuItem::new(text("refresh"))
                                .icon(FullIconName::RefreshCw)
                                .on_click(move |_, _, cx| {
                                    refresh.update(cx, |app, cx| app.refresh_remote_host(&id.0, cx))
                                }),
                        )
                        .item(
                            PopupMenuItem::new(text("pair_again"))
                                .icon(FullIconName::Link)
                                .disabled(disabled)
                                .on_click(move |_, window, cx| {
                                    pair.update(cx, |app, cx| {
                                        app.edit_host_pairing(
                                            &dialog,
                                            name.clone(),
                                            Some(origin.clone()),
                                            window,
                                            cx,
                                        )
                                    })
                                }),
                        )
                        .separator()
                        .item(
                            PopupMenuItem::new(text("forget"))
                                .disabled(disabled)
                                .on_click(move |_, _, cx| {
                                    remove.update(cx, |app, cx| {
                                        app.forget_remote_desktop(&remove_id, cx)
                                    })
                                }),
                        )
                    }),
            )
    }

    pub(in crate::app::remote) fn remote_hosts_panel(
        &self,
        view: Entity<Self>,
        dialog: Entity<ConnectionDialog>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let desktop = &self.remote.desktop;
        let busy = desktop.job.is_some();
        let disabled = busy || desktop.load_failed || !self.remote_writable();
        let form = dialog.read(cx).form.as_ref();
        let mut body = v_flex()
            .id(if form.is_some() {
                "remote-desktop-pair-form"
            } else {
                "remote-host-list"
            })
            .debug_selector(|| "remote-hosts-body".into())
            .max_h((window.viewport_size().height - px(194.)).max(px(120.)))
            .overflow_y_scroll()
            .gap_3()
            .text_sm()
            .when_some(desktop.error.clone(), |body, error| {
                body.child(
                    div()
                        .id("remote-host-error")
                        .debug_selector(|| "remote-host-error".into())
                        .text_color(rgb(palette().danger_text))
                        .whitespace_normal()
                        .child(error),
                )
            });
        if let Some(form) = form {
            return body
                .child(self.host_pair_form(view, dialog, form, disabled))
                .into_any_element();
        }
        if desktop.load_failed {
            return body
                .child(
                    Button::new("remote-hosts-reload")
                        .label(text("retry_store"))
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            view.update(cx, |app, cx| {
                                app.remote.desktop.loaded = false;
                                app.poll_remote_desktop(cx);
                            })
                        }),
                )
                .into_any_element();
        }
        let add = view.clone();
        let add_dialog = dialog.clone();
        let refresh = view.clone();
        let scanning = desktop.discovery_job.is_some();
        body = body
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .child(div().font_semibold().child(conduit::i18n::format(
                        "remote_desktop.saved_hosts",
                        &[("count", desktop.store.hosts.len().to_string())],
                    )))
                    .child(
                        Button::new("remote-host-add")
                            .debug_selector(|| "remote-host-add".into())
                            .primary()
                            .small()
                            .icon(IconName::Plus)
                            .label(text("add_host"))
                            .disabled(disabled)
                            .on_click(move |_, window, cx| {
                                add.update(cx, |app, cx| {
                                    app.edit_host_pairing(
                                        &add_dialog,
                                        String::new(),
                                        None,
                                        window,
                                        cx,
                                    )
                                })
                            }),
                    ),
            )
            .when(busy, |body| body.child(muted(text("syncing"))))
            .children(
                desktop
                    .store
                    .hosts
                    .iter()
                    .map(|host| self.saved_host_row(host, view.clone(), dialog.clone(), disabled)),
            )
            .when(!desktop.store.hosts.is_empty(), |body| {
                body.child(muted(text("forget_help")))
            })
            .child(
                h_flex()
                    .justify_between()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(palette().border))
                    .child(div().font_semibold().child(text(if scanning {
                        "discovery_searching"
                    } else {
                        "discovery_title"
                    })))
                    .child(
                        Button::new("remote-hosts-discover-refresh")
                            .small()
                            .ghost()
                            .icon(FullIconName::RefreshCw)
                            .tooltip(text("discovery_refresh"))
                            .accessibility_label(text("discovery_refresh"))
                            .disabled(scanning)
                            .on_click(move |_, _, cx| {
                                refresh.update(cx, |app, cx| app.scan_remote_lan(cx))
                            }),
                    ),
            )
            .when_some(desktop.discovery_error.clone(), |body, error| {
                body.child(
                    div()
                        .text_color(rgb(palette().danger_text))
                        .child(format!("{}: {error}", text("discovery_failed"))),
                )
            })
            .when(
                desktop.discovered.is_empty() && !scanning && desktop.discovery_error.is_none(),
                |body| body.child(muted(text("discovery_empty"))),
            )
            .when(!desktop.discovered.is_empty(), |body| {
                body.child(muted(text("discovery_pairing_note")))
            });
        for (index, host) in desktop.discovered.iter().enumerate() {
            let view = view.clone();
            let dialog = dialog.clone();
            let name = host.name.clone();
            let origin = host.origin.clone();
            let selector = format!("remote-discovered-host-{origin}");
            body = body.child(
                h_flex()
                    .gap_2()
                    .child(
                        v_flex()
                            .min_w_0()
                            .flex_1()
                            .child(div().truncate().child(name.clone()))
                            .child(muted(origin.clone()).truncate()),
                    )
                    .child(
                        Button::new(("remote-discovered-host", index))
                            .small()
                            .disabled(disabled)
                            .debug_selector(move || selector.clone())
                            .label(text("pair_host"))
                            .on_click(move |_, window, cx| {
                                view.update(cx, |app, cx| {
                                    app.edit_host_pairing(
                                        &dialog,
                                        name.clone(),
                                        Some(origin.clone()),
                                        window,
                                        cx,
                                    )
                                })
                            }),
                    ),
            );
        }
        body.into_any_element()
    }
}
