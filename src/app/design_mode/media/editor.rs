use super::*;

struct Editor {
    app: Entity<ConduitApp>,
    kind: Kind,
    original: Option<Route>,
    fields: [Entity<InputState>; 4],
    saving: bool,
    error: Option<String>,
    discard: bool,
}

impl ConduitApp {
    pub(in crate::app) fn edit_media_route(
        &mut self,
        kind: Kind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.media_writable() {
            return;
        }
        let original = self.store.media.route(kind).cloned();
        let value = original.clone().unwrap_or_default();
        let fields = [value.name, value.base, value.model, String::new()]
            .map(|v| cx.new(|cx| InputState::new(window, cx).default_value(v)));
        fields[3].update(cx, |input, cx| {
            input.set_masked(true, window, cx);
        });
        let app = cx.entity();
        let editor = cx.new(|_| Editor {
            app,
            kind,
            original,
            fields,
            saving: false,
            error: None,
            discard: false,
        });
        window.open_dialog(cx, move |dialog, window, cx| {
            let editor = editor.clone();
            let cancel = editor.clone();
            let saving = editor.read(cx).saving;
            dialog
                .title(kind.label())
                .centered()
                .overlay_closable(false)
                .keyboard(!saving)
                .close_button(!saving)
                .w((window.viewport_size().width - px(48.)).min(px(500.)))
                .on_cancel(move |_, _, cx| cancel.update(cx, |editor, cx| editor.can_close(cx)))
                .content(move |content, _, _| content.child(editor.clone()))
        });
    }
}

impl Editor {
    fn values(&self, cx: &App) -> [String; 4] {
        std::array::from_fn(|i| self.fields[i].read(cx).value().trim().to_owned())
    }
    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.saving {
            return false;
        }
        let v = self.original.clone().unwrap_or_default();
        if self.discard || self.values(cx) == [v.name, v.base, v.model, String::new()] {
            return true;
        }
        self.discard = true;
        cx.notify();
        false
    }
    fn save(&mut self, remove: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let [name, base, model, key] = self.values(cx);
        let mut route = Route {
            name,
            base: base.trim_end_matches('/').into(),
            model,
            ..Default::default()
        };
        if !remove {
            if !route.validate() {
                self.error = Some(label("media.invalid").into());
                cx.notify();
                return;
            }
            if key.is_empty() {
                if let Some(old) = &self.original
                    && old.protected_key.is_some()
                {
                    if route.base != old.base {
                        self.error = Some(label("media.rekey").into());
                        cx.notify();
                        return;
                    }
                    route.protected_key = old.protected_key.clone();
                }
            } else {
                let Ok(cipher) = crate::providers::credentials::protect(&key) else {
                    self.error = Some(label("media.key_error").into());
                    cx.notify();
                    return;
                };
                route.protected_key = Some(cipher);
            }
        }
        let view = cx.entity();
        let kind = self.kind;
        self.saving = self.app.update(cx, |app, cx| {
            if !app.media_writable() || app.store.media.route(kind) != self.original.as_ref() {
                return false;
            }
            let before = app.store.media.clone();
            let Some(revision) = before.sequence.checked_add(1) else {
                return false;
            };
            route.revision = revision;
            app.store.media.sequence = revision;
            let slot = match kind {
                Kind::Image => &mut app.store.media.image,
                Kind::Video => &mut app.store.media.video,
            };
            *slot = (!remove).then_some(route);
            let depth = window.active_dialog_count(cx);
            app.save_media(before, window, cx, move |app, window, cx, ok| {
                view.update(cx, |editor, cx| {
                    editor.saving = false;
                    editor.error = app.design_ui.media.error.clone();
                    cx.notify();
                });
                if ok && window.active_dialog_count(cx) == depth {
                    window.close_dialog(cx);
                }
            });
            true
        });
        if !self.saving {
            self.error = Some(label("media.changed").into());
        }
        cx.notify();
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let protocol = match self.kind {
            Kind::Image => "Images · POST /images/generations",
            Kind::Video => "Runway · POST /text_to_video · 1280:720 · 5s",
        };
        let mut body = v_flex()
            .id("media-service-editor")
            .gap_2()
            .max_h((window.viewport_size().height - px(180.)).max(px(120.)))
            .overflow_y_scroll()
            .child(div().text_sm().child(protocol));
        for (i, key) in [
            "media.name",
            "media.base",
            "media.model",
            if self
                .original
                .as_ref()
                .is_some_and(|r| r.protected_key.is_some())
            {
                "settings.models.enter_api_key_leave_empty_to_keep"
            } else {
                "media.key"
            },
        ]
        .into_iter()
        .enumerate()
        {
            body = body
                .child(div().text_xs().child(label(key)))
                .child(Input::new(&self.fields[i]).disabled(self.saving).h(px(32.)));
        }
        body.children(self.error.clone().map(|err| {
            div()
                .text_sm()
                .text_color(rgb(palette().error_text))
                .child(err)
        }))
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .when(self.original.is_some(), |row| {
                    row.child(
                        Button::new("media-remove")
                            .small()
                            .ghost()
                            .label(label("media.remove"))
                            .disabled(self.saving)
                            .on_click(
                                cx.listener(|editor, _, window, cx| editor.save(true, window, cx)),
                            ),
                    )
                })
                .child(div().flex_1())
                .child(
                    Button::new("media-cancel")
                        .small()
                        .label(label(if self.discard {
                            "media.discard"
                        } else {
                            "media.cancel"
                        }))
                        .disabled(self.saving)
                        .on_click(cx.listener(|editor, _, window, cx| {
                            if editor.can_close(cx) {
                                window.close_dialog(cx);
                            }
                        })),
                )
                .child(
                    Button::new("media-save")
                        .small()
                        .primary()
                        .label(label("media.save"))
                        .disabled(self.saving)
                        .on_click(
                            cx.listener(|editor, _, window, cx| editor.save(false, window, cx)),
                        ),
                ),
        )
    }
}
