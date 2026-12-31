use super::*;
use gpui_kit::{Bounds, canvas, fill, point, size};
use qrcodegen::{QrCode, QrCodeEcc};
mod scope;

const QUIET_ZONE: i32 = 4;
const QR_SIZE: f32 = 196.;

pub(super) struct PairingQr {
    epoch: String,
    ticket: Arc<remote::PairingLink>,
    code: Arc<QrCode>,
    remaining: u64,
}

fn encode(url: &str) -> Result<Arc<QrCode>, String> {
    QrCode::encode_text(url, QrCodeEcc::Medium)
        .map(Arc::new)
        .map_err(|_| conduit::i18n::text("remote.qr_failed"))
}

/// Integral physical pixels and a four-module white border at every DPI.
fn module_pixels(code: &QrCode, physical_size: f32) -> f32 {
    (physical_size / (code.size() + QUIET_ZONE * 2) as f32)
        .floor()
        .max(1.)
}

fn qr_canvas(code: Arc<QrCode>, host: Host, ticket: Arc<remote::PairingLink>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            window.paint_quad(fill(bounds, rgb(0xffffff)));
            // Recheck at paint too: a consumed/replaced ticket must never be
            // painted from a stale render tree while waiting for the next poll.
            if host.pairing_remaining(&ticket).is_none() {
                return;
            }
            let scale = window.scale_factor();
            let physical = f32::from(bounds.size.width.min(bounds.size.height)) * scale;
            let module = module_pixels(&code, physical);
            let side = (code.size() + QUIET_ZONE * 2) as f32 * module;
            let offset = ((physical - side) / 2.).floor() + QUIET_ZONE as f32 * module;
            let left = (f32::from(bounds.origin.x) * scale).round() + offset;
            let top = (f32::from(bounds.origin.y) * scale).round() + offset;
            for y in 0..code.size() {
                for x in 0..code.size() {
                    if code.get_module(x, y) {
                        window.paint_quad(fill(
                            Bounds::new(
                                point(
                                    px((left + x as f32 * module) / scale),
                                    px((top + y as f32 * module) / scale),
                                ),
                                size(px(module / scale), px(module / scale)),
                            ),
                            rgb(0x000000),
                        ));
                    }
                }
            }
        },
    )
    .size_full()
}

impl ConduitApp {
    fn remote_pairing_control(&self) -> bool {
        self.remote
            .server
            .as_ref()
            .filter(|server| server.host.active())
            .map_or(!self.remote.pairing_read_only, |server| {
                server.host.pairing_control()
            })
    }

    fn set_remote_pairing_control(
        &mut self,
        epoch: Option<&str>,
        expected: bool,
        control: bool,
        cx: &mut Context<Self>,
    ) {
        let host = self
            .remote
            .server
            .as_ref()
            .map(|server| &server.host)
            .filter(|host| host.active());
        if host.map(Host::epoch) != epoch
            || self.remote_pairing_control() != expected
            || control == expected
        {
            return;
        }
        if let Some(host) = host
            && !host.set_pairing_control(expected, control)
        {
            return;
        }
        self.remote.pairing_read_only = !control;
        self.remote.pairing_qr = None;
        self.remote.error = epoch.map(|_| self.remote_settings_text("pair_permission_changed"));
        cx.notify();
    }

