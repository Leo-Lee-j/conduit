use super::*;

pub(super) fn count_text(count: usize) -> String {
    conduit::i18n::format("remote.paired_devices", &[("count", count.to_string())])
}

impl ConduitApp {
    fn set_remote_device_control(
        &mut self,
        epoch: &str,
        id: &str,
        expected: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self
            .remote
            .server
            .as_ref()
            .map(|server| &server.host)
            .filter(|host| host.active() && host.epoch() == epoch)
            .cloned()
        else {
            return;
        };
        match host.set_device_control(id, expected, !expected) {
            Ok(true) => {
                self.remote.error = Some(self.remote_settings_text(if expected {
                    "device_read_only_set"
                } else {
                    "device_control_set"
                }))
            }
            Ok(false) => return,
            Err(error) => {
                self.remote.stop();
                self.remote.error = Some(format!(
                    "{} {error}",
                    self.remote_settings_text("device_permission_failed")
                ));
            }
        }
        self.poll_remote_devices(cx);
        cx.notify();
    }

    fn begin_remote_device_scope_edit(
        &mut self,
        epoch: &str,
        id: &str,
        expected: WorkspaceScope,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self
            .remote
            .server
            .as_ref()
            .map(|server| &server.host)
            .filter(|host| host.active() && host.epoch() == epoch)
            .cloned()
        else {
            return;
        };
        if host.device_scope(id).as_ref() != Some(&expected) {
            return;
        }
        self.remote.device_scope_edit = Some(DeviceScopeEdit {
            epoch: epoch.to_owned(),
            device: id.to_owned(),
            original: expected.clone(),
            draft: expected,
        });
        cx.notify();
    }

    fn set_remote_device_configure(
        &mut self,
        epoch: &str,
        id: &str,
        expected: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self
            .remote
            .server
            .as_ref()
            .map(|server| &server.host)
            .filter(|host| host.active() && host.epoch() == epoch)
            .cloned()
        else {
            return;
        };
        match host.set_device_configure(id, expected, !expected) {
            Ok(true) => {
                self.remote.error = Some(self.remote_settings_text(if expected {
                    "device_configure_revoked"
                } else {
                    "device_configure_allowed"
                }));
            }
            Ok(false) => return,
            Err(error) => {
                self.remote.stop();
                self.remote.error = Some(format!(
                    "{} {error}",
                    self.remote_settings_text("device_permission_failed")
                ));
            }
        }
        self.poll_remote_devices(cx);
        cx.notify();
    }

    pub(super) fn set_remote_device_scope_draft(
        &mut self,
        epoch: &str,
        id: &str,
        expected_draft: &WorkspaceScope,
        scope: WorkspaceScope,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.remote.device_scope_edit.as_ref().cloned() else {
            return;
        };
        if edit.epoch != epoch
            || edit.device != id
            || &edit.draft != expected_draft
            || !scope.valid()
        {
            return;
        }
        let Some(host) = self
            .remote
            .server
            .as_ref()
            .map(|server| &server.host)
            .filter(|host| host.active() && host.epoch() == epoch)
            .cloned()
        else {
            return;
        };
        if host.device_scope(id).as_ref() != Some(&edit.original) {
            self.remote.device_scope_edit = None;
            cx.notify();
            return;
        }
        let Some(current) = self.remote.device_scope_edit.as_mut() else {
            return;
        };
        if current.epoch == epoch && current.device == id && current.draft == edit.draft {
            current.draft = scope;
            cx.notify();
        }
    }

