//! Chat submission, stream polling, cancellation, and approvals.

use super::*;

pub(super) mod saves;
pub(super) use saves::{PendingQueueSave, PendingTurn};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GeminiRetry {
    WorkspaceWrite,
    NewSession,
}

impl GeminiRetry {
    pub(super) fn for_error(session: &SessionRecord, index: usize) -> Option<Self> {
        let item = session.messages.get(index)?;
        if session.provider != Provider::Gemini || item.kind != ItemKind::Error {
            return None;
        }
        let error = conduit::i18n::retained(if item.detail.is_empty() {
            &item.text
        } else {
            &item.detail
        });
        if error == conduit::i18n::text_static("gemini.untrusted_folder") {
            return Some(Self::WorkspaceWrite);
        }
        // Older versions saved an ID before the first prompt. The generic error
        // alone cannot prove history is absent, so offer an explicit alternative.
        if session.native_id.is_some()
            && index == 1
            && session.messages.len() == 2
            && session.messages[0].kind == ItemKind::User
            && session.messages[0].key == "turn-0-user"
            && ["gemini.request_failed", "gemini.resume_failed"]
                .into_iter()
                .any(|key| error == conduit::i18n::text_static(key))
        {
            return Some(Self::NewSession);
        }
        None
    }

    pub(super) fn label(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::WorkspaceWrite => "gemini.retry_workspace",
            Self::NewSession => "gemini.retry_new",
        })
    }
}

/// Only the latest failed exchange can reuse its original prompt.
pub(super) fn error_retry_prompt(session: &SessionRecord, index: usize) -> Option<&str> {
    if session.messages.get(index)?.kind != ItemKind::Error
        || session.messages[index + 1..]
            .iter()
            .any(|item| matches!(item.kind, ItemKind::User | ItemKind::Assistant))
    {
        return None;
    }
    session.messages[..index]
        .iter()
        .rev()
        .take_while(|item| !item.key.ends_with("-command"))
        .find(|item| item.kind == ItemKind::User)
        .map(|item| item.text.as_str())
}

/// Remove error cards after the last visible reply, retaining their positions
/// so a rejected send can restore the original transcript.
pub(super) fn clear_retry_errors(session: &mut SessionRecord) -> Vec<(usize, ChatItem)> {
    let start = session
        .messages
        .iter()
        .rposition(|item| item.kind == ItemKind::Assistant && !item.text.trim().is_empty())
        .map_or(0, |index| index + 1);
    let mut removed = Vec::new();
    let mut index = 0;
    session.messages.retain(|item| {
        let keep = index < start || item.kind != ItemKind::Error;
        if !keep {
            removed.push((index, item.clone()));
        }
        index += 1;
        keep
    });
    removed
}

/// Clearing errors can reduce the message count below an existing turn number.
pub(super) fn next_turn_prefix(session: &SessionRecord) -> String {
    let mut turn = session.messages.len();
    loop {
        let prefix = format!("turn-{turn}");
        let key_prefix = format!("{prefix}-");
        if !session
            .messages
            .iter()
            .any(|item| item.key.starts_with(&key_prefix))
        {
            return prefix;
        }
        turn += 1;
    }
}

impl ConduitApp {
    pub(super) fn workspace_busy(&self, index: usize) -> bool {
        self.terminals
            .workspace_busy(&self.store.workspaces[index].path)
            || self.git.operation.as_ref().is_some_and(|operation| {
                git::repository_scope(&operation.worktree)
                    == git::repository_scope(&self.store.workspaces[index].path)
            })
            || self.store.workspaces[index].sessions.iter().any(|s| {
                self.session_control.runs.contains_key(&s.id)
                    || self.session_control.queue_saves.contains_key(&s.id)
            })
    }

