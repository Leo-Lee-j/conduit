//! Bind structured findings to an explicitly prepared review and its immutable patch.
use super::*;
use crate::review::ai::{Rejection, Review};
use crate::review::evidence::{CodeQuery, Evidence, Freshness};
use crate::review::follow_up::{Brief, Reviewer};

impl ConduitApp {
    pub(in crate::app) fn prepare_structured_review(
        &mut self,
        mut review: Review,
        provider: Provider,
        prompt: &str,
        query: Option<CodeQuery>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.writable || self.closing || self.composer_save_pending() {
            return Err(label("review.cannot_attach").into());
        }
        self.store.reviews.can_capture_ai(review.patch.len())?;
        let (evidence, context) =
            self.capture_review_evidence(&review, query, review::evidence::now())?;
        if evidence.binding.query.is_some()
            || evidence
                .binding
                .controlled
                .as_ref()
                .is_some_and(|runs| !runs.records.is_empty())
        {
            let ticket =
                super::preparation::Ticket::new(self, review, evidence, provider, prompt, cx)?;
            // Callers first close their diff/inbox dialog. Preparation owns a
            // separate cancellable view and never exposes a half-built draft.
            let host = cx.weak_entity();
            window.defer(cx, move |window, cx| {
                if let Some(host) = host.upgrade() {
                    super::preparation::open(ticket, host, window, cx);
                }
            });
            return Ok(());
        }
        review.evidence = Some(Arc::new(evidence));
        review.brief = Some(Brief::new(format!("{prompt}\n\n{context}")));
        self.save_structured_review(review, provider, window, cx)
    }

    pub(super) fn capture_review_evidence(
        &self,
        review: &Review,
        query: Option<CodeQuery>,
        captured_at: u64,
    ) -> Result<(Evidence, String), String> {
        let source = self
            .store
            .workspaces
            .iter()
            .find(|w| w.path == review.target.workspace)
            .and_then(|w| {
                w.sessions
                    .iter()
                    .find(|s| Some(s.id) == self.selected_session && !s.archived)
            });
        Evidence::capture(
            review.target.clone(),
            review.fingerprint.clone(),
            source,
            &self.store.workflow.tasks,
            query,
            captured_at,
            &self.store.reviews.verifications,
        )
    }

    pub(super) fn save_structured_review(
        &mut self,
        mut review: Review,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let brief = review
            .brief
            .as_ref()
            .filter(|b| b.valid())
            .ok_or_else(|| label("review.cross_unavailable").to_owned())?;
        let prompt = format!("{}\n\n{}", brief.text, review.instructions());
        if prompt.len() > review::MAX_FEEDBACK_BYTES {
            return Err(label("review.evidence_limit").into());
        }
        self.store.reviews.can_capture_ai(review.storage_bytes())?;
        review.request_fingerprint = Some(review::fingerprint(&prompt));
        self.append_review_draft(
            &review.target.workspace,
            None,
            Some(provider),
            &prompt,
            window,
            cx,
        )?;
        let session = self
            .session(self.selected_session.expect("review draft has a session"))
            .expect("review draft session exists");
        review.session = session.id;
        review.session_created_at = session.created_at;
        review.reviewer = Some(Reviewer {
            provider: session.provider,
            model: session.model.clone(),
        });
        let key = review.key.clone();
        let checked = review.check.checked_at > 0;
        self.store.reviews.ai.push(review);
        self.persist();
        if !checked {
            self.recheck_review_evidence(&key, cx);
        }
        cx.notify();
        Ok(())
    }

    pub(in crate::app) fn finish_ai_review(
        &mut self,
        id: u64,
        prefix: &str,
        incomplete: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.writable {
            return;
        }
        let Some((workspace, session)) = self.session_control.locate(&self.store.workspaces, id)
        else {
            return;
        };
        let workspace = &self.store.workspaces[workspace];
        let session = &workspace.sessions[session];
        let Some(request) = self.store.reviews.ai.iter().find(|request| {
            request.session == id
                && request.session_created_at == session.created_at
                && request.target.workspace == workspace.path
                && !request.state.complete()
                && (request.request_fingerprint.is_some()
                    || session
                        .messages
                        .iter()
                        .find(|m| m.kind == ItemKind::User)
                        .is_some_and(|m| m.text.contains(&request.key)))
        }) else {
            return;
        };
        let key = request.key.clone();
        let reviewer = Reviewer {
            provider: session.provider,
            model: session.model.clone(),
        };
        let turn_prefix = format!("{prefix}-");
        let reply = session
            .messages
            .iter()
            .rev()
            .find(|m| m.kind == ItemKind::Assistant && m.key.starts_with(&turn_prefix));
        let message = reply.map(|m| m.key.clone());
        let text = if incomplete {
            Err(Rejection::Incomplete)
        } else if request
            .request_fingerprint
            .as_ref()
            .is_some_and(|expected| {
                session
                    .messages
                    .iter()
                    .find(|m| m.kind == ItemKind::User)
                    .is_none_or(|m| &review::fingerprint(&m.text) != expected)
            })
        {
            Err(Rejection::RequestChanged)
        } else {
            reply.map(|m| m.text.as_str()).ok_or(Rejection::NoReply)
        };
        // This records the session configuration, not a service-reported model identity.
        if let Some(request) = self.store.reviews.ai.iter_mut().find(|r| r.key == key) {
            request.reviewer = Some(reviewer);
        }
        let Some(status) = self.store.reviews.accept_ai(&key, message, text) else {
            return;
        };
        if let Some(target) = self.session_notice_target(id) {
            self.notify_user(
                Notice::new(
                    NoticeSource::Session,
                    NoticeLevel::Info,
                    label("review.ai_reports"),
                    status,
                )
                .target(target)
                .key(format!("review/{key}/{prefix}"), "review")
                .presentation(NoticePresentation::Toast),
                cx,
            );
        }
        self.persist();
        self.recheck_review_evidence(&key, cx);
        cx.notify();
    }

