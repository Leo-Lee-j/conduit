use super::*;
use crate::design::media::{Kind, Policy, Route, State};
use gpui_kit::component::checkbox::Checkbox;

mod editor;
mod jobs;
mod tools;

#[derive(Default)]
pub(super) struct Controller {
    saving: bool,
    error: Option<String>,
    active: Option<u64>,
    pending_poll: Option<(u64, std::sync::Arc<()>)>,
    bridges: std::collections::HashMap<u64, tools::Turn>,
}

impl ConduitApp {
    // Other Store fields may change while waiting. Only roll back the media mutation.
    fn save_media(
        &mut self,
        before: State,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>, bool) + 'static,
    ) {
        let receipt = self.persist_confirmed();
        self.design_ui.media.saving = true;
        self.design_ui.media.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = match receipt {
                Ok(r) => r.wait(cx.background_executor()).await,
                Err(error) => Err(error),
            };
            let _ = this.update_in(cx, |app, window, cx| {
                app.design_ui.media.saving = false;
                let ok = result.is_ok();
                if let Err(error) = result {
                    app.store.media = before;
                    app.design_ui.media.error = Some(error);
                    app.persist();
                }
                done(app, window, cx, ok);
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::app) fn media_writable(&self) -> bool {
        self.writable
            && !self.closing
            && !self.design_ui.media.saving
            && self.design_ui.media.active.is_none()
    }
    pub(in crate::app) fn media_saving(&self) -> bool {
        self.design_ui.media.saving
    }

    pub(in crate::app) fn design_permission_button(
        &self,
        id: u64,
        view: Entity<Self>,
    ) -> AnyElement {
        let tip = format!(
            "{} · {}",
            label("media.permissions"),
            self.store.media.policy(id).permission().label()
        );
        Button::new("permission-picker-trigger")
            .debug_selector(|| "permission-picker-trigger".into())
            .ghost()
            .small()
            .compact()
            .h(px(28.))
            .icon(FullIconName::Shield)
            .tooltip(tip.clone())
            .accessibility_label(tip)
            .disabled(self.closing)
            .on_click(move |_, window, cx| {
                view.update(cx, |app, cx| app.open_design_media(id, window, cx))
            })
            .into_any_element()
    }

    pub(in crate::app) fn media_services(&self, view: Entity<Self>) -> AnyElement {
        let mut row = h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .items_center()
            .pb_2()
            .child(div().text_sm().child(label("media.services")));
        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            let title = self
                .store
                .media
                .route(kind)
                .map(|r| format!("{} · {}", r.name, r.model))
                .unwrap_or_else(|| label("media.empty").into());
            let view = view.clone();
            row = row.child(
                Button::new(("media-config", i))
                    .small()
                    .icon(FullIconName::Settings)
                    .label(kind.label())
                    .tooltip(title)
                    .disabled(!self.media_writable())
                    .on_click(move |_, window, cx| {
                        view.update(cx, |app, cx| app.edit_media_route(kind, window, cx))
                    }),
            );
        }
        row.into_any_element()
    }

    fn open_design_media(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_session != Some(id) || self.store.design.conversation_owner(id).is_none() {
            return;
        }
        if let Some(preview) = &self.design_ui.preview {
            preview.visible(false);
        }
        let host = cx.entity();
        let prompt = cx.new(|cx| TextareaState::new(window, cx).placeholder(label("media.prompt")));
        window.open_dialog(cx, move |dialog, window, _| {
            let host = host.clone();
            let prompt = prompt.clone();
            dialog
                .title(label("media.permissions"))
                .centered()
                .w((window.viewport_size().width - px(48.)).min(px(560.)))
                .content(move |content, window, cx| {
                    let app = host.read(cx);
                    let policy = app.store.media.policy(id);
                    let enabled = app.can_change_media(id);
                    let mut body = v_flex()
                        .id("design-media-content")
                        .gap_3()
                        .max_h((window.viewport_size().height - px(186.)).max(px(120.)))
                        .overflow_y_scroll();
                    for (i, (key, checked)) in [
                        ("media.write", !policy.read_only),
                        ("media.ask_image", !policy.block_image),
                        ("media.ask_video", !policy.block_video),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let host = host.clone();
                        body = body.child(
                            Checkbox::new(("media-access", i))
                                .debug_selector(move || key.into())
                                .small()
                                .label(label(key))
                                .checked(checked)
                                .disabled(!enabled || (i > 0 && policy.read_only))
                                .on_click(move |checked: &bool, window, cx| {
                                    host.update(cx, |app, cx| {
                                        if !app.can_change_media(id) {
                                            return;
                                        }
                                        let mut next = app.store.media.policy(id);
                                        match i {
                                            0 => next.read_only = !*checked,
                                            1 => next.block_image = !*checked,
                                            _ => next.block_video = !*checked,
                                        }
                                        let before = app.store.media.clone();
                                        if next == Policy::default() {
                                            app.store.media.policies.remove(&id);
                                        } else {
                                            app.store.media.policies.insert(id, next);
                                        }
                                        app.session_control.changed(id);
                                        app.save_media(before, window, cx, |_, _, _, _| {});
                                    })
                                }),
                        );
                    }
                    body = body
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette().muted))
                                .child(label(if app.session_busy(id) {
                                    "media.busy"
                                } else {
                                    "media.scope"
                                })),
                        )
                        .child(app.media_services(host.clone()));
                    for kind in Kind::ALL {
                        if let Some(route) = app.store.media.route(kind) {
                            body = body.child(div().text_xs().child(format!(
                                "{} · {} · {}",
                                kind.label(),
                                route.name,
                                route.model
                            )));
                        }
                    }
                    content.child(
                        body.child(app.media_jobs(id, host.clone(), prompt.clone()))
                            .children(app.design_ui.media.error.clone().map(|err| {
                                div()
                                    .text_sm()
                                    .text_color(rgb(palette().error_text))
                                    .child(err)
                            })),
                    )
                })
        });
    }

    fn can_change_media(&self, id: u64) -> bool {
        self.media_writable()
            && self.selected_session == Some(id)
            && !self.session_busy(id)
            && !self.queued_messages.contains_key(&id)
            && !self.design_save_pending()
            && self.session(id).is_some_and(|s| !s.archived)
            && self.store.design.conversation_owner(id).is_some()
    }
}
