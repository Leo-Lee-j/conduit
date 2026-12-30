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
        window.open_alert_dialog(cx, move |dialog, _, _| {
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
                        .child(Textarea::new(&preview).h(px(220.))),
                )
                .ok_text(label("workflow.recovery_append"))
                .cancel_text(label("git_branches.cancel"))
                .on_ok(move |_, window, cx| {
                    let text = preview.read(cx).value();
                    let _ = host.update(cx, |app, cx| {
                        app.with_composer(binding.clone(), cx, |app, cx| {
                            if !app.append_recovery(id, &ticket, &text, window, cx) {
                                app.notify_composer_warning(label("workflow.recovery_stale"), cx);
                            }
                        });
                    });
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
    ) -> bool {
        if self.recovery_ticket(id) != Some(ticket)
            || text.trim().is_empty()
            || self.composer_is_composing(window, cx)
        {
            return false;
        }
        let input = self.composer_input();
        let previous = input.read(cx).value();
        let separator = if previous.is_empty() { "" } else { "\n\n" };
        if previous.len() + separator.len() + text.len() > crate::commands::MAX_INPUT_BYTES {
            return false;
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
        true
    }
}
