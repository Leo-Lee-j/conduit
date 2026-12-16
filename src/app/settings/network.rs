//! Network and remote connections, including the outbound proxy editor.
use super::*;
use conduit::network::{ProxyKind, ProxyMode, ProxySettings};

const TEST_TARGET: &str = "https://api.github.com/";

fn text(key: &str) -> SharedString {
    conduit::i18n::text(&format!("network.proxy.{key}")).into()
}

fn mode_label(mode: ProxyMode) -> SharedString {
    text(match mode {
        ProxyMode::System => "mode_system",
        ProxyMode::Off => "mode_off",
        ProxyMode::Manual => "mode_manual",
    })
}

pub(super) fn proxy_status(settings: &ProxySettings) -> String {
    match settings.mode {
        ProxyMode::Manual => settings
            .summary()
            .unwrap_or_else(|| text("invalid_fallback_direct").to_string()),
        mode => mode_label(mode).to_string(),
    }
}

struct ProxyEditor {
    app: Entity<ConduitApp>,
    mode: ProxyMode,
    kind: ProxyKind,
    server: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    bypass: Entity<InputState>,
    error: Option<String>,
    /// `Ok(status)` or `Err(message)` from the last connection test.
    test: Option<Result<u16, String>>,
    testing: bool,
    test_generation: u64,
}

