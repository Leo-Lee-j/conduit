//! Prepare immutable review evidence without blocking or replacing a live draft.
use super::*;
use crate::review::{
    ai::Review,
    evidence::{Evidence, PreparedCheck},
    follow_up::{Brief, FollowUp},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Ticket {
    review: Review,
    evidence: Evidence,
    provider: Provider,
    prompt: String,
    routing: String,
}

impl Ticket {
    pub(super) fn new(
        app: &ConduitApp,
        review: Review,
        evidence: Evidence,
        provider: Provider,
        prompt: &str,
        cx: &App,
    ) -> Result<Self, String> {
        let routing = routing(app, &review.target.workspace, provider, cx)
            .ok_or_else(|| label("review.cannot_attach").to_owned())?;
        Ok(Self {
            review,
            evidence,
            provider,
            prompt: prompt.into(),
            routing,
        })
    }

    fn current(&self, app: &ConduitApp, cx: &App) -> bool {
        if routing(app, &self.review.target.workspace, self.provider, cx).as_ref()
            != Some(&self.routing)
        {
            return false;
        }
        if let Some(FollowUp::Verify(findings)) = &self.review.follow_up {
            let ids: Vec<_> = findings.iter().map(|f| f.id).collect();
            if !app
                .store
                .reviews
                .verification_targets(&self.review.target, &ids)
                .is_ok_and(|follow_up| {
                    Some(follow_up.fingerprint())
                        == self.review.follow_up.as_ref().map(|f| f.fingerprint())
                })
            {
                return false;
            }
        }
        app.capture_review_evidence(
            &self.review,
            self.evidence.binding.query.clone(),
            self.evidence.binding.captured_at,
        )
        .is_ok_and(|(evidence, _)| evidence.fingerprint == self.evidence.fingerprint)
    }

    fn finish(
        mut self,
        app: &mut ConduitApp,
        check: PreparedCheck,
        window: &mut Window,
        cx: &mut Context<ConduitApp>,
    ) -> Result<(), String> {
        if !self.current(app, cx) {
            return Err(label("review.preparation_changed").into());
        }
        self.review.check = review::evidence::Check {
            result: Some(check.observed.patch.clone()),
            worktree: check.observed.worktree.clone(),
            checked_at: check.checked_at,
            ..Default::default()
        };
        let (evidence, context) = self
            .evidence
            .with_prepared_check(check, &app.store.workflow.tasks)?;
        self.review.evidence = Some(Arc::new(evidence));
        self.review.brief = Some(Brief::new(format!("{}\n\n{context}", self.prompt)));
        app.save_structured_review(self.review, self.provider, window, cx)
    }
}

fn selection(value: crate::app::state::ComposerSelection) -> serde_json::Value {
    serde_json::json!([
        value.engine,
        value.channel,
        value.model,
        value.effort,
        value.opencode
    ])
}

fn routing(app: &ConduitApp, workspace: &Path, provider: Provider, cx: &App) -> Option<String> {
    if !app.writable
        || app.closing
        || app.composer_save_pending()
        || !app.composer_is_main()
        || !app.store.cli.enabled(provider)
    {
        return None;
    }
    let index = app
        .store
        .workspaces
        .iter()
        .position(|w| w.path == workspace)?;
    let source = app.selected_session.and_then(|id| app.session(id));
    if source.is_some_and(|s| s.archived) {
        return None;
    }
    Some(review::fingerprint(
        &serde_json::json!({
            "workspace": app.selected_workspace_path(),
            "session": app.selected_session,
            "created_at": source.map(|s| s.created_at),
            "mode": app.design_ui.mode,
            "input": app.input.read(cx).value().as_ref(),
            "files": app.current_files().map(|f| &f.references),
            "composer": selection(app.composer_selection_for(&app.composer_binding())),
            "reviewer": selection(app.workspace_default_selection(index, provider)),
            "pending": app.pending_model_selection.clone().map(selection),
        })
        .to_string(),
    ))
}

pub(super) struct Preparation {
    host: WeakEntity<ConduitApp>,
    ticket: Option<Ticket>,
    cancelled: Arc<AtomicBool>,
    error: Option<String>,
    focus: Option<FocusHandle>,
    task: Task<()>,
    _subscription: Subscription,
    _input_subscription: Subscription,
}

pub(super) fn open(
    ticket: Ticket,
    host: Entity<ConduitApp>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<Preparation> {
    let input = host.read(cx).input.clone();
    let view = cx.new(|cx: &mut Context<Preparation>| Preparation {
        host: host.downgrade(),
        ticket: Some(ticket),
        cancelled: Arc::new(AtomicBool::new(false)),
        error: None,
        focus: None,
        task: Task::ready(()),
        _subscription: cx.observe(&host, |this, host, cx| {
            if this
                .ticket
                .as_ref()
                .is_some_and(|t| !t.current(host.read(cx), cx))
            {
                this.invalidate(cx);
            }
        }),
        _input_subscription: cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && this.host.upgrade().is_none_or(|host| {
                    this.ticket
                        .as_ref()
                        .is_some_and(|t| !t.current(host.read(cx), cx))
                })
            {
                this.invalidate(cx);
            }
        }),
    });
    view.update(cx, |this, cx| this.start(window, cx));
    let dialog_view = view.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        let view = &dialog_view;
        let body = view.clone();
        let cancelled = view.read(cx).cancelled.clone();
        dialog
            .title(label("review.preparing_draft"))
            .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(520.)))
            .on_close(move |_, _, _| cancelled.store(true, Ordering::Relaxed))
            .content(move |content, _, _| content.child(body.clone()))
    });
    let focus = window.focused(cx);
    view.update(cx, |this, _| this.focus = focus);
    view
}

impl Preparation {
    fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.error = Some(label("review.preparation_changed").into());
        cx.notify();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let Some(ticket) = &self.ticket else {
            return;
        };
        if !ticket.current(host.read(cx), cx) {
            self.invalidate(cx);
            return;
        }
        let binding = ticket.evidence.binding.clone();
        let cancelled = self.cancelled.clone();
        self.task = cx.spawn_in(window, async move |this, cx| {
            let check = cx
                .background_executor()
                .spawn(async move {
                    PreparedCheck {
                        observed: review::evidence::Checked::read(&binding, &cancelled),
                        checked_at: review::evidence::now(),
                    }
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| this.finish(check, window, cx));
        });
    }

    fn finish(&mut self, check: PreparedCheck, window: &mut Window, cx: &mut Context<Self>) {
        if self.cancelled.load(Ordering::Relaxed) {
            return;
        }
        // Another dialog or navigation can take ownership of the window while
        // this read is pending. Never close that surface or switch its session.
        if self
            .focus
            .as_ref()
            .is_none_or(|focus| !focus.contains_focused(window, cx))
        {
            self.invalidate(cx);
            return;
        }
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let Some(ticket) = self.ticket.take() else {
            return;
        };
        match host.update(cx, |app, cx| ticket.finish(app, check, window, cx)) {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}

impl Drop for Preparation {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Render for Preparation {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(
                self.error
                    .clone()
                    .unwrap_or_else(|| label("review.preparing_hint").into()),
            )
            .child(
                Button::new("review-preparation-cancel")
                    .label(label(if self.error.is_some() {
                        "search.key_close"
                    } else {
                        "catalog.cancel"
                    }))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.cancelled.store(true, Ordering::Relaxed);
                        window.close_dialog(cx);
                    })),
            )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
