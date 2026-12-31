//! A recovery ticket belongs to one successful native compaction and one composer.
use super::*;

impl ConduitApp {
    fn recovery_ticket(&self, id: u64) -> Option<&str> {
        let session = self.session(id)?;
        if self.composer_session() != Some(id)
            || self.composer_read_only()
            || !self.writable
            || self.closing
            || self.session_busy(id)
            || self.composer_save_pending()
            || self.session_draft_save_pending(id)
            || session.archived
            || session.is_subagent
            || session.interrupted
            || !session.transcript.loaded
        {
            return None;
        }
        session.handoff.pending_compaction.as_deref()
    }

    pub(in crate::app) fn recovery_button(
        &self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ticket = self.recovery_ticket(id)?.to_owned();
        Some(
            Button::new("handoff-recovery")
                .small()
                .ghost()
                .debug_selector(|| "handoff-recovery".into())
                .label(label("workflow.recovery_open"))
                .on_click(self.composer_listener(cx, move |app, _, window, cx| {
                    if app.recovery_ticket(id) == Some(ticket.as_str()) {
                        app.preview_recovery(id, ticket.clone(), window, cx);
                    }
                }))
                .into_any_element(),
        )
    }

    fn preview_recovery(
        &mut self,
        id: u64,
        ticket: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self
            .composer_workspace()
            .and_then(|i| self.store.workspaces.get(i))
        else {
            return;
        };
        let Some(session) = workspace.sessions.iter().find(|s| s.id == id) else {
            return;
        };
        let text = match workflow::recovery(&workspace.path, session, &self.store.workflow.tasks) {
            Ok(text) => text,
            Err(message) => {
                self.notify_composer_warning(message, cx);
                return;
            }
        };
        let preview = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
        let binding = self.composer_binding();
        let host = cx.weak_entity();
        let error = cx.new(|_| None::<String>);
        window.open_alert_dialog(cx, move |dialog, window, cx| {
            let error = error.clone();
            let height = (window.viewport_size().height - px(270.)).clamp(px(72.), px(220.));
            let binding = binding.clone();
            let host = host.clone();
            let ticket = ticket.clone();
            let preview = preview.clone();
            dialog
                .confirm()
                .title(label("workflow.recovery_open"))
                .description(
                    v_flex()
                        .gap_2()
                        .child(label("workflow.recovery_hint"))
                        .child(
                            Textarea::new(&preview)
                                .aria_label(label("workflow.recovery_open"))
                                .h(height),
                        )
                        .when_some(error.read(cx).clone(), |body, message| {
                            body.child(
                                div()
                                    .id("recovery-error")
                                    .debug_selector(|| "recovery-error".into())
                                    .text_color(rgb(palette().danger_text))
                                    .child(message),
                            )
                        }),
                )
                .ok_text(label("workflow.recovery_append"))
                .cancel_text(label("git_branches.cancel"))
                .on_ok(move |_, window, cx| {
                    let text = preview.read(cx).value();
                    let result = host
                        .update(cx, |app, cx| {
                            app.with_composer(binding.clone(), cx, |app, cx| {
                                app.append_recovery(id, &ticket, &text, window, cx)
                            })
                        })
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| Err(label("workflow.recovery_stale").into()));
                    if let Err(message) = result {
                        error.update(cx, |error, _| *error = Some(message));
                        window.refresh();
                        return false;
                    }
                    true
                })
        });
    }

    pub(super) fn append_recovery(
        &mut self,
        id: u64,
        ticket: &str,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if text.trim().is_empty() {
            return Err(label("workflow.recovery_empty").into());
        }
        if self.recovery_ticket(id) != Some(ticket) || self.composer_is_composing(window, cx) {
            return Err(label("workflow.recovery_stale").into());
        }
        let input = self.composer_input();
        let previous = input.read(cx).value();
        let separator = if previous.is_empty() { "" } else { "\n\n" };
        let total = previous.len() + separator.len() + text.len();
        if total > crate::commands::MAX_INPUT_BYTES {
            return Err(conduit::i18n::format(
                "workflow.recovery_oversize",
                &[(
                    "count",
                    (total - crate::commands::MAX_INPUT_BYTES).to_string(),
                )],
            ));
        }
        let draft = format!("{previous}{separator}{text}");
        self.session_mut(id).unwrap().handoff.pending_compaction = None;
        input.update(cx, |input, cx| {
            input.set_value(draft.clone(), window, cx);
            input.set_selected_range(draft.len()..draft.len(), cx);
        });
        self.drafts.insert(id, draft);
        self.persist();
        cx.notify();
        Ok(())
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use std::prelude::v1::test;
    #[gpui_kit::test]
    fn recovery_oversize_keeps_the_editor_open_for_retry(cx: &mut gpui_kit::TestAppContext) {
        let _locale = crate::test_support::scoped("en");
        let (host, cx, _) = crate::app::queue::tests::fixture(cx, "recovery-retry");
        cx.simulate_resize(gpui_kit::size(px(850.), px(500.)));
        cx.update(|window, cx| {
            host.update(cx, |app, cx| {
                app.startup = None;
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                let session = app.session_mut(1).unwrap();
                session.handoff.pending_compaction = Some("ticket".into());
                session.handoff.notes = "Keep this decision".into();
                app.input.update(cx, |input, cx| {
                    input.set_value("x".repeat(crate::commands::MAX_INPUT_BYTES), window, cx)
                });
                app.preview_recovery(1, "ticket".into(), window, cx);
            });
        });
        for retry in [false, true] {
            cx.run_until_parked();
            let point = cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                let _ = window.draw(cx);
                gpui_kit::base::test_support::find(window, &[], &"ok".into())
                    .unwrap()
                    .bounds()
                    .center()
            });
            cx.simulate_mouse_down(point, gpui_kit::MouseButton::Left, Default::default());
            cx.simulate_mouse_up(point, gpui_kit::MouseButton::Left, Default::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
                let app = host.read(cx);
                let input = app.input.clone();
                assert_eq!(window.has_active_dialog(cx), !retry);
                if retry {
                    assert!(input.read(cx).value().contains("Keep this decision"));
                } else {
                    assert_eq!(
                        input.read(cx).value().len(),
                        crate::commands::MAX_INPUT_BYTES
                    );
                    input.update(cx, |input, cx| input.set_value("short", window, cx));
                }
            });
            if !retry {
                assert!(cx.debug_bounds("recovery-error").is_some());
            }
        }
    }
}
