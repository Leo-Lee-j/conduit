//! Durable send barriers. The UI keeps drafts until the exact snapshot succeeds.
use super::*;
use crate::persistence::SaveReceipt;

#[cfg(all(test, feature = "ui-tests"))]
mod tests;

#[derive(Clone)]
pub(in crate::app) struct SentComposer {
    pub(in crate::app) preserve: bool,
    pub(in crate::app) preserve_attachments: bool,
    binding: composer::ComposerBinding,
    target: ComposerTarget,
    text: String,
    references: Vec<FileReference>,
}

pub(in crate::app) struct PendingTurn {
    pub(super) automatic_review: Option<String>,
    pub(super) receipt: SaveReceipt,
    // SaveReceipt is single-use; retain its acknowledgement while Git exits.
    pub(super) saved: bool,
    pub(in crate::app) git_error: Option<String>,
    #[cfg(feature = "remote")]
    pub(in crate::app) remote: Option<super::super::remote::RemoteSend>,
    pub(super) release: std::sync::mpsc::Sender<()>,
    pub(super) before: Option<SessionRecord>,
    pub(super) gemini_retry: Option<GeminiRetry>,
    pub(in crate::app) composer: Option<SentComposer>,
    pub(in crate::app) child_composer: Option<super::super::subagents::navigation::SentChild>,
    pub(in crate::app) queued: Option<queue::QueuedMessage>,
    pub(super) naming_snippet: Option<String>,
    pub(super) selection: Option<ComposerSelection>,
}

pub(in crate::app) struct PendingQueueSave {
    pub(in crate::app) receipt: SaveReceipt,
    pub(in crate::app) composer: Option<SentComposer>,
}

impl ConduitApp {
    pub(in crate::app) fn sent_composer(&self, cx: &Context<Self>) -> Option<SentComposer> {
        Some(SentComposer {
            preserve: false,
            preserve_attachments: false,
            binding: self.composer_binding(),
            target: self.composer_target()?,
            text: self.composer_input().read(cx).value().to_string(),
            references: self
                .current_files()
                .map(|files| files.references.clone())
                .unwrap_or_default(),
        })
    }

    pub(in crate::app) fn composer_save_pending(&self) -> bool {
        #[cfg(feature = "remote")]
        if self
            .composer_session()
            .is_some_and(|id| self.remote_permission_save_pending(id))
        {
            return true;
        }
        if self.design_save_pending() {
            return true;
        }
        let target = self.composer_target();
        let matches = |composer: &SentComposer| target.as_ref() == Some(&composer.target);
        self.session_control.runs.values().any(|run| {
            run.pending_save
                .as_ref()
                .and_then(|pending| pending.composer.as_ref())
                .is_some_and(matches)
        }) || self
            .session_control
            .queue_saves
            .values()
            .any(|pending| pending.composer.as_ref().is_some_and(matches))
    }

    pub(in crate::app) fn pending_new_session(&self, id: u64) -> bool {
        if self.design_pending_session(id) {
            return true;
        }
        self.session_control
            .runs
            .get(&id)
            .and_then(|run| run.pending_save.as_ref())
            .is_some_and(|pending| pending.before.is_none())
    }

    pub(in crate::app) fn session_draft_save_pending(&self, id: u64) -> bool {
        self.session_control.runs.values().any(|run| {
            run.pending_save
                .as_ref()
                .and_then(|pending| pending.composer.as_ref())
                .is_some_and(|sent| sent.target.session == Some(id))
        })
    }

    pub(in crate::app) fn clear_saved_composer(
        &mut self,
        sent: &SentComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let binding = self.live_composer_for_target(&sent.target);
        // Edits and navigation during a slow save belong to the user. Never
        // clear another draft, or new text/attachments entered while waiting.
        let text_matches = if let Some(binding) = &binding {
            binding.input.read(cx).value().as_ref() == sent.text
        } else if let Some(id) = sent.target.session {
            self.drafts.get(&id) == Some(&sent.text)
        } else {
            self.workspace_drafts.get(&sent.target.workspace) == Some(&sent.text)
        };
        let files_match = self
            .composer_files
            .get(&sent.target)
            .map(|files| files.references.as_slice())
            .unwrap_or_default()
            == sent.references;
        if !text_matches || !files_match {
            return false;
        }
        if sent.preserve {
            return true;
        }
        if let Some(binding) = binding {
            self.with_composer(binding, cx, |this, cx| {
                this.composer_input()
                    .update(cx, |input, cx| input.set_value("", window, cx));
                this.prompt_history = None;
            });
        }
        if !sent.preserve_attachments {
            self.composer_files.remove(&sent.target);
        }
        if let Some(id) = sent.target.session {
            self.drafts.remove(&id);
        } else {
            self.workspace_drafts.remove(&sent.target.workspace);
        }
        true
    }

