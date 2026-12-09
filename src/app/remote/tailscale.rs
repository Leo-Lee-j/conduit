use super::*;

impl ConduitApp {
    fn start_remote_tailscale(&mut self, enable: bool, cx: &mut Context<Self>) {
        if self.remote.tailscale_task.is_some() || !self.remote_writable() {
            return;
        }
        self.remote.tailscale_authorization = None;
        self.remote.error = None;
        self.remote.tailscale_status = Some(self.remote_settings_text(if enable {
            "tailscale_starting"
        } else {
            "tailscale_checking"
        }));
        match remote::tailscale::Task::start(enable) {
            Ok(task) => self.remote.tailscale_task = Some(task),
            Err(error) => self.remote.error = Some(error.to_string()),
        }
        cx.notify();
    }

    pub(super) fn poll_remote_tailscale(&mut self, cx: &mut Context<Self>) {
        let Some(task) = &self.remote.tailscale_task else {
            return;
        };
        let enable = task.enabling;
        let cancelled = task.is_cancelled();
        let events: Vec<_> = task.events.try_iter().collect();
        for event in events {
            match event {
                remote::tailscale::Event::Authorization(url) => {
                    if cancelled {
                        continue;
                    }
                    self.remote.tailscale_status =
                        Some(self.remote_settings_text("tailscale_authorizing"));
                    if self.remote.tailscale_authorization.as_ref() != Some(&url) {
                        self.remote.tailscale_authorization = Some(url.clone());
                        if enable {
                            cx.open_url(&url);
                        }
                    }
                }
                remote::tailscale::Event::Finished(result) => {
                    self.remote.tailscale_task = None;
                    self.remote.tailscale_authorization = None;
                    let result = if cancelled {
                        Err(remote::tailscale::Failure {
                            key: "tailscale_cancelled",
                            detail: String::new(),
                        })
                    } else {
                        result
                    };
                    match result {
                        Ok(probe) => {
                            self.remote.tailscale_status = Some(format!(
                                "{} · {}",
                                self.remote_settings_text(if probe.serving {
                                    "tailscale_ready"
                                } else {
                                    "tailscale_detected"
                                }),
                                probe.origin
                            ));
                            self.remote.tailscale_probe = Some(probe.clone());
                            if enable {
                                match self.remote_start(&probe.origin, cx) {
                                    Ok(()) => self.copy_remote_pair(cx),
                                    Err(error) => self.remote.error = Some(error.to_string()),
                                }
                            }
                        }
                        Err(error) => {
                            let message = self.remote_settings_text(error.key);
                            self.remote.tailscale_status = Some(if error.detail.is_empty() {
                                message
                            } else {
                                format!("{message}\n{}", error.detail)
                            });
                        }
                    }
                }
            }
            cx.notify();
        }
    }

