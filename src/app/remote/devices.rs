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

    pub(super) fn poll_remote_devices(&mut self, cx: &mut Context<Self>) {
        let current = self
            .remote
            .server
            .as_ref()
            .map(|server| server.host.paired_devices())
            .unwrap_or_default();
        if current != self.remote.paired_devices {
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
                        let selector = format!("remote-revoke-{}", device.id);
                        let permission_selector = format!("remote-permission-{}", device.id);
                        let permission_view = view.clone();
                        let permission_epoch = epoch.clone();
                        let permission_id = device.id.clone();
                        let scope_text = self.remote_device_scope_text(&device.workspaces);
                        let detail = format!(
                            "{} · {} · {}",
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
                            })
                        );
                        h_flex()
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
                                Button::new(SharedString::from(selector.clone()))
                                    .debug_selector(move || selector.clone())
                                    .small()
                                    .label(self.remote_settings_text("revoke_device"))
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |app, cx| {
                                            app.revoke_remote_device(&epoch, &device.id, cx);
                                        })
                                    }),
                            )
                    })),
            )
    }
}

#[cfg(test)]
mod tests;