    pub(in crate::app) fn restore_command_draft(
        &mut self,
        id: u64,
        sent: &SentComposer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(binding) = self.live_composer_for_target(&sent.target)
            && binding.input.read(cx).value().is_empty()
            && self
                .composer_files
                .get(&sent.target)
                .is_none_or(|files| files.references.is_empty())
        {
            binding.input.update(cx, |input, cx| {
                input.set_value(sent.text.clone(), window, cx)
            });
        } else if self.live_composer_for_target(&sent.target).is_none()
            && self.drafts.get(&id).is_none_or(String::is_empty)
        {
            self.drafts.insert(id, sent.text.clone());
        }
    }

    pub(super) fn restore_unsent_turn(&mut self, id: u64, before: Option<SessionRecord>) {
        if let Some(before) = before {
            if let Some(session) = self.session_mut(id) {
                session.messages = before.messages;
                session.title = before.title;
                session.interrupted = before.interrupted;
            }
        } else {
            for workspace in &mut self.store.workspaces {
                workspace.sessions.retain(|session| session.id != id);
            }
            self.open_tabs.retain(|tab| *tab != DocumentTab::Chat(id));
            if self.selected_session == Some(id) {
                self.selected_session = None;
            }
        }
        self.session_control.changed(id);
        self.dirty = true;
    }