    pub(super) fn remote_setup_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remote.pairing_qr = None;
        let active = self
            .remote
            .server
            .as_ref()
            .is_some_and(|server| server.host.active());
        if !active && self.remote.tailscale_task.is_none() {
            self.start_remote_tailscale(false, cx);
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://desktop.example.ts.net"));
        let view = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let closing = view.clone();
            let input = input.clone();
            dialog
                .w(px(460.))
                .title(remote_dialog_title())
                .on_close(move |_, _, cx| {
                    closing.update(cx, |app, cx| {
                        app.remote.pairing_qr = None;
                        cx.notify();
                    })
                })
                .content(move |content, window, cx| {
                    let app = view.read(cx);
                    let server = app
                        .remote
                        .server
                        .as_ref()
                        .filter(|server| server.host.active());
                    let task = app.remote.tailscale_task.is_some();
                    let mut body = v_flex()
                        .id("remote-setup-body")
                        .debug_selector(|| "remote-setup-body".into())
                        .max_h((window.viewport_size().height - px(150.)).max(px(120.)))
                        .overflow_y_scroll()
                        .gap_2()
                        .text_sm()
                        .child(app.remote_pairing_scope_panel(view.clone()))
                        .child(
                            div()
                                .id("remote-instance")
                                .debug_selector(|| "remote-instance".into())
                                .text_xs()
                                .text_color(rgb(palette().muted))
                                .child(format!(
                                    "{} {} · PID {}",
                                    app.remote_settings_text(if cfg!(debug_assertions) {
                                        "development_instance"
                                    } else {
                                        "installed_instance"
                                    }),
                                    env!("CARGO_PKG_VERSION"),
                                    std::process::id()
                                )),
                        )
                        .child(app.remote_pairing_permission_panel(view.clone()));
                    if let Some(server) = server {
                        let copy_view = view.clone();
                        let stop_view = view.clone();
                        let copy_epoch = server.host.epoch().to_owned();
                        let stop_epoch = copy_epoch.clone();
                        body = body
                            .child(
                                div()
                                    .id("remote-address")
                                    .debug_selector(|| "remote-address".into())
                                    .min_w_0()
                                    .whitespace_normal()
                                    .child(server.host.origin().to_owned()),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("remote-pair")
                                            .debug_selector(|| "remote-pair".into())
                                            .primary()
                                            .label(app.remote_settings_text("copy_pair"))
                                            .on_click(move |_, _, cx| {
                                                copy_view.update(cx, |app, cx| {
                                                    if app.remote.server.as_ref().is_some_and(
                                                        |server| {
                                                            server.host.active()
                                                                && server.host.epoch() == copy_epoch
                                                        },
                                                    ) {
                                                        app.copy_remote_pair(cx);
                                                    }
                                                })
                                            }),
                                    )
                                    .child(
                                        Button::new("remote-stop")
                                            .debug_selector(|| "remote-stop".into())
                                            .label(app.remote_settings_text("stop"))
                                            .on_click(move |_, window, cx| {
                                                stop_view.update(cx, |app, cx| {
                                                    if !app.remote.server.as_ref().is_some_and(
                                                        |server| server.host.epoch() == stop_epoch,
                                                    ) {
                                                        return;
                                                    }
                                                    app.remote.revoke();
                                                    cx.notify();
                                                });
                                                window.close_dialog(cx);
                                            }),
                                    ),
                            )
                            .child(app.remote_pairing_panel(&server.host, view.clone()))
                            .child(app.remote_devices_panel(&server.host, view.clone()))
                            // Feedback must not move a device action out from under the pointer.
                            .when_some(app.remote.error.clone(), |body, message| {
                                body.child(message)
                            });
                    } else {
                        let enable_view = view.clone();
                        let check_view = view.clone();
                        let cancel_view = view.clone();
                        let lan_view = view.clone();
                        let advanced_view = view.clone();
                        body = body
                            .child(app.remote_settings_text("hint"))
                            .when_some(app.remote.tailscale_status.clone(), |body, message| {
                                body.child(
                                    div()
                                        .id("remote-tailscale-status")
                                        .debug_selector(|| "remote-tailscale-status".into())
                                        .text_xs()
                                        .whitespace_normal()
                                        .child(message),
                                )
                            })
                            .when_some(app.remote.tailscale_authorization.clone(), |body, url| {
                                body.child(
                                    Button::new("remote-authorize")
                                        .label(
                                            app.remote_settings_text(
                                                "tailscale_open_authorization",
                                            ),
                                        )
                                        .on_click(move |_, _, cx| cx.open_url(&url)),
                                )
                            })
                            .when_some(app.remote.error.clone(), |body, message| {
                                body.child(message)
                            })
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("remote-auto-enable")
                                            .debug_selector(|| "remote-auto-enable".into())
                                            .primary()
                                            .label(app.remote_settings_text("tailscale_auto_setup"))
                                            .disabled(task || !app.remote_writable())
                                            .on_click(move |_, _, cx| {
                                                enable_view.update(cx, |app, cx| {
                                                    app.start_remote_tailscale(true, cx)
                                                })
                                            }),
                                    )
                                    .child(
                                        Button::new("remote-tailscale-check")
                                            .label(app.remote_settings_text("tailscale_check"))
                                            .disabled(task)
                                            .on_click(move |_, _, cx| {
                                                check_view.update(cx, |app, cx| {
                                                    app.start_remote_tailscale(false, cx)
                                                })
                                            }),
                                    )
                                    .when(task, |row| {
                                        row.child(
                                            Button::new("remote-tailscale-cancel")
                                                .label(app.remote_settings_text("tailscale_cancel"))
                                                .on_click(move |_, _, cx| {
                                                    cancel_view.update(cx, |app, cx| {
                                                        if let Some(task) =
                                                            &app.remote.tailscale_task
                                                        {
                                                            task.cancel();
                                                        }
                                                        cx.notify();
                                                    });
                                                }),
                                        )
                                    }),
                            )
                            .child(
                                Button::new("remote-enable-lan")
                                    .debug_selector(|| "remote-enable-lan".into())
                                    .label(app.remote_settings_text("lan_setup"))
                                    .disabled(task || !app.remote_writable())
                                    .on_click(move |_, _, cx| {
                                        lan_view.update(cx, |app, cx| {
                                            match app.remote_start_lan(cx) {
                                                Ok(()) => app.copy_remote_pair(cx),
                                                Err(error) => {
                                                    app.remote.error = Some(error.to_string());
                                                    cx.notify();
                                                }
                                            }
                                        })
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette().muted))
                                    .child(app.remote_settings_text("lan_hint")),
                            )
                            .child(
                                Button::new("remote-advanced")
                                    .debug_selector(|| "remote-advanced".into())
                                    .ghost()
                                    .small()
                                    .label(app.remote_settings_text("manual_setup"))
                                    .on_click(move |_, _, cx| {
                                        advanced_view.update(cx, |app, cx| {
                                            app.remote.advanced = !app.remote.advanced;
                                            cx.notify();
                                        })
                                    }),
                            );
                        if app.remote.advanced {
                            let manual_view = view.clone();
                            let manual_input = input.clone();
                            body = body
                                .child(
                                    div()
                                        .id("remote-origin")
                                        .debug_selector(|| "remote-origin".into())
                                        .child(Input::new(&input)),
                                )
                                .child(
                                    Button::new("remote-enable")
                                        .debug_selector(|| "remote-enable".into())
                                        .label(app.remote_settings_text("tailscale_setup"))
                                        .disabled(task)
                                        .on_click(move |_, _, cx| {
                                            let origin =
                                                manual_input.read(cx).value().trim().to_owned();
                                            manual_view.update(cx, |app, cx| {
                                                if origin.is_empty() {
                                                    app.remote.error =
                                                        Some(app.remote_settings_text(
                                                            "tailscale_required",
                                                        ));
                                                } else {
                                                    match app.remote_start(&origin, cx) {
                                                        Ok(()) => app.copy_remote_pair(cx),
                                                        Err(error) => {
                                                            app.remote.error =
                                                                Some(error.to_string())
                                                        }
                                                    }
                                                }
                                                cx.notify();
                                            });
                                        }),
                                );
                        }
                    }
                    content.child(body)
                })
        });
    }
}