    pub(super) fn review_evidence_label(
        &self,
        evidence: Option<&Evidence>,
        report: Option<&Review>,
        preview: Option<&str>,
    ) -> String {
        let Some(evidence) = evidence else {
            return Freshness::Legacy.label();
        };
        let source = evidence.binding.source.as_ref().and_then(|source| {
            self.store
                .workspaces
                .iter()
                .find(|w| w.path == evidence.binding.target.workspace)
                .and_then(|w| w.sessions.iter().find(|s| s.id == source.session))
        });
        let context = evidence.context_status(source, &self.store.workflow.tasks);
        let check = report
            .filter(|r| {
                r.evidence
                    .as_ref()
                    .is_some_and(|e| e.fingerprint == evidence.fingerprint)
            })
            .map(|r| &r.check);
        let digest = preview.or_else(|| {
            check
                .and_then(|c| c.result.as_ref())
                .and_then(|r| r.as_ref().ok())
                .map(String::as_str)
        });
        let code = match digest {
            Some(digest) if digest == evidence.binding.patch => Freshness::Matches,
            Some(_) => Freshness::CodeChanged,
            _ => Freshness::CodeUnknown,
        };
        let status = match (context, code) {
            (
                Freshness::SourceChanged
                | Freshness::RequirementsChanged
                | Freshness::CommandsChanged,
                _,
            ) => context,
            (_, Freshness::CodeChanged) => code,
            (Freshness::SourceUnknown, _) => context,
            _ => code,
        };
        let mut text = if status == Freshness::Matches && preview.is_some() {
            conduit::i18n::text("review.evidence_preview_matches")
        } else {
            status.label()
        };
        if let Some(runs) = &evidence.binding.controlled {
            let current = check
                .and_then(|c| c.worktree.as_ref())
                .and_then(|r| r.as_ref().ok());
            for run in &runs.records {
                text.push_str(&format!(
                    "\n{} · {} · {} · {}",
                    run.record.name,
                    run.record
                        .result
                        .as_ref()
                        .map(|r| r.outcome.label())
                        .unwrap_or_else(|| label("review.controlled_pending").to_owned()),
                    run.applicability(current).label(),
                    run.requirements_status(&evidence.binding).label(),
                ));
            }
        }
        if let Some(check) = check.filter(|c| {
            c.checked_at > 0 && (preview.is_none() || evidence.binding.controlled.is_some())
        }) {
            text.push_str(&conduit::i18n::format(
                "review.evidence_checked_at",
                &[(
                    "time",
                    chrono::DateTime::from_timestamp(check.checked_at as i64, 0)
                        .map(|time| time.format("%Y-%m-%d %H:%M:%S UTC").to_string())
                        .unwrap_or_default(),
                )],
            ));
        }
        if let Some(prepared) = evidence.prepared_summary() {
            text.push('\n');
            text.push_str(&prepared);
        }
        text
    }

    pub(super) fn recheck_review_evidence(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(review) = self.store.reviews.ai.iter_mut().find(|r| r.key == key) else {
            return;
        };
        let Some(evidence) = review
            .evidence
            .as_ref()
            .filter(|e| e.valid(&review.target, &review.fingerprint))
        else {
            return;
        };
        let query = evidence.binding.query.clone();
        let check_worktree = evidence
            .binding
            .controlled
            .as_ref()
            .is_some_and(|runs| !runs.records.is_empty());
        if query.is_none() && !check_worktree {
            return;
        }
        if review.check.running {
            return;
        }
        // Reloading/removing a report must not reuse an in-flight callback's ticket.
        static NEXT_CHECK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        review.check.generation = NEXT_CHECK.fetch_add(1, Ordering::Relaxed);
        review.check.running = true;
        review.check.result = None;
        review.check.worktree = None;
        review.check.checked_at = 0;
        let generation = review.check.generation;
        let identity = evidence.fingerprint.clone();
        let binding = evidence.binding.clone();
        let key = key.to_owned();
        cx.spawn(async move |this, cx| {
            let (result, checked_at) = cx
                .background_executor()
                .spawn(async move {
                    let result = review::evidence::Checked::read(&binding, &AtomicBool::new(false));
                    (result, review::evidence::now())
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app
                    .store
                    .reviews
                    .finish_evidence_check(&key, &identity, generation, result, checked_at)
                {
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn open_ai_review_session(
        &mut self,
        workspace: &Path,
        id: u64,
        created_at: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let index = self
            .store
            .workspaces
            .iter()
            .position(|w| {
                w.path == workspace
                    && w.sessions
                        .iter()
                        .any(|s| s.id == id && s.created_at == created_at && !s.archived)
            })
            .ok_or_else(|| label("review.target_missing").to_owned())?;
        self.switch(index, Some(id), window, cx);
        if self.selected_session != Some(id) || self.selected_workspace != Some(index) {
            return Err(label("review.cannot_attach").into());
        }
        Ok(())
    }
}