    pub(super) fn repair_chat_images(
        &mut self,
        id: u64,
        index: usize,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        if self.closing
            || !self.writable
            || self.session_busy(id)
            || id >= crate::app::REMOTE_MIRROR_BASE
            || self.store.design.conversation_owner(id).is_some()
        {
            return;
        }
        let Some(session) = self.session(id) else {
            return;
        };
        if session.provider != Provider::Codex
            || session.archived
            || session.is_subagent
            || error_retry_prompt(session, index).is_none()
        {
            return;
        }
        let item = &session.messages[index];
        if item.key != key || crate::failure::recovered(&session.messages, index) {
            return;
        }
        let raw = if item.detail.trim().is_empty() {
            &item.text
        } else {
            &item.detail
        };
        let Some((limit, _)) = crate::failure::image_limit(raw) else {
            return;
        };
        let Some(native) = session.native_id.clone() else {
            return;
        };
        let Some((workspace, _)) = self.session_control.locate(&self.store.workspaces, id) else {
            return;
        };
        let cwd = self.store.workspaces[workspace].path.clone();
        let route = match self.session_route(id) {
            Ok(route) => route,
            Err(error) => {
                self.notify_composer_warning(error.to_string(), cx);
                return;
            }
        };
        self.repairing_images.insert(native.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let thread_id = native.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let home = crate::history::children::source(Provider::Codex, &route.env, &cwd)
                        .ok_or_else(|| anyhow::anyhow!("CODEX_HOME"))?;
                    let path = conduit::image_limit::find_rollout(&home, &thread_id)?;
                    conduit::image_limit::repair(&path, &thread_id, limit, true)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.repairing_images.remove(&native);
                let (level, message) = match result {
                    Ok(report) => match report.backup {
                        Some(path) => (
                            NoticeLevel::Success,
                            conduit::i18n::format(
                                "failure.image_done",
                                &[
                                    ("count", report.changes.len().to_string()),
                                    ("path", file_ref::display_path(&path)),
                                ],
                            ),
                        ),
                        None => (NoticeLevel::Info, conduit::i18n::text("failure.image_none")),
                    },
                    Err(error) => (
                        NoticeLevel::Error,
                        conduit::i18n::format(
                            "failure.image_failed",
                            &[("error", error.to_string())],
                        ),
                    ),
                };
                this.notify_feedback(
                    NoticeSource::Session,
                    level,
                    message,
                    this.session_notice_target(id),
                    cx,
                );
                cx.notify();
            });
        })
        .detach();
    }

    /// One turn per conversation, including aliases of the same native context.
    /// Other sessions may run even when they share the same working directory.
    pub(super) fn session_busy(&self, id: u64) -> bool {
        self.session_control.runs.contains_key(&id)
            || self.session(id).is_some_and(|target| {
                if target.provider == Provider::Codex
                    && target
                        .native_id
                        .as_ref()
                        .is_some_and(|native| self.repairing_images.contains(native))
                {
                    return true;
                }
                self.session_control.runs.keys().any(|running| {
                    self.session(*running).is_some_and(|session| {
                        session.provider == target.provider
                            && target.native_id.as_deref().is_some_and(|native| {
                                !native.is_empty() && session.native_id.as_deref() == Some(native)
                            })
                    })
                })
            })
    }

    /// Git refs are shared by linked worktrees, so Git writes coordinate with
    /// every CLI turn using this repository. Chat-to-chat concurrency is unchanged.
    pub(super) fn worktree_has_runs(&self, path: &Path) -> bool {
        if self.session_control.runs.is_empty() {
            return false;
        }
        let root = git::repository_scope(path);
        self.session_control
            .runs
            .values()
            .any(|run| git::repository_scope(&run.worktree) == root)
    }

    /// Resolve the destination before checking concurrency or changing drafts.
    pub(super) fn send_target(&self, append_user: bool) -> Option<u64> {
        self.composer_session().filter(|id| {
            !append_user
                || self
                    .session(*id)
                    .is_some_and(|session| session.provider == self.composer_provider())
        })
    }

    /// Shared by keyboard sends and the composer button.
    pub(super) fn send_blocked(&self, append_user: bool) -> Option<&'static str> {
        if self.composer_read_only() {
            return Some(conduit::i18n::text_static("subagents.read_only"));
        }
        if self
            .send_target(append_user)
            .is_some_and(|id| self.session_fork_pending(id))
        {
            return Some(conduit::i18n::text_static("branching.pending"));
        }
        if self.cli_installing() {
            return Some(conduit::i18n::text_static(
                "runtime.cli_update_in_progress_wait_for_it",
            ));
        }
        if self.composer_save_pending() {
            return Some(conduit::i18n::text_static(
                "queue.saving_message_please_wait_your_draft_will",
            ));
        }
        if self
            .send_target(append_user)
            .and_then(|id| self.session(id))
            .is_some_and(|session| !session.transcript.loaded)
        {
            return Some(conduit::i18n::text_static(
                "runtime.session_messages_have_not_loaded_wait_or",
            ));
        }
        if self
            .send_target(append_user)
            .is_some_and(|id| self.session_busy(id))
        {
            return Some(conduit::i18n::text_static(
                "runtime.a_task_is_already_running_in_this",
            ));
        }
        if self.composer_target().is_some_and(|target| {
            self.git_send_operation(&target.workspace)
                .is_some_and(|operation| !operation.incoming_fetch && !operation.automatic_stage)
        }) {
            return Some(conduit::i18n::text_static(
                "runtime.a_git_operation_is_running_in_this",
            ));
        }
        None
    }

    pub(super) fn send_message(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_prompt_for(self.composer_binding(), window, cx);
    }

    pub(super) fn send_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.design_ui.mode == design_mode::WorkMode::Design
            && self.composer_is_main()
            && self
                .store
                .design
                .selected_project
                .and_then(|id| self.store.design.project(id))
                .is_some_and(|project| project.design_session.is_none())
        {
            return;
        }
        if self.composer_read_only() {
            return;
        }
        if self.composer_is_composing(window, cx) {
            return;
        }
        if self.closing || !self.writable || self.composer_save_pending() {
            return;
        }
        if self.submit_chat_command(window, cx) {
            return;
        }
        self.send_ordinary_prompt(window, cx);
    }

    pub(super) fn send_ordinary_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer_read_only() {
            return;
        }
        if self
            .send_target(true)
            .is_some_and(|id| self.session_fork_pending(id))
        {
            self.notify_composer_warning(conduit::i18n::text("branching.pending"), cx);
            return;
        }
        let target = self.composer_target();
        let text = self.composer_input().read(cx).value().to_string();
        let references = self
            .current_files()
            .map(|files| files.references.as_slice())
            .unwrap_or_default();
        if let Some(target) = &target {
            let paths = references
                .iter()
                .map(|file| file.path.clone())
                .collect::<Vec<_>>();
            let (_, rejected) = file_ref::resolve(&paths, &target.workspace);
            if !rejected.is_empty() {
                self.composer_files
                    .entry(target.clone())
                    .or_default()
                    .feedback = Some(conduit::i18n::format(
                    "runtime.files_are_no_longer_available_remove_or",
                    &[("arg0", rejection_summary(&rejected).to_string())],
                ));
                cx.notify();
                return;
            }
        }
        let input = file_ref::turn_input(&text, references);
        if let Some(reason) = self.composer_send_blocked() {
            self.notify_composer_warning(reason, cx);
            return;
        }
        let accepted = if let Some(id) = self.send_target(true)
            && self.session_control.runs.contains_key(&id)
        {
            self.enqueue_message(id, text, references.to_vec(), cx)
        } else {
            self.send_input(input, true, window, cx)
        };
        let _ = accepted; // The durable barrier owns draft clearing on success.
    }

    /// Starts one engine turn. `append_user` is false when regenerating: the
    /// user message is already in the transcript and must not be duplicated.
    pub(super) fn send_text(
        &mut self,
        prompt: String,
        append_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.send_input(prompt.into(), append_user, window, cx)
    }

    pub(super) fn send_input(
        &mut self,
        input: crate::commands::TurnInput,
        append_user: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let prompt = &input.text;
        if self.closing || !self.writable {
            return false;
        }
        let Some(index) = self.composer_workspace() else {
            self.notify_composer_warning(
                conduit::i18n::text_static("composer.select_a_workspace_in_the_upper_left"),
                cx,
            );
            return false;
        };
        if let Some(reason) = self.send_blocked(append_user) {
            self.notify_composer_warning(reason, cx);
            return false;
        }
        if prompt.trim().is_empty() {
            return false;
        }
        if prompt.len() > 256 * 1024 {
            self.notify_composer_warning(
                conduit::i18n::text_static("runtime.each_message_may_be_no_larger_than"),
                cx,
            );
            return false;
        }
        // Resolve the target engine and validate the environment before creating
        // a session, so a failed send cannot leave an empty conversation behind.
        // A pending engine switch (composer engine differs from the selected
        // session's) retargets the message to a fresh session instead of
        // jumping to history. Regeneration always stays on its own session.
        if !append_user && self.composer_session().is_none() {
            return false;
        }
        let target = self.send_target(append_user);
        let mut composer = append_user.then(|| self.sent_composer(cx)).flatten();
        if matches!(input.intent, crate::commands::RequestIntent::Discover)
            && let Some(composer) = &mut composer
        {
            composer.preserve = true;
        }
        match self.start_turn(
            index,
            target,
            self.composer_provider(),
            input,
            append_user,
            cx,
        ) {
            Ok(id) => {
                if let Some(run) = self.session_control.runs.get_mut(&id)
                    && matches!(run.intent, crate::commands::RequestIntent::Command(_))
                {
                    run.command_draft = composer.clone();
                }
                if let Some(pending) = self
                    .session_control
                    .runs
                    .get_mut(&id)
                    .and_then(|run| run.pending_save.as_mut())
                {
                    pending.composer = composer;
                }
                self.composer_input()
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                if self.composer_is_main() {
                    self.scroll_to_end();
                }
                cx.notify();
                true
            }
            Err(error) => {
                let destination = target
                    .and_then(|id| self.session_notice_target(id))
                    .unwrap_or(NoticeTarget::Settings);
                self.notify_user(
                    Notice::new(
                        NoticeSource::Session,
                        NoticeLevel::Error,
                        conduit::i18n::text_static("runtime.unable_to_start_session"),
                        error,
                    )
                    .target(destination),
                    cx,
                );
                cx.notify();
                false
            }
        }
    }

    /// Explicit destination, with no composer, focus, selection or scroll side effects.
    pub(super) fn start_turn(
        &mut self,
        index: usize,
        target: Option<u64>,
        provider: Provider,
        input: impl Into<crate::commands::TurnInput>,
        append_user: bool,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        let crate::commands::TurnInput {
            text: prompt,
            images,
            intent,
        } = input.into();
        if let crate::commands::RequestIntent::Command(call) = &intent
            && self.command_context_for(index, target, provider).as_ref() != Some(call.context())
        {
            return Err(conduit::i18n::text("commands.stale"));
        }
        if self.closing || !self.writable {
            return Err(
                conduit::i18n::text_static("runtime.unable_to_send_a_message_right_now").into(),
            );
        }
        if let Some(reason) = target.and_then(|id| self.child_resume_blocked(id)) {
            return Err(reason);
        }
        if let Some(id) = target {
            self.check_brainstorm_handoff(id)?;
        }
        if self.media_saving()
            && target.is_some_and(|id| self.store.design.conversation_owner(id).is_some())
        {
            return Err(conduit::i18n::text("media.changed"));
        }
        #[cfg(feature = "remote")]
        if target.is_some_and(|id| self.remote_permission_save_pending(id)) {
            return Err(conduit::i18n::text("remote_desktop.permission_saving"));
        }
        if target.is_some_and(|id| self.session_busy(id)) {
            return Err(
                conduit::i18n::text_static("runtime.a_task_is_already_running_in_this").into(),
            );
        }
        if target
            .and_then(|id| self.session(id))
            .is_some_and(|session| !session.transcript.loaded)
        {
            if let Some(id) = target {
                self.request_transcript(id, cx);
            }
            return Err(conduit::i18n::text_static(
                "runtime.session_messages_have_not_loaded_wait_or",
            )
            .into());
        }
        let workspace = self
            .store
            .workspaces
            .get(index)
            .ok_or(conduit::i18n::text_static(
                "runtime.the_workspace_no_longer_exists",
            ))?
            .path
            .clone();
        let cwd = self.design_execution_directory(target, &workspace)?;
        if self
            .git_send_operation(&cwd)
            .is_some_and(|operation| !operation.incoming_fetch && !operation.automatic_stage)
        {
            return Err(
                conduit::i18n::text_static("runtime.a_git_operation_is_running_in_this").into(),
            );
        }
        if prompt.trim().is_empty() || prompt.len() > 256 * 1024 {
            return Err(conduit::i18n::text_static(
                "queue.messages_must_be_nonempty_and_no_larger",
            )
            .into());
        }
        let provider = if let Some(id) = target {
            let session = self.session(id).ok_or(conduit::i18n::text_static(
                "runtime.the_session_no_longer_exists",
            ))?;
            if session.archived {
                return Err(conduit::i18n::text("remote.restore_before_sending"));
            }
            if let crate::commands::RequestIntent::Fork(request) = &intent {
                if crate::branching::request(session).as_ref() != Ok(request) {
                    return Err(conduit::i18n::text("branching.changed"));
                }
            } else if crate::branching::pending(session) {
                return Err(conduit::i18n::text("branching.pending"));
            }
            if session.native_id.is_none()
                && !matches!(intent, crate::commands::RequestIntent::Fork(_))
                && session
                    .messages
                    .iter()
                    .any(|m| m.kind == ItemKind::Assistant)
            {
                return Err(conduit::i18n::text_static(
                    "runtime.this_session_has_no_reliable_cli_session",
                )
                .into());
            }
            session.provider
        } else {
            provider
        };
        if self.cli_installing() {
            return Err(
                conduit::i18n::text_static("runtime.cli_update_in_progress_wait_for_it").into(),
            );
        }
        let executable = cli::resolve_for_launch(provider, &self.store.cli)
            .map_err(|error| {
                conduit::i18n::format(
                    "runtime.open_settings_ai_engines_to_check_the",
                    &[
                        ("arg0", provider.label().to_string()),
                        ("error", format!("{:#}", error)),
                    ],
                )
            })?
            .path;
        if provider.descriptor().commands.is_some() {
            self.remember_command_executable(provider, &executable)?;
            if let crate::commands::RequestIntent::Command(call) = &intent
                && self.command_context_for(index, target, provider).as_ref()
                    != Some(call.context())
            {
                return Err(conduit::i18n::text("commands.stale"));
            }
        }
        if !cwd.is_dir() {
            return Err(conduit::i18n::text_static(
                "runtime.the_workspace_directory_has_moved_or_is",
            )
            .into());
        }
        let worktree = git::worktree_root(&cwd);
        let prepared = target.is_none().then(|| {
            let mut session =
                self.prepare_workspace_session(index, provider, self.composer_is_main());
            if !self.composer_is_main() {
                self.composer_selection_for(&self.composer_binding())
                    .apply(&mut session);
                session.permission = self.composer_permission();
            }
            session
        });
        let selection = prepared.as_ref().map(ComposerSelection::from_session);
        let mut route = if let Some(session) = &prepared {
            let mut route = self
                .channel_route(provider, &session.channel)
                .map_err(|error| {
                    conduit::i18n::format(
                        "runtime.unable_to_use_the_selected_provider",
                        &[("error", format!("{:#}", error))],
                    )
                })?;
            if session.channel == ModelChannel::Cli {
                route.acp_variant = session.opencode.variant.clone();
            }
            route
        } else {
            self.session_route(target.unwrap()).map_err(|error| {
                conduit::i18n::format(
                    "runtime.unable_to_use_the_selected_provider",
                    &[("error", format!("{:#}", error))],
                )
            })?
        };
        let before = target.and_then(|id| self.session(id).cloned());
        let id = if let Some(session) = prepared {
            let id = session.id;
            self.next_id += 1;
            self.store.workspaces[index].sessions.insert(0, session);
            id
        } else {
            target.unwrap()
        };
        let native_id = self
            .session(id)
            .and_then(|session| session.native_id.clone());
        let model = self.session(id).and_then(|session| session.model.clone());
        let permission = self
            .session(id)
            .map(|session| session.permission)
            .unwrap_or_default();
        let effort = self
            .session(id)
            .map(|s| {
                if matches!(provider, Provider::Claude | Provider::Codex) {
                    self.reasoning_capabilities(&ComposerSelection::from_session(s))
                        .constrain(s.reasoning_effort)
                } else {
                    s.reasoning_effort
                }
            })
            .unwrap_or_default();
        let model = model.or_else(|| route.default_model.clone());
        let session = self.session_mut(id).unwrap();
        session.reasoning_effort = effort;
        let prefix = next_turn_prefix(session);
        if append_user {
            if !session.messages.iter().any(|m| m.kind == ItemKind::User) {
                session.title = prompt
                    .lines()
                    .next()
                    .unwrap_or(conduit::i18n::text_static("files.new_session"))
                    .trim()
                    .chars()
                    .take(26)
                    .collect();
            }
            session
                .messages
                .push(ChatItem::from(crate::domain::ChatItemData {
                    reasoning_summary: None,
                    elapsed_ms: None,
                    key: format!(
                        "{prefix}-{}",
                        if matches!(intent, crate::commands::RequestIntent::Message) {
                            "user"
                        } else {
                            "command"
                        }
                    ),
                    created_at: unix_now(),
                    kind: if matches!(intent, crate::commands::RequestIntent::Message) {
                        ItemKind::User
                    } else {
                        ItemKind::Notice
                    },
                    text: prompt.clone(),
                    input: String::new(),
                    detail: String::new(),
                    status: Default::default(),
                    approval: None,
                    model: None,
                }));
        }
        session.interrupted = true;
        let receipt = match self.persist_confirmed() {
            Ok(receipt) => receipt,
            Err(error) => {
                self.restore_unsent_turn(id, before);
                return Err(error);
            }
        };
        let first_turn = append_user
            && !self.session(id).is_some_and(|session| {
                session
                    .messages
                    .iter()
                    .any(|message| message.kind == ItemKind::Assistant)
            });
        let automatic_review = before
            .as_ref()
            .filter(|s| s.messages.is_empty())
            .and_then(|_| self.automatic_review(id))
            .map(|review| review.key.clone());
        let naming_snippet = (automatic_review.is_none()
            && self.store.ui.auto_rename
            && matches!(intent, crate::commands::RequestIntent::Message)
            && self.store.ui.naming_mode == NamingMode::FirstMessage
            && first_turn)
            .then(|| prompt.clone());
        let acp_variant = route.acp_variant.clone();
        let fresh_session = native_id.is_none();
        let context_window_fallback = self
            .session(id)
            .map(|session| {
                self.usage_context_window_fallback(provider, &session.channel, model.as_deref())
            })
            .unwrap_or(0);
        let command_executable = matches!(
            intent,
            crate::commands::RequestIntent::Command(_) | crate::commands::RequestIntent::Fork(_)
        )
        .then(|| (provider, executable.clone()));
        // Same ownership that chose `cwd` above; UI selection never decides it.
        let design_confined = self.store.design.conversation_owner(id).is_some();
        let tool_policy = if automatic_review.is_some()
            || self.store.scheduler.runs.iter().any(|run| {
                run.session == Some(id) && run.status == crate::automation::Status::Running
            }) {
            crate::cli_adapter::ToolPolicy::Automation
        } else {
            crate::cli_adapter::ToolPolicy::Chat
        };
        let launch_permission =
            if design_confined && tool_policy != crate::cli_adapter::ToolPolicy::Automation {
                self.store.media.policy(id).permission()
            } else {
                tool_policy.permission(permission)
            };
        if provider == Provider::Codex
            && !design_confined
            && tool_policy == crate::cli_adapter::ToolPolicy::Chat
        {
            route.image_references = images;
        }
        let mut prompt = self.design_turn_prompt(id, &workspace, &intent, prompt);
        if design_confined
            && launch_permission == PermissionLevel::WorkspaceWrite
            && tool_policy == crate::cli_adapter::ToolPolicy::Chat
            && matches!(intent, crate::commands::RequestIntent::Message)
        {
            self.attach_media_tools(id, provider, &prefix, &mut route, &mut prompt);
        }
        let (runtime, release) = ChatRuntime::start_after_save(crate::chat_runtime::StartRequest {
            intent: intent.clone(),
            provider,
            executable,
            cwd: cwd.clone(),
            additional_directories: Vec::new(),
            design_confined,
            prompt,
            native_id,
            model: model.clone(),
            permission: launch_permission,
            tool_policy,
            effort,
            route: std::mem::take(&mut route),
        });
        let usage = self
            .session(id)
            .map(|session| session.usage)
            .unwrap_or_default();
        let usage_service = self
            .session(id)
            .map(|s| match &s.channel {
                ModelChannel::Cli => "cli".to_owned(),
                ModelChannel::Provider(id) => format!("provider:{id}"),
                ModelChannel::Ccs(id) => format!("ccs:{id}"),
            })
            .unwrap_or_default();
        self.session_control.runs.insert(
            id,
            ActiveRun::new(runtime, worktree, prefix, usage, model, effort),
        );
        let command_ticket = self
            .command_context_for(index, Some(id), provider)
            .filter(|_| provider.descriptor().commands.is_some())
            .map(|context| self.chat_commands.catalog.begin(context));
        if let Some(run) = self.session_control.runs.get_mut(&id) {
            run.launch_directory = cwd;
            run.launch_permission = launch_permission;
            run.usage_service = usage_service;
            run.intent = intent;
            run.command_executable = command_executable;
            run.command_ticket = command_ticket;
            run.status = conduit::i18n::text_static("runtime.saving_message").into();
            run.activity = run.status.clone();
            run.pending_save = Some(PendingTurn {
                automatic_review,
                receipt,
                saved: false,
                git_error: None,
                #[cfg(feature = "remote")]
                remote: None,
                release,
                before,
                gemini_retry: None,
                composer: None,
                child_composer: None,
                queued: None,
                naming_snippet,
                selection,
            });
            run.acp_variant = acp_variant;
            run.context_window_fallback = context_window_fallback;
            if fresh_session && provider == Provider::Codex {
                run.output_tokens_at_start = Some(0);
                run.usage_input_baseline = Some(0);
                run.usage_cached_baseline = Some(0);
                run.usage_cache_write_baseline = Some(0);
            }
        }
        // Reserve the turn before yielding Git: its pending save protects the
        // repository from new background work, even before the CLI is released.
        self.poll_wake.interrupt();
        let worktree = self.session_control.runs[&id].worktree.clone();
        self.defer_background_git(&worktree);
        if let Some(operation) = self.git_send_operation(&worktree)
            && operation.incoming_fetch
        {
            operation.probe.cancel();
        }
        Ok(id)
    }

    /// Retry the original prompt after clearing errors since the last visible reply.
    pub(super) fn retry_error(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.retry_error_with(index, None, window, cx);
    }

    pub(super) fn retry_error_with(
        &mut self,
        index: usize,
        recovery: Option<GeminiRetry>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_read_only() || self.closing || !self.writable {
            return;
        }
        let Some(id) = self.composer_session() else {
            return;
        };
        let Some(session) = self.session(id) else {
            return;
        };
        if self.session_busy(id) {
            return;
        }
        let Some(prompt) = error_retry_prompt(session, index).map(str::to_owned) else {
            return;
        };
        if let Some(action) = recovery
            && (GeminiRetry::for_error(session, index) != Some(action)
                || self.store.design.conversation_owner(id).is_some()
                || id >= crate::app::REMOTE_MIRROR_BASE
                || (action == GeminiRetry::WorkspaceWrite
                    && session.permission != PermissionLevel::FullAccess))
        {
            return;
        }
        let before = session.clone();
        let session = self.session_mut(id).unwrap();
        match recovery {
            Some(GeminiRetry::WorkspaceWrite) => {
                session.permission = PermissionLevel::WorkspaceWrite
            }
            Some(GeminiRetry::NewSession) => session.native_id = None,
            None => {}
        }
        let removed = clear_retry_errors(session);
        if self.send_text(prompt, false, window, cx) {
            if let Some(pending) = self
                .session_control
                .runs
                .get_mut(&id)
                .and_then(|run| run.pending_save.as_mut())
            {
                pending.before = Some(before);
                pending.gemini_retry = recovery;
            }
            for (_, item) in removed {
                self.expanded_errors.remove(&(id, item.key.clone()));
            }
        } else if let Some(session) = self.session_mut(id) {
            *session = before;
            cx.notify();
        }
    }

    /// Re-runs the latest exchange: keeps its user message, drops everything
    /// after it, and starts a fresh engine turn with the same prompt.
    pub(super) fn regenerate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer_read_only() {
            return;
        }
        if self.closing || !self.writable {
            return;
        }
        let Some(id) = self.composer_session() else {
            return;
        };
        if id >= crate::app::REMOTE_MIRROR_BASE {
            return;
        }
        let Some(session) = self.session(id) else {
            return;
        };
        if self.session_busy(id)
            || session
                .messages
                .get(index)
                .is_none_or(|item| item.kind != ItemKind::Assistant)
            || session.messages[index + 1..]
                .iter()
                .any(|item| matches!(item.kind, ItemKind::User | ItemKind::Assistant))
        {
            return;
        }
        let Some(user_index) = session.messages[..index]
            .iter()
            .rposition(|item| item.kind == ItemKind::User)
        else {
            return;
        };
        if session.messages[user_index + 1..=index]
            .iter()
            .any(|item| item.key.ends_with("-command"))
        {
            return;
        }
        if session.native_id.is_none() {
            self.notify_composer_warning(
                conduit::i18n::text_static("runtime.this_session_has_no_reliable_cli_session"),
                cx,
            );
            return;
        }
        let prompt = session.messages[user_index].text.clone();
        let before = session.clone();
        let removed = self
            .session_mut(id)
            .map(|session| session.messages.split_off(user_index + 1))
            .unwrap_or_default();
        if self.send_text(prompt, false, window, cx) {
            if let Some(pending) = self
                .session_control
                .runs
                .get_mut(&id)
                .and_then(|run| run.pending_save.as_mut())
            {
                pending.before = Some(before);
            }
        } else if let Some(session) = self.session_mut(id) {
            session.messages.extend(removed);
            cx.notify();
        }
    }

    pub(super) fn poll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_design(window, cx);
        self.prune_composer_editors();
        self.poll_terminals(window, cx);
        self.poll_persistence(cx);
        self.auto_archive_sessions(false, cx);
        if self.store.ui.auto_cleanup_empty_sessions
            && self
                .last_empty_session_cleanup
                .is_none_or(|last| last.elapsed() >= Duration::from_secs(60 * 60))
        {
            self.cleanup_stale_empty_sessions(cx);
        }
        self.poll_pending_sends(window, cx);
        self.poll_brainstorms(cx);
        if self.closing
            && let Some(error) = self
                .session_control
                .runs
                .values()
                .find_map(|run| run.cleanup_error.clone())
                .or_else(|| {
                    self.session_control
                        .namings
                        .values()
                        .find_map(|naming| naming.cleanup_error.clone())
                })
                .or_else(|| {
                    self.git
                        .generation
                        .as_ref()
                        .and_then(|generation| generation.cleanup_error.clone())
                })
        {
            self.closing = false;
            self.notify_feedback(NoticeSource::App, NoticeLevel::Error, error, None, cx);
        }
        if !self.search_query.trim().is_empty()
            && !self.search_ui.running
            && (self.search_ui.refresh_needed
                || self.search_ui.revision != self.session_control.global_revision)
            && self.search_ui.requested.elapsed() >= Duration::from_millis(500)
        {
            self.refresh_search(cx, false);
        }
        self.poll_updates(window, cx);
        self.publish_update_notification(cx);
        self.poll_notifications(window, cx);
        self.sync_plugin_context();
        #[cfg(conduit_shell_desktop)]
        self.refresh_shell_context(cx);
        if self.updater.exiting || self.updater.preparing() {
            return;
        }
        self.poll_automations(cx);
        self.poll_files(cx);
        self.poll_git_navigation(cx);
        // Release the startup page once the initial history import merged
        // and its minimum display passed -- or when the timeout gives up on
        // a stalled scan -- so the first main-layout frame is complete.
        let startup_released = self.startup.as_ref().is_some_and(|startup| {
            let elapsed = startup.started.elapsed();
            (startup.imports_done && elapsed >= STARTUP_MIN_DISPLAY) || elapsed >= STARTUP_TIMEOUT
        });
        if startup_released {
            if self.startup.as_ref().is_some_and(|s| !s.imports_done) {
                self.session_control.cancel_imports();
                self.history_loading.clear();
                self.notify_user(
                    Notice::new(
                        NoticeSource::App,
                        NoticeLevel::Warning,
                        conduit::i18n::text_static("runtime.history_reading_timed_out"),
                        conduit::i18n::text_static(
                            "runtime.existing_conversations_were_preserved_import_history_again",
                        ),
                    ),
                    cx,
                );
            }
            self.startup = None;
            cx.notify();
        }
        self.poll_opencode_models(cx);
        self.poll_extensions(window, cx);
        // Refresh recent session ages and running elapsed labels once a second;
        // older session ages only need a repaint every minute.
        let label_interval = if self.session_control.runs.is_empty() {
            self.sidebar.age_refresh_interval()
        } else {
            1
        };
        if self.last_live_tick.elapsed() >= Duration::from_secs(label_interval) {
            self.last_live_tick = Instant::now();
            cx.notify();
        }
        if self.store.ui.performance_monitor && self.performance.read(cx).sample_due() {
            let (total, largest) = self
                .store
                .workspaces
                .iter()
                .flat_map(|workspace| &workspace.sessions)
                .filter(|session| session.transcript.loaded)
                .map(|session| crate::transcript::resident_bytes(&session.messages))
                .fold((0, 0), |(total, largest), bytes| {
                    (total + bytes, largest.max(bytes))
                });
            let web_memory = self.design_ui.web_memory();
            // Notify only the diagnostics view; idle chats need no extra rebuild.
            self.performance.update(cx, |monitor, cx| {
                monitor.web_memory = web_memory;
                monitor.record_transcript_memory(total, largest);
                monitor.sample();
                cx.notify();
            });
        }
        if self.dirty && self.last_save.elapsed() >= Duration::from_secs(1) {
            self.persist();
            cx.notify();
        }
        self.poll_cli_probes(cx);
        self.poll_branches(cx);
        self.poll_git(window, cx);
        self.poll_git_actions(window, cx);
        self.poll_session_namings(cx);
        if self
            .message_focus
            .as_ref()
            .is_some_and(|(_, _, started)| started.elapsed() > Duration::from_secs(2))
        {
            self.message_focus = None;
            cx.notify();
        }
        self.poll_streams(window, cx);
        #[cfg(feature = "remote")]
        self.poll_remote(window, cx);
        if self.closing
            && !self.updater.preparing()
            && !self.brainstorm_ui.busy()
            && !self.terminals.active()
            && self.session_control.runs.is_empty()
            && self.session_control.queue_saves.is_empty()
            && self.probes.is_empty()
            && self.opencode_model_probes.is_empty()
            && self.git.operation.is_none()
            && self.git.generation.is_none()
            && self.session_control.namings.is_empty()
            && !self.dirty
            && !self.persistence.busy()
            && self.persistence.error.is_none()
            && self.notifications.finish()
        {
            match self.save_exit_drafts(cx) {
                Ok(()) => {
                    self.cleanup_attachments(cx);
                    window.remove_window();
                    cx.quit();
                }
                Err(error) => {
                    self.closing = false;
                    self.notify_feedback(
                        NoticeSource::Persistence,
                        NoticeLevel::Error,
                        conduit::i18n::format(
                            "runtime.draft_save_failed_exit_cancelled_keep_your",
                            &[("error", format!("{:#}", error))],
                        ),
                        None,
                        cx,
                    );
                }
            }
        }
    }

    pub(super) fn toggle_approval_detail(
        &mut self,
        session: u64,
        id: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(run) = self.session_control.runs.get_mut(&session)
            && !run.expanded_approvals.remove(&id)
        {
            run.expanded_approvals.insert(id);
        }
        cx.notify();
    }

    pub(super) fn decide(
        &mut self,
        session: u64,
        request: String,
        allow: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .session_control
            .runs
            .get(&session)
            .and_then(|run| run.approvals.get(&request))
            .is_some()
            && self.submit_approval(session, &request, allow, cx)
        {
            if self.viewing_subagent() {
                self.focus_subagent_page(window, cx);
            } else {
                self.input.read(cx).focus_handle(cx).focus(window, cx);
            }
        }
    }

    /// Exact-ticket submission shared by chat and notifications, without navigation or focus changes.
    pub(super) fn submit_approval(
        &mut self,
        session: u64,
        request: &str,
        allow: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.closing {
            return false;
        }
        let Some(run) = self.session_control.runs.get_mut(&session) else {
            return false;
        };
        if run.runtime.is_cancelled()
            || !run.approvals.get(request).is_some_and(|approval| {
                !allow || (approval.allow_once && !approval.is_user_input())
            })
            || !run.approvals.begin(request)
        {
            return false;
        }
        let sent = run.runtime.try_decide(request.to_owned(), allow);
        if sent {
            run.status = conduit::i18n::text_static("runtime.submitting_approval").into();
        } else {
            run.approvals.remove(request);
            run.status = conduit::i18n::text_static(
                "runtime.approval_submission_failed_the_runtime_connection_closed",
            )
            .into();
            self.finish_notification_approval(
                session,
                request,
                crate::notifications::ApprovalOutcome::Expired,
                cx,
            );
        }
        self.refresh_notifications(cx);
        sent
    }
}