    pub(super) fn remote_pairing_permission_panel(&self, view: Entity<Self>) -> Div {
        let control = self.remote_pairing_control();
        let epoch = self
            .remote
            .server
            .as_ref()
            .filter(|server| server.host.active())
            .map(|server| server.host.epoch().to_owned());
        v_flex()
            .gap_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .text_xs()
                            .child(self.remote_settings_text("pair_permission")),
                    )
                    .children([false, true].into_iter().map(|allowed| {
                        let view = view.clone();
                        let epoch = epoch.clone();
                        let id = if allowed {
                            "remote-pair-control"
                        } else {
                            "remote-pair-read-only"
                        };
                        Button::new(id)
                            .debug_selector(move || id.into())
                            .small()
                            .selected(control == allowed)
                            .label(self.remote_settings_text(if allowed {
                                "device_control"
                            } else {
                                "device_read_only"
                            }))
                            .on_click(move |_, _, cx| {
                                view.update(cx, |app, cx| {
                                    app.set_remote_pairing_control(
                                        epoch.as_deref(),
                                        control,
                                        allowed,
                                        cx,
                                    );
                                })
                            })
                    })),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(palette().muted))
                    .whitespace_normal()
                    .child(self.remote_settings_text(if control {
                        "pair_control_hint"
                    } else {
                        "pair_read_only_hint"
                    })),
            )
    }

    fn show_remote_pairing(&mut self, epoch: &str, refresh: bool, cx: &mut Context<Self>) {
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
        let result = host
            .pairing_link(refresh)
            .map_err(|error| error.to_string())
            .and_then(|ticket| {
                let code = encode(ticket.url())?;
                let remaining = host
                    .pairing_remaining(&ticket)
                    .ok_or_else(|| self.remote_settings_text("qr_unavailable"))?;
                Ok(PairingQr {
                    epoch: epoch.into(),
                    ticket: Arc::new(ticket),
                    code,
                    remaining,
                })
            });
        match result {
            Ok(qr) => {
                self.remote.pairing_qr = Some(qr);
                self.remote.error = None;
            }
            Err(error) => {
                self.remote.pairing_qr = None;
                self.remote.error = Some(error);
            }
        }
        cx.notify();
    }

    pub(super) fn poll_remote_pairing(&mut self, cx: &mut Context<Self>) {
        let Some(qr) = self.remote.pairing_qr.as_mut() else {
            return;
        };
        let remaining = self
            .remote
            .server
            .as_ref()
            .filter(|server| server.host.epoch() == qr.epoch)
            .and_then(|server| server.host.pairing_remaining(&qr.ticket));
        match remaining {
            Some(remaining) if qr.remaining == remaining => return,
            Some(remaining) => qr.remaining = remaining,
            None => self.remote.pairing_qr = None,
        }
        cx.notify();
    }

    pub(super) fn remote_pairing_panel(&self, host: &Host, view: Entity<Self>) -> Div {
        let qr =
            self.remote.pairing_qr.as_ref().filter(|qr| {
                qr.epoch == host.epoch() && host.pairing_remaining(&qr.ticket).is_some()
            });
        let epoch = host.epoch().to_owned();
        let show_view = view.clone();
        let show_epoch = epoch.clone();
        let shown = qr.is_some();
        v_flex()
            .gap_2()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("remote-qr-toggle")
                            .debug_selector(|| "remote-qr-toggle".into())
                            .small()
                            .label(self.remote_settings_text(if shown {
                                "qr_hide"
                            } else {
                                "qr_show"
                            }))
                            .on_click(move |_, _, cx| {
                                show_view.update(cx, |app, cx| {
                                    if !app.remote.server.as_ref().is_some_and(|server| {
                                        server.host.active() && server.host.epoch() == show_epoch
                                    }) {
                                        return;
                                    }
                                    if shown {
                                        app.remote.pairing_qr = None;
                                        cx.notify();
                                    } else {
                                        app.show_remote_pairing(&show_epoch, false, cx);
                                    }
                                })
                            }),
                    )
                    .when(shown, |row| {
                        row.child(
                            Button::new("remote-qr-refresh")
                                .debug_selector(|| "remote-qr-refresh".into())
                                .small()
                                .label(self.remote_settings_text("qr_refresh"))
                                .on_click(move |_, _, cx| {
                                    view.update(cx, |app, cx| {
                                        app.show_remote_pairing(&epoch, true, cx)
                                    })
                                }),
                        )
                    }),
            )
            .when_some(qr, |panel, qr| {
                panel
                    .child(
                        div()
                            .id("remote-qr-image")
                            .debug_selector(|| "remote-qr-image".into())
                            .flex_shrink_0()
                            .w(px(QR_SIZE))
                            .h(px(QR_SIZE))
                            .child(qr_canvas(qr.code.clone(), host.clone(), qr.ticket.clone())),
                    )
                    .child(
                        div()
                            .text_xs()
                            .whitespace_normal()
                            .child(conduit::i18n::format(
                                "remote.qr_hint",
                                &[(
                                    "seconds",
                                    host.pairing_remaining(&qr.ticket).unwrap_or(0).to_string(),
                                )],
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .whitespace_normal()
                            .text_color(rgb(palette().muted))
                            .child(self.remote_settings_text("qr_refresh_hint")),
                    )
            })
    }
}

#[cfg(test)]
mod tests;