    pub(super) fn save_remote_device_scope(
        &mut self,
        epoch: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.remote.device_scope_edit.as_ref().cloned() else {
            return;
        };
        if edit.epoch != epoch
            || edit.device != id
            || edit.draft == edit.original
            || edit.draft.empty()
            || !edit.draft.valid()
        {
            return;
        }
        let Some(host) = self
            .remote
            .server
            .as_ref()
            .map(|server| &server.host)
            .filter(|host| host.active() && host.epoch() == epoch)
            .cloned()
        else {
            return;
        };
        match host.set_device_scope(id, &edit.original, edit.draft) {
            Ok(true) => {
                self.remote.device_scope_edit = None;
                self.remote.error = Some(self.remote_settings_text("device_scope_updated"));
            }
            Ok(false) => {
                self.remote.device_scope_edit = None;
                self.remote.error = Some(self.remote_settings_text("device_scope_stale"));
            }
            Err(error) => {
                self.remote.stop();
                self.remote.error = Some(format!(
                    "{} {error}",
                    self.remote_settings_text("device_scope_failed")
                ));
            }
        }
        self.poll_remote_devices(cx);
        cx.notify();
    }

    pub(super) fn cancel_remote_device_scope_edit(
        &mut self,
        epoch: &str,
        id: &str,
        cx: &mut Context<Self>,
    ) {
        if self
            .remote
            .device_scope_edit
            .as_ref()
            .is_some_and(|edit| edit.epoch == epoch && edit.device == id)
        {
            self.remote.device_scope_edit = None;
            cx.notify();
        }
    }

    pub(super) fn poll_remote_devices(&mut self, cx: &mut Context<Self>) {
        let current = self
            .remote
            .server
            .as_ref()
            .map(|server| server.host.paired_devices())
            .unwrap_or_default();
        let stale_editor = self.remote.device_scope_edit.as_ref().is_some_and(|edit| {
            !self
                .remote
                .server
                .as_ref()
                .is_some_and(|server| server.host.active() && server.host.epoch() == edit.epoch)
                || !current.iter().any(|device| {
                    device.id.as_ref() == edit.device && device.workspaces == edit.original
                })
        });
        if stale_editor {
            self.remote.device_scope_edit = None;
        }
        if current != self.remote.paired_devices || stale_editor {
            self.remote.paired_devices = current;
            cx.notify();
        }
    }

    fn revoke_remote_device(&mut self, epoch: &str, id: &str, cx: &mut Context<Self>) {
        let Some(host) = self
            .remote
            .server
            .as_ref()
            .map(|server| &server.host)
            .filter(|host| host.active() && host.epoch() == epoch)
            .cloned()
        else {
            return;
        };
        match host.revoke_device(id) {
            Ok(true) => self.remote.error = Some(self.remote_settings_text("device_revoked")),
            Ok(false) => return,
            Err(error) => {
                self.remote.stop();
                self.remote.error = Some(format!(
                    "{} {error}",
                    self.remote_settings_text("device_revoke_failed")
                ));
            }
        }
        self.poll_remote_devices(cx);
        cx.notify();
    }