impl ProxyEditor {
    fn new(
        app: Entity<ConduitApp>,
        settings: ProxySettings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |value: &str, placeholder: &str, masked: bool, cx: &mut Context<Self>| {
            let value = value.to_owned();
            let placeholder = text(placeholder);
            cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(masked)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        Self {
            server: input(&settings.server, "server_placeholder", false, cx),
            username: input(&settings.username, "username_placeholder", false, cx),
            password: input(&settings.password, "password_placeholder", true, cx),
            bypass: input(&settings.bypass, "bypass_placeholder", false, cx),
            app,
            mode: settings.mode,
            kind: settings.kind,
            error: None,
            test: None,
            testing: false,
            test_generation: 0,
        }
    }

    fn draft(&self, cx: &App) -> ProxySettings {
        ProxySettings {
            mode: self.mode,
            kind: self.kind,
            server: self.server.read(cx).value().to_string(),
            username: self.username.read(cx).value().to_string(),
            password: self.password.read(cx).value().to_string(),
            bypass: self.bypass.read(cx).value().to_string(),
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let settings = match self.draft(cx).normalized() {
            Ok(settings) => settings,
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let saved = self.app.update(cx, |app, cx| {
            if !app.writable || app.closing {
                return false;
            }
            app.store.network.proxy = settings;
            conduit::network::install(&app.store.network);
            app.persist();
            cx.notify();
            true
        });
        if saved {
            window.close_dialog(cx);
        } else {
            self.error = Some(conduit::i18n::text("network.proxy.read_only"));
            cx.notify();
        }
    }

    fn run_test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft(cx);
        self.test_generation += 1;
        let generation = self.test_generation;
        self.testing = true;
        self.test = None;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { conduit::network::test(&draft, TEST_TARGET) })
                .await;
            let _ = this.update(cx, |editor, cx| {
                // Edits or a newer test supersede this receipt.
                if editor.test_generation == generation {
                    editor.testing = false;
                    editor.test = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn invalidate_test(&mut self, cx: &mut Context<Self>) {
        self.test_generation += 1;
        self.testing = false;
        self.test = None;
        self.error = None;
        cx.notify();
    }
}

fn labeled(label: SharedString, control: impl IntoElement) -> Div {
    v_flex()
        .gap_1()
        .child(
            div()
                .text_size(ui_text_size(12.))
                .text_color(rgb(palette().muted))
                .child(label),
        )
        .child(control)
}

impl Render for ProxyEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let manual = self.mode == ProxyMode::Manual;
        let modes = [ProxyMode::System, ProxyMode::Off, ProxyMode::Manual];
        let mut mode_tabs = TabBar::new("network-proxy-mode")
            .small()
            .segmented()
            .selected_index(modes.iter().position(|m| *m == self.mode).unwrap_or(0));
        for mode in modes {
            mode_tabs = mode_tabs.child(Tab::new().label(mode_label(mode)).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.mode = mode;
                    this.invalidate_test(cx);
                },
            )));
        }
        let mut kind_tabs = TabBar::new("network-proxy-kind")
            .small()
            .segmented()
            .selected_index(
                ProxyKind::ALL
                    .iter()
                    .position(|k| *k == self.kind)
                    .unwrap_or(0),
            );
        for kind in ProxyKind::ALL {
            kind_tabs = kind_tabs.child(Tab::new().label(kind.label()).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.kind = kind;
                    this.invalidate_test(cx);
                },
            )));
        }
        let hint = text(match self.mode {
            ProxyMode::System => "mode_system_hint",
            ProxyMode::Off => "mode_off_hint",
            ProxyMode::Manual if self.kind == ProxyKind::Socks5 => "socks_hint",
            ProxyMode::Manual => "mode_manual_hint",
        });
        let test_line = match (&self.test, self.testing) {
            (_, true) => Some((text("testing").to_string(), palette().muted)),
            (Some(Ok(status)), _) => Some((
                conduit::i18n::format("network.proxy.test_ok", &[("status", status.to_string())]),
                palette().activity_running,
            )),
            (Some(Err(error)), _) => Some((
                conduit::i18n::format("network.proxy.test_failed", &[("error", error.clone())]),
                palette().danger_text,
            )),
            _ => None,
        };
        v_flex()
            .id("network-proxy-editor")
            .debug_selector(|| "network-proxy-editor".into())
            .gap_3()
            .text_size(ui_text_size(14.))
            .child(labeled(text("mode"), mode_tabs))
            .child(
                div()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(palette().muted))
                    .child(hint),
            )
            .when(manual, |body| {
                body.child(labeled(text("kind"), kind_tabs))
                    .child(labeled(
                        text("server"),
                        settings_input(&self.server).aria_label(text("server")),
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                labeled(
                                    text("username"),
                                    settings_input(&self.username).aria_label(text("username")),
                                )
                                .flex_1(),
                            )
                            .child(
                                labeled(
                                    text("password"),
                                    settings_input(&self.password)
                                        .mask_toggle()
                                        .aria_label(text("password")),
                                )
                                .flex_1(),
                            ),
                    )
                    .child(labeled(
                        text("bypass"),
                        settings_input(&self.bypass).aria_label(text("bypass")),
                    ))
            })
            .when_some(test_line, |body, (line, color)| {
                body.child(
                    div()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(color))
                        .child(line),
                )
            })
            .when_some(self.error.clone(), |body, error| {
                body.child(
                    div()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(palette().danger_text))
                        .child(error),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("network-proxy-test")
                            .label(text("test"))
                            .ghost()
                            .disabled(self.testing)
                            .on_click(cx.listener(|this, _, window, cx| this.run_test(window, cx))),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("network-proxy-cancel")
                            .label(conduit::i18n::text_static("git_branches.cancel"))
                            .ghost()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("network-proxy-save")
                            .debug_selector(|| "network-proxy-save".into())
                            .label(text("save"))
                            .primary()
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

impl ConduitApp {
    pub(super) fn settings_network_page(&self, disabled: bool, view: Entity<Self>) -> SettingPage {
        settings_page(
            conduit::i18n::text_static("settings.navigation.network"),
            FullIconName::Network,
        )
        .groups(vec![
            self.network_settings_section(view.clone(), disabled),
            #[cfg(feature = "remote")]
            self.remote_settings_section(view, disabled),
        ])
    }

    fn network_settings_section(&self, view: Entity<Self>, disabled: bool) -> SettingGroup {
        let status = proxy_status(&self.store.network.proxy);
        settings_section(text("section")).items(vec![
            SettingItem::new(
                text("title"),
                SettingField::render(move |_, _, _| {
                    let view = view.clone();
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .justify_end()
                        .child(
                            div()
                                .text_size(ui_text_size(13.))
                                .text_color(rgb(palette().muted))
                                .child(status.clone()),
                        )
                        .child(
                            Button::new("network-proxy-configure")
                                .debug_selector(|| "network-proxy-configure".into())
                                .small()
                                .label(text("configure"))
                                .disabled(disabled)
                                .on_click(move |_, window, cx| {
                                    view.update(cx, |app, cx| app.open_proxy_editor(window, cx));
                                }),
                        )
                }),
            )
            .description(settings_description(text("description")))
            .disabled(disabled),
        ])
    }

    pub(in crate::app) fn open_proxy_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing {
            return;
        }
        let app = cx.entity();
        // Clone settings while this app update is active. The editor constructor
        // must not read the same entity again: this method is called from a
        // `view.update` callback and a nested entity read would panic at runtime.
        let settings = self.store.network.proxy.clone();
        let editor = cx.new(|cx| ProxyEditor::new(app, settings, window, cx));
        window.open_dialog(cx, move |dialog, window, _| {
            let editor = editor.clone();
            dialog
                .w(px(
                    (f32::from(window.viewport_size().width) - 60.).clamp(0., 560.)
                ))
                .title(text("dialog_title"))
                .content(move |body, _, _| body.child(editor.clone()))
        });
    }
}

#[cfg(test)]
mod tests {
    // No glob import: the settings prelude shadows the `test` attribute.
    use super::proxy_status;
    use conduit::network::{ProxyKind, ProxyMode, ProxySettings};

    #[test]
    fn status_hides_credentials_and_flags_invalid_manual_settings() {
        let _locale = crate::test_support::chinese();
        let mut settings = ProxySettings {
            mode: ProxyMode::Manual,
            kind: ProxyKind::Socks5,
            server: "127.0.0.1:7890".into(),
            username: "user".into(),
            password: "secret".into(),
            ..Default::default()
        };
        let status = proxy_status(&settings);
        assert_eq!(status, "SOCKS5 · 127.0.0.1:7890");
        assert!(!status.contains("secret"));
        settings.server.clear();
        assert_ne!(proxy_status(&settings), "SOCKS5 · ");
        assert_eq!(proxy_status(&ProxySettings::default()), "跟随系统");
    }
}