    pub(in crate::app) fn poll_pending_sends(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let git_scope = self
            .git
            .operation
            .as_ref()
            .map(|operation| git::repository_scope(&operation.worktree));
        let mut waiting_changed = false;
        let ready: Vec<_> = self
            .session_control
            .runs
            .iter_mut()
            .filter_map(|(&id, run)| {
                let pending = run.pending_save.as_mut()?;
                if self.closing || !self.writable || run.runtime.is_cancelled() {
                    return Some((
                        id,
                        Err(conduit::i18n::text(
                            "runtime.saves.send_cancelled_the_message_was_not_sent",
                        )),
                    ));
                }
                if let Some(error) = pending.git_error.take() {
                    return Some((id, Err(error)));
                }
                if !pending.saved {
                    match pending.receipt.poll()? {
                        Ok(()) => pending.saved = true,
                        Err(error) => return Some((id, Err(error))),
                    }
                }
                if git_scope
                    .as_ref()
                    .is_some_and(|scope| *scope == git::repository_scope(&run.worktree))
                {
                    let status = conduit::i18n::text_static("runtime.waiting_for_background_git");
                    if run.status != status {
                        run.status = status.into();
                        run.activity = run.status.clone();
                        waiting_changed = true;
                    }
                    return None;
                }
                Some((id, Ok(())))
            })
            .collect();
        if waiting_changed {
            cx.notify();
        }
        for (id, result) in ready {
            let mut pending = self
                .session_control
                .runs
                .get_mut(&id)
                .unwrap()
                .pending_save
                .take()
                .unwrap();
            let result = result.and_then(|()| {
                self.check_brainstorm_handoff(id)?;
                if let Some((provider, path)) = self
                    .session_control
                    .runs
                    .get(&id)
                    .and_then(|run| run.command_executable.clone())
                {
                    self.remember_command_executable(provider, &path)?;
                }
                if let Some(run) = self.session_control.runs.get(&id)
                    && let crate::commands::RequestIntent::Command(call) = &run.intent
                    && self.session_command_context(id).as_ref() != Some(call.context())
                {
                    return Err(conduit::i18n::text("commands.stale"));
                }
                if let Some(run) = self.session_control.runs.get(&id)
                    && let crate::commands::RequestIntent::Fork(request) = &run.intent
                {
                    let session = self
                        .session(id)
                        .ok_or_else(|| conduit::i18n::text("branching.changed"))?;
                    if crate::branching::request(session).as_ref() != Ok(request)
                        || run.command_ticket.as_ref().map(|ticket| &ticket.context)
                            != self.session_command_context(id).as_ref()
                    {
                        return Err(conduit::i18n::text("branching.changed"));
                    }
                }
                if let Some(reason) = self.child_resume_blocked(id) {
                    return Err(reason);
                }
                if let Some(key) = &pending.automatic_review {
                    self.check_automatic_review(id, key)?;
                }
                pending.release.send(()).map_err(|_| {
                    conduit::i18n::text_static(
                        "runtime.saves.cli_wait_thread_exited_the_message_was",
                    )
                    .to_owned()
                })?;
                if let Some(run) = self.session_control.runs.get_mut(&id)
                    && matches!(run.intent, crate::commands::RequestIntent::Message)
                {
                    run.api_request_started = Some(std::time::Instant::now());
                }
                Ok(())
            });
            #[cfg(feature = "remote")]
            let remote = pending.remote.take();
            #[cfg(feature = "remote")]
            let withdrawn = self.closing
                || self
                    .session_control
                    .runs
                    .get(&id)
                    .is_some_and(|run| run.runtime.is_cancelled());
            match result {
                Ok(()) => {
                    #[cfg(feature = "remote")]
                    if let Some(remote) = remote {
                        remote.complete(id);
                    }
                    if let Some(sent) = &pending.child_composer {
                        self.clear_child_draft(sent, window, cx);
                    }
                    self.session_control.unread_completed.remove(&id);
                    let composer_cleared = pending
                        .composer
                        .as_ref()
                        .is_some_and(|sent| self.clear_saved_composer(sent, window, cx));
                    if let Some(selection) = pending.selection.take() {
                        let reference = pending
                            .composer
                            .as_ref()
                            .is_some_and(|sent| sent.binding.pane == files::Pane::Reference);
                        if reference
                            && composer_cleared
                            && let Some(sent) = pending.composer.as_ref()
                            && self.composer_binding_live(&sent.binding)
                            && self.reference_chat() == sent.target.session
                            && self.composer_provider_for(&sent.binding) == selection.engine
                            && {
                                let choice = self.composer_selection_for(&sent.binding);
                                choice.channel == selection.channel
                                    && choice.model == selection.model
                                    && choice.effort == selection.effort
                                    && choice.opencode.variant == selection.opencode.variant
                                    && choice.opencode.options == selection.opencode.options
                            }
                        {
                            // Creation follows the sending pane. In particular this must
                            // never select the new session in the main conversation.
                            if sent.preserve {
                                sent.binding
                                    .input
                                    .update(cx, |input, cx| input.set_value("", window, cx));
                                self.drafts.insert(id, sent.text.clone());
                                if let Some(files) = self.composer_files.remove(&sent.target) {
                                    self.composer_files.insert(
                                        ComposerTarget {
                                            workspace: sent.target.workspace.clone(),
                                            session: Some(id),
                                        },
                                        files,
                                    );
                                }
                                if let Some(old) = sent.target.session {
                                    self.drafts.remove(&old);
                                }
                            }
                            self.show_chat_beside(id, window, cx);
                        }
                        let current = composer_cleared
                            && !reference
                            && !self.viewing_subagent()
                            && pending.composer.as_ref().is_some_and(|sent| {
                                self.composer_target().as_ref() == Some(&sent.target)
                                    && (sent.preserve || self.input.read(cx).value().is_empty())
                                    && self.new_session_provider == selection.engine
                                    && self.active_file.is_none()
                                    && self.active_diff.is_none()
                                    && self.pending_model_selection.as_ref().is_none_or(|choice| {
                                        choice.engine == selection.engine
                                            && choice.channel == selection.channel
                                            && choice.model == selection.model
                                            && choice.effort == selection.effort
                                            && choice.opencode.variant == selection.opencode.variant
                                            && choice.opencode.options == selection.opencode.options
                                    })
                            });
                        if current
                            && let Some(index) =
                                self.store.workspaces.iter().position(|workspace| {
                                    workspace.sessions.iter().any(|session| session.id == id)
                                })
                        {
                            if let Some(sent) =
                                pending.composer.as_ref().filter(|sent| sent.preserve)
                            {
                                if let Some(files) = self.composer_files.remove(&sent.target) {
                                    self.composer_files.insert(
                                        ComposerTarget {
                                            workspace: sent.target.workspace.clone(),
                                            session: Some(id),
                                        },
                                        files,
                                    );
                                }
                                if let Some(old) = sent.target.session {
                                    self.drafts.remove(&old);
                                } else {
                                    self.workspace_drafts.remove(&sent.target.workspace);
                                }
                            }
                            self.select_created_session(index, id, selection.engine);
                            self.scroll_to_end();
                        }
                    }
                    if let Some(run) = self.session_control.runs.get_mut(&id) {
                        run.status =
                            conduit::i18n::text_static("runtime.saves.connecting_to_cli").into();
                        run.activity =
                            conduit::i18n::text_static("runtime.saves.starting_cli").into();
                    }
                    if let Some(snippet) = pending.naming_snippet {
                        self.start_session_naming(id, &snippet, cx);
                    }
                }
                Err(error) => {
                    let fork = self.session_control.runs.get(&id).is_some_and(|run| {
                        matches!(run.intent, crate::commands::RequestIntent::Fork(_))
                    });
                    if let Some(ticket) = self
                        .session_control
                        .runs
                        .get(&id)
                        .and_then(|run| run.command_ticket.as_ref())
                    {
                        self.chat_commands.catalog.finish(ticket);
                    }
                    let target = if pending.before.is_some() {
                        self.session_notice_target(id)
                    } else {
                        // A failed provisional session will be removed. Point to
                        // the source draft when it belongs to an existing chat.
                        pending
                            .composer
                            .as_ref()
                            .and_then(|sent| sent.target.session)
                            .and_then(|source| self.session_notice_target(source))
                    };
                    if let Some(run) = self.session_control.runs.remove(&id) {
                        self.defer_background_git(&run.worktree);
                    }
                    // Only undo the setting changed by this retry. Preserve later
                    // user edits and all unrelated session settings.
                    if let Some(action) = pending.gemini_retry
                        && let Some(before) = &pending.before
                        && let Some(session) = self.session_mut(id)
                    {
                        match action {
                            GeminiRetry::WorkspaceWrite
                                if session.permission == PermissionLevel::WorkspaceWrite =>
                            {
                                session.permission = before.permission;
                            }
                            GeminiRetry::NewSession if session.native_id.is_none() => {
                                session.native_id = before.native_id.clone();
                            }
                            _ => {}
                        }
                    }
                    if pending.automatic_review.is_some() {
                        self.finish_ai_review(id, "", true, cx);
                    }
                    self.restore_unsent_turn(id, pending.before);
                    #[cfg(feature = "remote")]
                    if let Some(remote) = remote {
                        remote.fail(withdrawn);
                    }
                    if let Some(mut queued) = pending.queued {
                        queued.paused = Some(error.clone());
                        self.queued_messages.insert(id, queued);
                    }
                    self.persist();
                    if self.closing {
                        // Stay open so the original unsent composer can be recovered.
                        self.closing = false;
                    }
                    let mut notice = Notice::new(
                        NoticeSource::Session,
                        NoticeLevel::Error,
                        conduit::i18n::text_static(if fork {
                            "branching.failed"
                        } else {
                            "runtime.saves.message_not_sent"
                        }),
                        if fork {
                            error.to_string()
                        } else {
                            conduit::i18n::format(
                                "runtime.saves.your_draft_has_been_preserved",
                                &[("error", error.to_string())],
                            )
                        },
                    );
                    if let Some(target) = target {
                        notice = notice.target(target);
                    }
                    self.notify_user(notice, cx);
                }
            }
            self.scroll.remeasure();
            cx.notify();
        }
        let ready: Vec<_> = self
            .session_control
            .queue_saves
            .iter()
            .filter_map(|(&id, pending)| pending.receipt.poll().map(|result| (id, result)))
            .collect();
        for (id, result) in ready {
            let pending = self.session_control.queue_saves.remove(&id).unwrap();
            match result {
                Ok(()) => {
                    if let Some(sent) = &pending.composer {
                        self.clear_saved_composer(sent, window, cx);
                    }
                    if !self.session_busy(id) {
                        self.dispatch_queued_message(id, cx);
                    }
                }
                Err(error) => {
                    self.queued_messages.remove(&id);
                    self.dirty = true;
                    self.persist();
                    self.closing = false;
                    let mut notice = Notice::new(
                        NoticeSource::Session,
                        NoticeLevel::Error,
                        conduit::i18n::text_static("queue.message_not_queued"),
                        conduit::i18n::format(
                            "queue.save_failed_your_draft_has_been_preserved",
                            &[("error", error.to_string())],
                        ),
                    );
                    if let Some(target) = self.session_notice_target(id) {
                        notice = notice.target(target);
                    }
                    self.notify_user(notice, cx);
                }
            }
            cx.notify();
        }
    }
}