    pub(super) fn remote_devices_panel(&self, host: &Host, view: Entity<Self>) -> Div {
        let devices = host.paired_devices();
        let epoch = host.epoch().to_owned();
        v_flex()
            .gap_2()
            .min_w_0()
            .child(count_text(devices.len()))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette().muted))
                    .whitespace_normal()
                    .child(self.remote_settings_text("devices_hint")),
            )
            .when(devices.is_empty(), |panel| {
                panel.child(
                    div()
                        .id("remote-devices-empty")
                        .debug_selector(|| "remote-devices-empty".into())
                        .text_xs()
                        .child(self.remote_settings_text("devices_empty")),
                )
            })
            .child(
                v_flex()
                    .id("remote-device-list")
                    .debug_selector(|| "remote-device-list".into())
                    .min_w_0()
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(devices.into_iter().map(|device| {
                        let view = view.clone();
                        let epoch = epoch.clone();
                        let device_id = device.id.to_string();
                        let selector = format!("remote-revoke-{}", device.id);
                        let permission_selector = format!("remote-permission-{}", device.id);
                        let permission_view = view.clone();
                        let permission_epoch = epoch.clone();
                        let permission_id = device.id.clone();
                        let configure_selector = format!("remote-configure-{}", device.id);
                        let configure_view = view.clone();
                        let configure_epoch = epoch.clone();
                        let configure_id = device.id.to_string();
                        let configure_expected = device.configure;
                        let scope_selector = format!("remote-device-scope-edit-{}", device.id);
                        let scope_view = view.clone();
                        let scope_epoch = epoch.clone();
                        let scope_id = device.id.to_string();
                        let scope_expected = device.workspaces.clone();
                        let scope_text = self.remote_device_scope_text(&device.workspaces);
                        let editor = self
                            .remote
                            .device_scope_edit
                            .as_ref()
                            .filter(|edit| edit.device == device_id && edit.epoch == epoch)
                            .cloned();
                        let editor_view = view.clone();
                        let detail = format!(
                            "{} · {} · {} · {}",
                            self.remote_settings_text(if device.native {
                                "device_native"
                            } else {
                                "device_browser"
                            }),
                            device.id.chars().take(8).collect::<String>(),
                            self.remote_settings_text(if device.control {
                                "device_control"
                            } else {
                                "device_read_only"
                            }),
                            self.remote_settings_text(if device.configure {
                                "device_configure"
                            } else {
                                "device_no_configure"
                            })
                        );
                        let row = h_flex()
                            .flex_shrink_0()
                            .gap_2()
                            .min_w_0()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().child(device.name))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!(
                                                "remote-device-scope-{}",
                                                device.id
                                            )))
                                            .text_xs()
                                            .text_color(rgb(palette().muted))
                                            .truncate()
                                            .child(format!("{detail} · {scope_text}"))
                                            .tooltip(move |window, cx| {
                                                Tooltip::new(scope_text.clone()).build(window, cx)
                                            }),
                                    )
                                    .child(
                                        Button::new(SharedString::from(scope_selector.clone()))
                                            .debug_selector(move || scope_selector.clone())
                                            .small()
                                            .label(self.remote_settings_text("edit_device_scope"))
                                            .on_click(move |_, _, cx| {
                                                scope_view.update(cx, |app, cx| {
                                                    app.begin_remote_device_scope_edit(
                                                        &scope_epoch,
                                                        &scope_id,
                                                        scope_expected.clone(),
                                                        cx,
                                                    );
                                                })
                                            }),
                                    ),
                            )
                            .child(
                                Button::new(SharedString::from(permission_selector.clone()))
                                    .debug_selector(move || permission_selector.clone())
                                    .small()
                                    .label(self.remote_settings_text(if device.control {
                                        "device_make_read_only"
                                    } else {
                                        "device_allow_control"
                                    }))
                                    .on_click(move |_, _, cx| {
                                        permission_view.update(cx, |app, cx| {
                                            app.set_remote_device_control(
                                                &permission_epoch,
                                                &permission_id,
                                                device.control,
                                                cx,
                                            )
                                        })
                                    }),
                            )
                            .child(
                                Button::new(SharedString::from(configure_selector.clone()))
                                    .debug_selector(move || configure_selector.clone())
                                    .small()
                                    .label(self.remote_settings_text(if configure_expected {
                                        "device_revoke_configure"
                                    } else {
                                        "device_allow_configure"
                                    }))
                                    .on_click(move |_, _, cx| {
                                        configure_view.update(cx, |app, cx| {
                                            app.set_remote_device_configure(
                                                &configure_epoch,
                                                &configure_id,
                                                configure_expected,
                                                cx,
                                            );
                                        });
                                    }),
                            )
                            .child(
                                Button::new(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .small()
                                    .label(self.remote_settings_text("revoke_device"))
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |app, cx| {
                                            app.revoke_remote_device(&epoch, &device.id, cx);
                                        })
                                    }),
                            );
                        if let Some(editor) = editor {
                            v_flex()
                                .gap_1()
                                .min_w_0()
                                .child(row)
                                .child(self.remote_device_scope_editor(editor_view, editor))
                        } else {
                            v_flex().min_w_0().child(row)
                        }
                    })),
            )
    }
}

#[cfg(test)]
mod tests;
