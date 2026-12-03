//! Workspace/session lifecycle, history import, and navigation.

use super::*;

mod auto_archive;

const EMPTY_SESSION_RETENTION_SECS: u64 = 24 * 60 * 60;

fn eligible_for_empty_session_cleanup(session: &SessionRecord, now: u64) -> bool {
    session.created_at > 0
        && now.saturating_sub(session.created_at) >= EMPTY_SESSION_RETENTION_SECS
        && !session.archived
        && !session.is_subagent
        && !session.pinned
        && session.native_id.is_none()
        && session.subagents.is_empty()
        && session.exit_code.is_none()
        && !session.interrupted
        && session.usage == crate::domain::Usage::default()
        && session.message_count() == 0
}

pub(super) fn single_line_title(title: &str) -> String {
    title.replace(['\r', '\n'], " ")
}

/// The most recent user/assistant exchange, flattened for AI titling. Bounded
/// by both message count and character count so the naming prompt stays small.
pub(super) fn latest_naming_excerpt(session: &SessionRecord) -> Option<String> {
    const MAX_MESSAGES: usize = 4;
    const MAX_CHARS: usize = 800;
    let mut parts: Vec<&str> = session
        .messages
        .iter()
        .rev()
        .filter(|item| matches!(item.kind, ItemKind::User | ItemKind::Assistant))
        .map(|item| item.text.trim())
        .filter(|text| !text.is_empty())
        .take(MAX_MESSAGES)
        .collect();
    if parts.is_empty() {
        return None;
    }
    parts.reverse();
    let joined = parts.join("\n\n");
    let total = joined.chars().count();
    Some(
        joined
            .chars()
            .skip(total.saturating_sub(MAX_CHARS))
            .collect(),
    )
}

pub(super) fn naming_mode_label(mode: NamingMode) -> &'static str {
    match mode {
        NamingMode::Latest => conduit::i18n::text_static("sessions.from_latest_content"),
        NamingMode::FirstMessage => conduit::i18n::text_static("sessions.from_first_message"),
    }
}

/// Fit a naming failure into the toolbar's single line: first non-empty line,
/// capped at a readable length.
pub(super) fn naming_failure_text(error: &str) -> String {
    let line = error
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(conduit::i18n::text_static("sessions.unknown_error"));
    if line.chars().count() > 120 {
        format!("{}…", line.chars().take(120).collect::<String>())
    } else {
        line.to_string()
    }
}

impl ConduitApp {
    pub(super) fn cleanup_stale_empty_sessions(&mut self, cx: &mut Context<Self>) {
        self.last_empty_session_cleanup = Some(Instant::now());
        if !self.writable || self.closing || !self.store.ui.auto_cleanup_empty_sessions {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let candidates: Vec<_> = self
            .store
            .workspaces
            .iter()
            .flat_map(Workspace::visible_sessions)
            .filter(|session| eligible_for_empty_session_cleanup(session, now))
            .map(|session| session.id)
            .collect();

        let mut deleted = 0;
        for id in candidates {
            let protected = self.store.design.conversation_owner(id).is_some()
                || self.session_has_unsent_content(id, cx)
                || self.child_draft_pending(id, cx)
                || self.queued_messages.contains_key(&id)
                || self.session_control.runs.contains_key(&id)
                || self.session_control.queue_saves.contains_key(&id)
                || self.session_draft_save_pending(id)
                || self
                    .store
                    .usage_ledger
                    .observations
                    .iter()
                    .any(|observation| observation.session == id)
                || self
                    .store
                    .child_commands
                    .iter()
                    .any(|command| command.root == id)
                || self
                    .store
                    .child_bindings
                    .iter()
                    .any(|(_, binding)| binding.root == id);
            if !protected {
                self.delete_session(id, cx);
                if self.session(id).is_none() {
                    deleted += 1;
                }
            }
        }
        if deleted > 0 {
            let message_key = if deleted == 1 {
                "notifications.empty_sessions_cleaned_one"
            } else {
                "notifications.empty_sessions_cleaned_many"
            };
            self.notify_user(
                Notice::new(
                    NoticeSource::App,
                    NoticeLevel::Success,
                    conduit::i18n::text_static("notifications.empty_sessions_cleaned"),
                    "",
                )
                .localized_message(conduit::i18n::Message::new(
                    message_key,
                    &[("count", deleted.to_string())],
                )),
                cx,
            );
        }
    }

    pub(super) fn session(&self, id: u64) -> Option<&SessionRecord> {
        let (w, s) = self.session_control.locate(&self.store.workspaces, id)?;
        self.store.workspaces.get(w)?.sessions.get(s)
    }
    pub(super) fn session_mut(&mut self, id: u64) -> Option<&mut SessionRecord> {
        let (w, s) = self.session_control.locate(&self.store.workspaces, id)?;
        self.session_control.changed(id);
        self.sidebar.dirty_sessions.insert(id);
        self.store.workspaces.get_mut(w)?.sessions.get_mut(s)
    }

    pub(super) fn select_fallback_session(&mut self) {
        if self.active_file.is_some() || self.active_diff.is_some() {
            if self
                .selected_session
                .is_some_and(|id| self.session(id).is_none_or(|s| s.archived || s.is_subagent))
            {
                self.selected_session = None;
            }
            return;
        }
        if self.selected_session.is_some_and(|id| {
            self.session_in_mode_history(id)
                && self
                    .session(id)
                    .is_some_and(|session| !session.archived && !session.is_subagent)
        }) {
            self.push_tab(self.selected_session.unwrap());
            self.session_control
                .unread_completed
                .remove(&self.selected_session.unwrap());
            return;
        }
        for (index, workspace) in self.store.workspaces.iter().enumerate() {
            if let Some(session) = workspace.sessions.iter().find(|s| {
                !s.archived
                    && !s.is_subagent
                    && self.session_in_mode_history(s.id)
                    && self.document_pane(DocumentTab::Chat(s.id)) == super::files::Pane::Main
            }) {
                self.selected_workspace = Some(index);
                self.selected_session = Some(session.id);
                self.new_session_provider = session.provider;
                self.pending_model_selection = None;
                self.session_control.unread_completed.remove(&session.id);
                self.push_tab(session.id);
                return;
            }
        }
        self.selected_session = None;
        if self.store.workspaces.is_empty() {
            self.selected_workspace = None;
        } else if self
            .selected_workspace
            .is_none_or(|index| index >= self.store.workspaces.len())
        {
            self.selected_workspace = Some(0);
        }
    }

    /// Chat tabs keep their own limit; file browsing cannot evict a conversation.
    pub(super) fn push_tab(&mut self, id: u64) {
        if self.session(id).is_some_and(|session| session.is_subagent) {
            return;
        }
        let tab = DocumentTab::Chat(id);
        if !self.open_tabs.contains(&tab) {
            self.open_tabs.push(tab);
        }
        let limit = self.store.ui.max_tabs.clamp(1, MAX_TAB_LIMIT);
        while self.open_tabs.iter().filter(|t| t.chat().is_some()).count() > limit {
            if let Some(position) = self.open_tabs.iter().position(|tab| {
                tab.chat().is_some_and(|other| {
                    other != id
                        && Some(other) != self.selected_session
                        && self.document_pane(*tab) == super::files::Pane::Main
                        && !self.session_control.runs.contains_key(&other)
                })
            }) {
                self.open_tabs.remove(position);
            } else {
                break;
            }
        }
    }

    pub(super) fn remove_tab(&mut self, id: u64) {
        self.open_tabs.retain(|tab| *tab != DocumentTab::Chat(id));
    }

    pub(super) fn toggle_pin(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.writable || self.closing {
            return;
        }
        let Some(session) = self.session_mut(id) else {
            return;
        };
        session.pinned = !session.pinned;
        self.persist();
        cx.notify();
    }

    pub(super) fn toggle_archive(&mut self, id: u64, cx: &mut Context<Self>) {
        if !self.writable || self.closing {
            return;
        }
        let Some(archived) = self.session(id).map(|session| !session.archived) else {
            return;
        };
        if let Some(session) = self.session_mut(id) {
            session.archived = archived;
        }
        if archived {
            self.store.ui.auto_archive.restored_at.remove(&id);
        } else {
            self.store
                .ui
                .auto_archive
                .restored_at
                .insert(id, unix_now());
        }
        self.finish_archiving_sessions(cx);
    }

    fn finish_archiving_sessions(&mut self, cx: &mut Context<Self>) {
        let archived_tabs: Vec<u64> = self
            .open_tabs
            .iter()
            .filter_map(|tab| tab.chat())
            .filter(|id| {
                self.session(*id)
                    .is_none_or(|s| s.archived || s.is_subagent)
            })
            .collect();
        self.open_tabs
            .retain(|tab| tab.chat().is_none_or(|id| !archived_tabs.contains(&id)));
        for id in archived_tabs {
            self.detach_reference_chat(id, cx);
        }
        self.select_fallback_session();
        self.persist();
        self.sync_git_workspace(cx);
        cx.notify();
    }

    pub(super) fn open_rename_dialog(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(current) = self.session(id).map(|session| session.title.clone()) else {
            return;
        };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(current));
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.rename_target = Some(id);
        self.rename_input = Some(input);
        cx.notify();
        let view = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .w(px(420.))
                .title(conduit::i18n::text_static("sessions.rename_session"))
                .content(move |content, _, cx| {
                    let Some(input) = view.read(cx).rename_input.clone() else {
                        return content;
                    };
                    let confirm = view.clone();
                    let cancel = view.clone();
                    content.child(
                        v_flex().gap_3().child(Input::new(&input).h(px(32.))).child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("rename-cancel")
                                        .label(conduit::i18n::text_static("git_branches.cancel"))
                                        .small()
                                        .ghost()
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            cancel.update(cx, |this, cx| {
                                                this.rename_target = None;
                                                this.rename_input = None;
                                                cx.notify();
                                            });
                                            window.close_dialog(cx);
                                        }),
                                )
                                .child(
                                    Button::new("rename-confirm")
                                        .label(conduit::i18n::text_static("git_branches.save"))
                                        .small()
                                        .primary()
                                        .cursor_pointer()
                                        .on_click(move |_, window, cx| {
                                            let value = confirm
                                                .read(cx)
                                                .rename_input
                                                .as_ref()
                                                .map(|input| input.read(cx).value().to_string())
                                                .unwrap_or_default();
                                            confirm.update(cx, |this, cx| {
                                                this.apply_rename(value, cx)
                                            });
                                            window.close_dialog(cx);
                                        }),
                                ),
                        ),
                    )
                })
        });
    }

    pub(super) fn apply_rename(&mut self, title: String, cx: &mut Context<Self>) {
        let Some(id) = self.rename_target.take() else {
            return;
        };
        self.rename_input = None;
        let title = title.trim().to_string();
        if title.is_empty() {
            self.notify_feedback(
                NoticeSource::Session,
                NoticeLevel::Warning,
                conduit::i18n::text_static("sessions.session_name_cannot_be_empty"),
                self.session_notice_target(id),
                cx,
            );
            return;
        }
        self.set_session_title(id, &title);
        self.persist();
        cx.notify();
    }

    pub(super) fn set_session_title(&mut self, id: u64, title: &str) {
        // A manual rename wins over any title the naming engine still owes us.
        if let Some(naming) = self.session_control.namings.remove(&id) {
            naming.runtime.cancel();
        }
        self.session_control.naming_errors.remove(&id);
        if let Some(session) = self.session_mut(id) {
            session.title = title.chars().take(80).collect();
        }
    }

    pub(super) fn request_delete_session(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(session) = self.session(id) else {
            return;
        };
        // Empty sessions have no history to protect; keep drafts protected.
        if session.message_count() == 0 && !self.session_has_unsent_content(id, cx) {
            self.delete_session(id, cx);
        } else {
            self.delete_target = Some(id);
            cx.notify();
        }
    }

    /// Mounted beside the requested row so dismissal never opens a modal layer.
    pub(super) fn delete_session_popover(&self, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let title = self
            .session(id)
            .map(|session| {
                if session.title.is_empty() {
                    conduit::i18n::text_static("plugin_ui.summary.untitled_session").to_string()
                } else {
                    single_line_title(&session.title)
                }
            })
            .unwrap_or_default();
        let app = cx.entity();
        Popover::new(("delete-session-popover", id))
            .anchor(Anchor::TopLeft)
            .offset(px(6.))
            .open(true)
            .on_open_change(cx.listener(move |this, open, _, cx| {
                if !open && this.delete_target == Some(id) {
                    this.delete_target = None;
                    cx.notify();
                }
            }))
            .trigger(
                Button::new(("delete-session-anchor", id))
                    .ghost()
                    .w(px(0.))
                    .h(px(26.))
                    .p_0(),
            )
            .content(move |_, _, cx| {
                let cancel = app.clone();
                let confirm = app.clone();
                let cancel_popover = cx.entity().downgrade();
                let confirm_popover = cancel_popover.clone();
                v_flex()
                    .debug_selector(|| "delete-session-confirmation".into())
                    .w(px(260.))
                    .gap_2()
                    .child(
                        div()
                            .text_size(ui_text_size(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(conduit::i18n::text_static("sessions.delete_session")),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(conduit::i18n::format(
                                "sessions.permanently_delete_and_its_messages_this_cannot",
                                &[("title", title.to_string())],
                            )),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("delete-cancel")
                                    .debug_selector(|| "delete-cancel".into())
                                    .label(conduit::i18n::text_static("git_branches.cancel"))
                                    .small()
                                    .ghost()
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        if let Some(popover) = cancel_popover.upgrade() {
                                            popover
                                                .update(cx, |state, cx| state.dismiss(window, cx));
                                        }
                                        cancel.update(cx, |this, cx| {
                                            this.delete_target = None;
                                            cx.notify();
                                        })
                                    }),
                            )
                            .child(
                                Button::new("delete-confirm")
                                    .debug_selector(|| "delete-confirm".into())
                                    .label(conduit::i18n::text_static("git_state.deleted"))
                                    .small()
                                    .danger()
                                    .cursor_pointer()
                                    .on_click(move |_, window, cx| {
                                        let requested = confirm.read(cx).delete_target == Some(id);
                                        if let Some(popover) = confirm_popover.upgrade() {
                                            popover
                                                .update(cx, |state, cx| state.dismiss(window, cx));
                                        }
                                        if requested {
                                            confirm
                                                .update(cx, |this, cx| this.delete_session(id, cx));
                                        }
                                    }),
                            ),
                    )
            })
            .into_any_element()
    }

    /// Composer content that would be lost with the session: unsent files, a
    /// saved draft after switching away, or text still in the active composer.
    pub(super) fn session_has_unsent_content(&self, id: u64, cx: &Context<Self>) -> bool {
        (self.selected_session == Some(id) && !self.input.read(cx).value().trim().is_empty())
            || self
                .drafts
                .get(&id)
                .is_some_and(|draft| !draft.trim().is_empty())
            || self
                .composer_files
                .iter()
                .any(|(target, files)| target.session == Some(id) && !files.references.is_empty())
    }

    pub(super) fn delete_session(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.child_draft_pending(id, cx)
            || self
                .store
                .child_commands
                .iter()
                .any(|command| command.root == id)
        {
            self.notify_feedback(
                NoticeSource::Session,
                NoticeLevel::Warning,
                conduit::i18n::text("subagents.child_draft_pending"),
                self.session_notice_target(id),
                cx,
            );
            self.delete_target = None;
            cx.notify();
            return;
        }
        if self.store.child_bindings.iter().any(|(child, binding)| {
            binding.root == id
                && (self.session_busy(*child)
                    || self.session_control.queue_saves.contains_key(child))
        }) || self.session_control.runs.contains_key(&id)
            || self.session_control.queue_saves.contains_key(&id)
            || self.session_draft_save_pending(id)
        {
            self.notify_feedback(
                NoticeSource::Session,
                NoticeLevel::Warning,
                conduit::i18n::text_static("sessions.a_task_is_still_running_in_this"),
                self.session_notice_target(id),
                cx,
            );
            self.delete_target = None;
            cx.notify();
            return;
        }
        if let Some((index, _)) = self.session_control.locate(&self.store.workspaces, id) {
            self.sidebar
                .invalidate_workspace(&self.store.workspaces[index].path);
        }
        for workspace in &mut self.store.workspaces {
            workspace.sessions.retain(|session| session.id != id);
        }
        self.store.ui.auto_archive.restored_at.remove(&id);
        self.session_control.agent_navigation.forget_root(id);
        self.store
            .child_bindings
            .retain(|child, binding| *child != id && binding.root != id);
        self.store
            .child_commands
            .retain(|command| command.root != id);
        self.queued_messages.remove(&id);
        self.session_control.unread_completed.remove(&id);
        self.expanded_errors.retain(|(session, _)| *session != id);
        self.composer_files
            .retain(|target, _| target.session != Some(id));
        self.expanded_tools.retain(|(session, _)| *session != id);
        self.tool_group_expansion
            .retain(|(session, _), _| *session != id);
        self.tool_group_motion_generation
            .retain(|(session, _), _| *session != id);
        self.reasoning_expansion
            .retain(|(session, _), _| *session != id);
        self.question_expansion
            .retain(|(session, _), _| *session != id);
        self.tool_scrolls.retain(|(session, _), _| *session != id);
        self.tool_details.forget_session(id);
        self.tool_diffs.forget_session(id);
        self.remove_tab(id);
        self.detach_reference_chat(id, cx);
        self.drafts.remove(&id);
        self.select_fallback_session();
        self.delete_target = None;
        self.persist_and_cleanup_attachments();
        self.sync_git_workspace(cx);
        cx.notify();
    }

    pub(super) fn new_session_here(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.design_ui.mode == design_mode::WorkMode::Design {
            self.new_design_conversation(index, window, cx);
            return;
        }
        let explicit = self.selected_workspace == Some(index)
            && (self
                .pending_model_selection
                .as_ref()
                .is_some_and(|selection| selection.engine == self.new_session_provider)
                || self
                    .selected_session
                    .and_then(|id| self.session(id))
                    .is_some_and(|session| session.provider != self.new_session_provider));
        let provider = if explicit {
            self.new_session_provider
        } else {
            self.workspace_latest_selection(index, None)
                .map_or(self.new_session_provider, |selection| selection.engine)
        };
        self.new_session(index, provider, window, cx);
    }

    /// Resolve the fallback against the model/channel that generated usage,
    /// once at turn start, rather than against the mutable next-turn picker.
    pub(super) fn usage_context_window_fallback(
        &self,
        provider: Provider,
        channel: &ModelChannel,
        model: Option<&str>,
    ) -> u64 {
        let models = if *channel == ModelChannel::Cli {
            self.managed_native_models(provider, true)
        } else {
            self.channel_models(provider, channel).1
        };
        let default_model = match channel {
            ModelChannel::Cli => self
                .engine_catalog(provider)
                .and_then(|c| c.current.as_deref()),
            _ => models.first().map(|m| m.id.as_str()),
        };
        model
            .or(default_model)
            .and_then(|id| {
                models
                    .iter()
                    .find(|m| m.id == id)
                    .and_then(|m| m.context_window)
                    .or_else(|| ModelCatalog::default().context_window(id))
            })
            .unwrap_or(0)
    }

    pub(super) fn open_remove_workspace_dialog(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(name) = self
            .store
            .workspaces
            .get(index)
            .map(|workspace| workspace.name())
        else {
            return;
        };
        self.remove_workspace_target = Some(index);
        let view = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let name = name.clone();
            dialog
                .w(px(440.))
                .title(conduit::i18n::text_static("sessions.remove_workspace"))
                .content(move |content, _, _| {
                    let confirm = view.clone();
                    let cancel = view.clone();
                    content.child(
                        v_flex()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(ui_text_size(13.))
                                    .line_height(relative(1.5))
                                    .text_color(rgb(palette().muted))
                                    .child(conduit::i18n::format(
                                        "sessions.remove_from_conduit_files_on_disk_and",
                                        &[("name", name.to_string())],
                                    )),
                            )
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        Button::new("remove-workspace-cancel")
                                            .label(conduit::i18n::text_static(
                                                "git_branches.cancel",
                                            ))
                                            .small()
                                            .ghost()
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                cancel.update(cx, |this, cx| {
                                                    this.remove_workspace_target = None;
                                                    cx.notify();
                                                });
                                                window.close_dialog(cx);
                                            }),
                                    )
                                    .child(
                                        Button::new("remove-workspace-confirm")
                                            .label(conduit::i18n::text_static("sessions.remove"))
                                            .small()
                                            .primary()
                                            .cursor_pointer()
                                            .on_click(move |_, window, cx| {
                                                let target =
                                                    confirm.read(cx).remove_workspace_target;
                                                if let Some(index) = target {
                                                    confirm.update(cx, |this, cx| {
                                                        this.remove_workspace(index, cx)
                                                    });
                                                }
                                                window.close_dialog(cx);
                                            }),
                                    ),
                            ),
                    )
                })
        });
    }

    pub(super) fn set_workspace_color(
        &mut self,
        path: &Path,
        color: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing {
            return;
        }
        let changed = match color {
            Some(color) => {
                self.store
                    .ui
                    .workspace_colors
                    .insert(path.to_owned(), color)
                    != Some(color)
            }
            None => self.store.ui.workspace_colors.remove(path).is_some(),
        };
        if changed {
            // ColorPicker emits while sliders are dragged. Let the normal one-second
            // dirty-state save coalesce those updates instead of writing every frame.
            self.dirty = true;
            self.sidebar_view.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    pub(super) fn set_workspace_pinned(
        &mut self,
        path: &Path,
        pinned: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.writable
            || self.closing
            || !self
                .store
                .workspaces
                .iter()
                .any(|workspace| workspace.path == path)
        {
            return;
        }
        let changed = if pinned {
            self.store.ui.pinned_workspaces.insert(path.to_owned())
        } else {
            self.store.ui.pinned_workspaces.remove(path)
        };
        if changed {
            self.persist();
            self.refresh_sidebar();
            self.sidebar_view.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    pub(super) fn remove_workspace(&mut self, index: usize, cx: &mut Context<Self>) {
        self.remove_workspace_target = None;
        if index >= self.store.workspaces.len() {
            return;
        }
        if self.workspace_busy(index) {
            self.notify_feedback(
                NoticeSource::Session,
                NoticeLevel::Warning,
                conduit::i18n::text_static("sessions.tasks_or_terminals_are_still_running_in"),
                Some(NoticeTarget::Workspace(
                    self.store.workspaces[index].path.clone(),
                )),
                cx,
            );
            cx.notify();
            return;
        }
        let removed = self.store.workspaces.remove(index);
        self.store.ui.workspace_colors.remove(&removed.path);
        self.store.ui.pinned_workspaces.remove(&removed.path);
        if self.workspace_color_target.as_ref() == Some(&removed.path) {
            self.workspace_color_target = None;
        }
        #[cfg(feature = "remote")]
        self.remote.workspaces_changed();
        self.terminals.forget_workspace(&removed.path);
        self.history_loading.remove(&removed.path);
        self.collapsed_workspaces.remove(&removed.path);
        self.workspace_drafts.remove(&removed.path);
        self.git.selected_files.remove(&removed.path);
        self.git.highlighted_files.remove(&removed.path);
        self.composer_files
            .retain(|target, _| target.workspace != removed.path);
        self.expanded_workspaces.clear();
        for session in &removed.sessions {
            self.session_control
                .agent_navigation
                .forget_root(session.id);
            self.store
                .child_bindings
                .retain(|child, binding| *child != session.id && binding.root != session.id);
            self.store
                .child_commands
                .retain(|command| command.root != session.id);
            self.drafts.remove(&session.id);
            self.queued_messages.remove(&session.id);
            self.session_control.unread_completed.remove(&session.id);
            self.expanded_errors.retain(|(id, _)| *id != session.id);
            self.expanded_tools.retain(|(id, _)| *id != session.id);
            self.reasoning_expansion
                .retain(|(id, _), _| *id != session.id);
            self.question_expansion
                .retain(|(id, _), _| *id != session.id);
            self.tool_scrolls.retain(|(id, _), _| *id != session.id);
            self.tool_details.forget_session(session.id);
            self.tool_diffs.forget_session(session.id);
        }
        let removed_ids: Vec<u64> = removed.sessions.iter().map(|session| session.id).collect();
        self.open_tabs
            .retain(|tab| tab.chat().is_none_or(|id| !removed_ids.contains(&id)));
        self.forget_workspace_files(&removed.path);
        if self.selected_workspace == Some(index) || self.selected_session.is_none() {
            self.selected_workspace = None;
            self.selected_session = None;
            self.select_fallback_session();
        } else if let Some(selected) = self.selected_workspace
            && selected > index
        {
            self.selected_workspace = Some(selected - 1);
        }
        self.store.history_file_stamps.remove(&removed.path);
        self.persist_and_cleanup_attachments();
        self.sync_git_workspace(cx);
        cx.notify();
    }

    pub(super) fn workspace_menu(
        &self,
        index: usize,
        app: Entity<Self>,
        can_edit: bool,
    ) -> AnyElement {
        let Some(workspace) = self.store.workspaces.get(index) else {
            return div().into_any_element();
        };
        let path = workspace.path.clone();
        let selected = self.selected_workspace == Some(index);
        let has_color = self.store.ui.workspace_colors.contains_key(&path);
        let pinned = self.store.ui.pinned_workspaces.contains(&path);
        let trigger = Button::new(("workspace-menu-trigger", index))
            .debug_selector(move || format!("workspace-menu-trigger-{index}"))
            .ghost()
            .small()
            .compact()
            .w(px(22.))
            .h(px(22.))
            .p_0()
            .opacity(0.)
            .group_hover("workspace-row", |style| style.opacity(1.))
            .focus_visible(|style| style.opacity(1.))
            .icon(IconName::Ellipsis)
            .cursor_pointer()
            .on_click(|_, _, cx| cx.stop_propagation());
        Popover::new(("workspace-menu", index))
            .anchor(Anchor::LeftCenter)
            .offset(px(8.))
            .refine_style(&menu_popover_style())
            .trigger(trigger)
            .content(move |_, _, cx| {
                let popover = cx.entity().downgrade();
                let pin_app = app.clone();
                let pin_popover = popover.clone();
                let pin_path = path.clone();
                let pin = session_menu_button(
                    ("workspace-pin", index as u64),
                    conduit::i18n::text_static(if pinned {
                        "sidebar.unpin_workspace"
                    } else {
                        "sidebar.pin_workspace"
                    }),
                    if pinned {
                        FullIconName::PinOff
                    } else {
                        FullIconName::Pin
                    },
                )
                .debug_selector(move || format!("workspace-pin-{index}"))
                .disabled(!can_edit)
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    pin_app.update(cx, |this, cx| {
                        this.set_workspace_pinned(&pin_path, !pinned, cx);
                    });
                    if let Some(popover) = pin_popover.clone().upgrade() {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                    }
                });
                let clear_app = app.clone();
                let clear_color_app = app.clone();
                let remove_app = app.clone();
                let clear_popover = popover.clone();
                let clear_color_popover = popover.clone();
                let remove_popover = popover.clone();
                let clear = session_menu_button(
                    ("workspace-clear-selection", index as u64),
                    conduit::i18n::text_static("sessions.deselect_workspace"),
                    IconName::CircleX,
                )
                .on_click(move |_, window, cx| {
                    clear_app.update(cx, |this, cx| this.clear_workspace_selection(window, cx));
                    if let Some(popover) = clear_popover.clone().upgrade() {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                    }
                });
                let clear_color_path = path.clone();
                let clear_color = session_menu_button(
                    ("workspace-clear-color", index as u64),
                    conduit::i18n::text_static("sessions.clear_workspace_color"),
                    IconName::CircleX,
                )
                .debug_selector(move || format!("workspace-clear-color-{index}"))
                .on_click(move |_, window, cx| {
                    clear_color_app.update(cx, |this, cx| {
                        this.set_workspace_color(&clear_color_path, None, cx);
                        if this.workspace_color_target.as_ref() == Some(&clear_color_path) {
                            this.workspace_color_picker
                                .update(cx, |picker, cx| picker.clear_value(window, cx));
                        }
                    });
                    if let Some(popover) = clear_color_popover.clone().upgrade() {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                    }
                });
                let remove = session_menu_button(
                    ("workspace-remove", index as u64),
                    conduit::i18n::text_static("sessions.remove_workspace"),
                    IconName::Delete,
                )
                .on_click(move |_, window, cx| {
                    remove_app.update(cx, |this, cx| {
                        this.open_remove_workspace_dialog(index, window, cx)
                    });
                    if let Some(popover) = remove_popover.clone().upgrade() {
                        popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                    }
                });
                let mut content = v_flex().w(px(180.)).gap(px(1.)).child(pin);
                if selected {
                    content = content.child(clear);
                }
                if can_edit && has_color {
                    content = content.child(clear_color);
                }
                content.child(remove)
            })
            .into_any_element()
    }

    pub(super) fn clear_workspace_selection(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.selected_session {
            self.drafts
                .insert(id, self.input.read(cx).value().to_string());
        } else if let Some(target) = self.composer_target() {
            self.workspace_drafts
                .insert(target.workspace, self.input.read(cx).value().to_string());
        }
        self.usage_ui.active = None;
        self.github_ui.active = None;
        self.active_file = None;
        self.active_diff = None;
        self.selected_workspace = None;
        self.selected_session = None;
        self.message_focus = None;
        self.pending_message_jump = None;
        self.timeline_session = None;
        self.input
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.sync_git_workspace(cx);
        cx.notify();
    }

    pub(super) fn session_tab_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        self.document_tab_bar(cx)
    }

    pub(super) fn switch(
        &mut self,
        workspace: usize,
        session: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave_branch_navigation();
        if let Some(id) = session {
            if self.selected_session == Some(id) && self.viewing_subagent() {
                self.return_from_subagent(id, window, cx);
                return;
            }
            self.session_control.agent_navigation.show_root(id);
        }
        self.switch_context(workspace, session, true, window, cx);
    }

    pub(super) fn switch_context(
        &mut self,
        workspace: usize,
        session: Option<u64>,
        activate_chat: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session = session.filter(|id| self.session(*id).is_none_or(|s| !s.is_subagent));
        if session.is_some_and(|id| self.design_pending_session(id)) {
            cx.notify();
            return;
        }
        if activate_chat
            && let Some(id) = session
            && self.route_design_conversation(id, window, cx)
        {
            return;
        }
        if activate_chat
            && let Some(id) = session
            && self.document_pane(DocumentTab::Chat(id)) == super::files::Pane::Reference
        {
            self.select_reference_chat(id, window, cx);
            return;
        }
        let session = session
            .filter(|id| self.document_pane(DocumentTab::Chat(*id)) == super::files::Pane::Main);
        if session.is_some_and(|id| self.pending_new_session(id)) {
            cx.notify();
            return;
        }
        if let Some(id) = self.selected_session
            && self.timeline_session == Some(id)
        {
            let top = self.scroll.logical_scroll_top();
            if let Some(row) = self.chat_rows.rows.get(top.item_ix) {
                self.reading_positions
                    .insert(id, (row.key.clone(), top.offset_in_item, self.at_bottom));
            } else if self.at_bottom {
                self.reading_positions
                    .insert(id, (String::new(), px(0.), true));
            }
        }
        if let Some(id) = self.selected_session {
            self.drafts
                .insert(id, self.input.read(cx).value().to_string());
        } else if let Some(target) = self.composer_target() {
            self.workspace_drafts
                .insert(target.workspace, self.input.read(cx).value().to_string());
        }
        self.usage_ui.active = None;
        self.github_ui.active = None;
        self.active_file = None;
        self.active_diff = None;
        self.selected_workspace = Some(workspace);
        self.selected_session = session;
        self.design_session_navigated();
        self.ensure_selected_transcript(cx);
        self.trim_transcripts();
        if activate_chat
            && let Some(id) = session
            && self.store.design.conversation_owner(id).is_none()
        {
            self.store.ui.recent_sessions.retain(|recent| *recent != id);
            self.store.ui.recent_sessions.insert(0, id);
            self.store.ui.recent_sessions.truncate(10);
            self.dirty = true;
        }
        self.pending_model_selection = None;
        self.pending_permission = self.store.ui.default_session_permission;
        if activate_chat && let Some(id) = session {
            if !self.viewing_subagent() {
                self.session_control.unread_completed.remove(&id);
            }
            self.push_tab(id);
        }
        self.message_focus = None;
        self.pending_message_jump = None;
        let draft = match session {
            Some(id) => self.drafts.get(&id),
            None => self
                .workspace_drafts
                .get(&self.store.workspaces[workspace].path),
        }
        .cloned()
        .unwrap_or_default();
        self.input
            .update(cx, |input, cx| input.set_value(draft, window, cx));
        // The recalled-prompt rank belongs to the conversation we just left.
        self.prompt_history = None;
        if activate_chat
            && session.is_some()
            && (self.design_ui.mode != design_mode::WorkMode::Design
                || self.design_ui.chat_pane_visible())
        {
            self.input.read(cx).focus_handle(cx).focus(window, cx);
        }
        self.timeline_session = None;
        self.at_bottom = session
            .and_then(|id| self.reading_positions.get(&id))
            .is_none_or(|position| position.2);
        self.restore_reading_position = !self.at_bottom;
        if activate_chat
            && let Some(provider) = session
                .and_then(|id| self.session(id))
                .map(|session| session.provider)
                .or_else(|| {
                    self.workspace_latest_selection(workspace, None)
                        .map(|selection| selection.engine)
                })
        {
            self.new_session_provider = provider;
            self.remember_provider(provider);
        }
        // Branch metadata and diffs always belong to the selected workspace.
        self.sync_git_workspace(cx);
        cx.notify();
    }

    pub(super) fn add_workspace(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                conduit::i18n::text_static("sessions.select_a_workspace_directory_you_trust")
                    .into(),
            ),
        });
        cx.spawn_in(window, async move |this, cx| match paths.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update_in(cx, |this, window, cx| {
                        match path.canonicalize() {
                            Ok(path) if path.is_dir() => {
                                let index = this
                                    .store
                                    .workspaces
                                    .iter()
                                    .position(|w| w.path == path)
                                    .unwrap_or_else(|| {
                                        this.store.workspaces.push(Workspace {
                                            path,
                                            sessions: vec![],
                                        });
                                        this.store.workspaces.len() - 1
                                    });
                                let session = this.store.workspaces[index]
                                    .sessions
                                    .iter()
                                    .find(|session| {
                                        !session.archived
                                            && !session.is_subagent
                                            && this.session_in_mode_history(session.id)
                                    })
                                    .map(|session| session.id);
                                this.switch(index, session, window, cx);
                                this.persist();
                                this.start_history_import(index, window, cx);
                            }
                            _ => {
                                this.notify_feedback(
                                    NoticeSource::App,
                                    NoticeLevel::Warning,
                                    conduit::i18n::text_static(
                                        "sessions.directory_does_not_exist_or_is_inaccessible",
                                    ),
                                    None,
                                    cx,
                                );
                            }
                        }
                        cx.notify();
                    });
                }
            }
            Ok(Ok(None)) => {}
            other => {
                let _ = this.update(cx, |this, cx| {
                    this.notify_feedback(
                        NoticeSource::App,
                        NoticeLevel::Error,
                        conduit::i18n::format(
                            "sessions.failed_to_open_directory",
                            &[("other", format!("{:?}", other))],
                        ),
                        None,
                        cx,
                    );
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Scans the workspace's CLI history off the UI thread. The sidebar shows a
    /// loading state until [`Self::finish_history_import`] merges the result.
    pub(super) fn start_history_import(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.store.workspaces.get(index) else {
            return;
        };
        let path = workspace.path.clone();
        if !self.history_loading.insert(path.clone()) {
            return;
        }
        self.session_control.begin_import(workspace);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.session_control
            .scan_cancels
            .insert(path.clone(), cancel.clone());
        self.run_history_import(vec![path], cancel, true, window, cx);
    }

    /// Imports CLI history for every known workspace once after startup, off
    /// the UI thread. Unlike a user-triggered import this refreshes the
    /// in-memory transcripts only; the next ordinary save persists them.
    pub(crate) fn start_initial_history_imports(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths: Vec<PathBuf> = self
            .store
            .workspaces
            .iter()
            .map(|workspace| workspace.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        for workspace in &self.store.workspaces {
            self.session_control
                .scan_cancels
                .insert(workspace.path.clone(), cancel.clone());
            self.session_control.begin_import(workspace);
            self.history_loading.insert(workspace.path.clone());
        }
        cx.notify();
        self.run_history_import(paths, cancel, false, window, cx);
    }

    fn run_history_import(
        &mut self,
        paths: Vec<PathBuf>,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        persist: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Parallel to `paths`: files each workspace already imported, so unchanged ones are skipped.
        let scan_stamps: Vec<_> = paths
            .iter()
            .map(|path| {
                self.store
                    .history_file_stamps
                    .get(path)
                    .cloned()
                    .unwrap_or_default()
            })
            .collect();
        cx.spawn_in(window, async move |this, cx| {
            let started = std::time::Instant::now();
            let init_started = std::time::Instant::now();
            let scan_paths = paths.clone();
            let ticket = cancel.clone();
            let mut scanner = cx
                .background_executor()
                .spawn(async move {
                    crate::history::Scanner::new(scan_paths, scan_stamps, &ticket)
                })
                .await;
            let init_time = init_started.elapsed();
            let mut scan_time = std::time::Duration::ZERO;
            let mut prepare_time = std::time::Duration::ZERO;
            let mut merge_time = std::time::Duration::ZERO;
            let mut batches = 0usize;
            let (mut completed, mut total): (usize, usize);
            let mut cache_hits = 0usize;
            let mut claude_cache_hits = 0usize;
            let mut codex_cache_hits = 0usize;
            let mut bytes_read = 0u64;
            let mut claude_parse_bytes = 0u64;
            let mut codex_parse_bytes = 0u64;
            let mut codex_probe_bytes = 0u64;
            let mut opencode_bytes = 0u64;
            let mut verified_bytes = 0u64;
            let mut claude_verified_bytes = 0u64;
            let mut codex_verified_bytes = 0u64;
            let mut emitted_sessions = 0usize;
            let mut warning_count = 0usize;
            let mut skipped: usize;
            // Parallel to `paths`: stamps of files read this run. They are written back
            // only for workspaces whose every batch merged without losing a record.
            let mut file_stamps: Vec<
                std::collections::HashMap<PathBuf, crate::domain::HistoryFileStamp>,
            > = vec![Default::default(); paths.len()];
            let mut unsettled = vec![false; paths.len()];
            let mut finished = false;
            loop {
                let ticket = cancel.clone();
                let batch_started = std::time::Instant::now();
                let (next_scanner, batch) = cx
                    .background_executor()
                    .spawn(async move {
                        let batch = scanner.next(&ticket);
                        (scanner, batch)
                    })
                    .await;
                scan_time += batch_started.elapsed();
                scanner = next_scanner;
                batches += 1;
                completed = batch.completed;
                total = batch.total;
                cache_hits += batch.cache_hits;
                claude_cache_hits += batch.claude_cache_hits;
                codex_cache_hits += batch.codex_cache_hits;
                bytes_read = bytes_read.saturating_add(batch.bytes_read);
                claude_parse_bytes = claude_parse_bytes.saturating_add(batch.claude_parse_bytes);
                codex_parse_bytes = codex_parse_bytes.saturating_add(batch.codex_parse_bytes);
                codex_probe_bytes = codex_probe_bytes.saturating_add(batch.codex_probe_bytes);
                opencode_bytes = opencode_bytes.saturating_add(batch.opencode_bytes);
                verified_bytes = verified_bytes.saturating_add(batch.verified_bytes);
                claude_verified_bytes = claude_verified_bytes.saturating_add(batch.claude_verified_bytes);
                codex_verified_bytes = codex_verified_bytes.saturating_add(batch.codex_verified_bytes);
                emitted_sessions += batch.sessions.iter().map(Vec::len).sum::<usize>();
                skipped = batch.skipped;
                let done = batch.done;
                let Ok(workspaces) = this.update(cx, |this, _| {
                    paths
                        .iter()
                        .zip(&batch.sessions)
                        .map(|(path, incoming)| {
                            let mut keys: HashSet<_> = incoming
                                .iter()
                                .map(|session| (session.provider, session.native_id.as_str()))
                                .collect();
                            keys.extend(incoming.iter().flat_map(|session| {
                                session
                                    .subagents
                                    .iter()
                                    .map(move |agent| (session.provider, agent.parent_id.as_str()))
                            }));
                            let sessions = this
                                .store
                                .workspaces
                                .iter()
                                .find(|workspace| &workspace.path == path)
                                .into_iter()
                                .flat_map(|workspace| &workspace.sessions)
                                .filter(|session| {
                                    session.native_id.as_deref().is_some_and(|native| {
                                        keys.contains(&(session.provider, native))
                                    })
                                })
                                .cloned()
                                .collect();
                            Workspace {
                                path: path.clone(),
                                sessions,
                            }
                        })
                        .collect::<Vec<_>>()
                }) else {
                    break;
                };
                let incoming = batch.sessions;
                for (stamps, read) in file_stamps.iter_mut().zip(batch.file_stamps) {
                    stamps.extend(read);
                }
                let ticket = cancel.clone();
                let prepare_started = std::time::Instant::now();
                let (prepared, warnings, failed) = cx
                    .background_executor()
                    .spawn(async move {
                        let mut prepared = Vec::new();
                        let mut failed = Vec::new();
                        let mut warnings = batch.warnings;
                        let directory = crate::transcript::directory(&Store::path());
                        for (workspace, incoming) in workspaces.into_iter().zip(incoming) {
                            if ticket.load(std::sync::atomic::Ordering::Acquire) {
                                break;
                            }
                            let (records, errors) =
                                crate::history::prepare_imported(&workspace, incoming, &directory);
                            prepared.push(records);
                            failed.push(!errors.is_empty());
                            warnings.extend(errors);
                        }
                        (prepared, warnings, failed)
                    })
                    .await;
                prepare_time += prepare_started.elapsed();
                warning_count += warnings.len();
                // A workspace whose records failed to prepare must re-read those files next run.
                for (unsettled, failed) in unsettled.iter_mut().zip(failed) {
                    *unsettled |= failed;
                }
                let merge_started = std::time::Instant::now();
                let updated = this.update_in(cx, |this, window, cx| {
                    if cancel.load(std::sync::atomic::Ordering::Acquire) {
                        return false;
                    }
                    if !warnings.is_empty() {
                        this.notify_feedback(
                            NoticeSource::Session,
                            NoticeLevel::Warning,
                            warnings.join("\n"),
                            paths.first().filter(|_| paths.len() == 1)
                                .map(|path| NoticeTarget::Workspace(path.clone())),
                            cx,
                        );
                    }
                    for ((path, sessions), unsettled) in
                        paths.iter().zip(prepared).zip(unsettled.iter_mut())
                    {
                        if !this
                            .session_control
                            .scan_cancels
                            .get(path)
                            .is_some_and(|ticket| std::sync::Arc::ptr_eq(ticket, &cancel))
                        {
                            // A newer scan owns this workspace; it records its own stamps.
                            *unsettled = true;
                            continue;
                        }
                        if !sessions.is_empty() || done {
                            *unsettled |= this.finish_prepared_history_import(
                                path,
                                sessions,
                                persist && done,
                                done,
                                window,
                                cx,
                            );
                        }
                        if done {
                            this.session_control.scan_cancels.remove(path);
                        } else {
                            this.history_loading.insert(path.clone());
                        }
                    }
                    if done {
                        for ((path, stamps), unsettled) in paths
                            .iter()
                            .zip(std::mem::take(&mut file_stamps))
                            .zip(&unsettled)
                        {
                            if *unsettled
                                || stamps.is_empty()
                                || !this
                                    .store
                                    .workspaces
                                    .iter()
                                    .any(|workspace| &workspace.path == path)
                            {
                                continue;
                            }
                            // Merge, not replace: files skipped this run keep the stamp
                            // they were imported at.
                            this.store
                                .history_file_stamps
                                .entry(path.clone())
                                .or_default()
                                .extend(stamps);
                            this.dirty = true;
                        }
                    }
                    if done && persist && this.dirty {
                        this.persist();
                    }
                    if let Some(startup) = &mut this.startup {
                        startup.imports_done = true;
                    }
                    cx.notify();
                    true
                });
                merge_time += merge_started.elapsed();
                if done {
                    finished = true;
                    break;
                }
                if !matches!(updated, Ok(true)) {
                    break;
                }
            }
            let status = if cancel.load(std::sync::atomic::Ordering::Acquire) {
                "cancelled"
            } else if finished {
                "complete"
            } else {
                "aborted"
            };
            let summary = format!(
                "history_import mode={} status={} workspaces={} batches={} files={}/{} skipped={} cache_hits={} claude_cache_hits={} codex_cache_hits={} bytes_read={} claude_parse_bytes={} codex_parse_bytes={} codex_probe_bytes={} opencode_bytes={} verified_bytes={} claude_verified_bytes={} codex_verified_bytes={} emitted_sessions={} warnings={} init_ms={} scan_ms={} prepare_ms={} merge_ms={} total_ms={}",
                if persist { "manual" } else { "startup" },
                status,
                paths.len(),
                batches,
                completed,
                total,
                skipped,
                cache_hits,
                claude_cache_hits,
                codex_cache_hits,
                bytes_read,
                claude_parse_bytes,
                codex_parse_bytes,
                codex_probe_bytes,
                opencode_bytes,
                verified_bytes,
                claude_verified_bytes,
                codex_verified_bytes,
                emitted_sessions,
                warning_count,
                init_time.as_millis(),
                scan_time.as_millis(),
                prepare_time.as_millis(),
                merge_time.as_millis(),
                started.elapsed().as_millis(),
            );
            let _ = crate::history::record_scan_summary(&summary);
        })
        .detach();
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn finish_history_import(
        &mut self,
        path: &Path,
        imported: Vec<crate::history::ImportedSession>,
        persist: bool,
        complete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self
            .store
            .workspaces
            .iter()
            .find(|workspace| workspace.path == path)
        else {
            return;
        };
        let (records, warnings) = crate::history::prepare_imported(
            workspace,
            imported,
            &crate::transcript::directory(&Store::path()),
        );
        if !warnings.is_empty() {
            self.notify_feedback(
                NoticeSource::Session,
                NoticeLevel::Warning,
                warnings.join("\n"),
                Some(NoticeTarget::Workspace(path.to_path_buf())),
                cx,
            );
        }
        let _ = self.finish_prepared_history_import(path, records, persist, complete, window, cx);
    }

    /// Returns true when some prepared record was not applied (workspace gone, a run
    /// or edit raced the scan, or the session was deleted/recreated), so the files
    /// behind this workspace's import must not be stamped as imported.
    fn finish_prepared_history_import(
        &mut self,
        path: &Path,
        imported: Vec<SessionRecord>,
        persist: bool,
        complete: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if complete {
            self.history_loading.remove(path);
        }
        // The workspace may have been removed while the scan was running.
        let Some(index) = self
            .store
            .workspaces
            .iter()
            .position(|workspace| workspace.path == path)
        else {
            return true;
        };
        let mut reclassified = Vec::new();
        let mut updates = Vec::new();
        for record in imported {
            if !record.is_subagent {
                updates.push(record);
                continue;
            }
            // Source classification is independent of transcript revisions. A turn
            // or manual edit during the scan must keep its current body intact.
            for existing in self.store.workspaces[index]
                .sessions
                .iter_mut()
                .filter(|s| {
                    !s.is_subagent
                        && s.provider == record.provider
                        && s.native_id == record.native_id
                })
            {
                existing.is_subagent = true;
                reclassified.push(existing.id);
            }
        }
        for &id in &reclassified {
            self.session_control.changed(id);
        }
        // A scan can finish after a turn has started. Its older transcript must
        // never replace messages or invalidate the active run's message index.
        let versions = self.session_control.imports.get(path);
        let considered = updates.len();
        let imported = updates
            .into_iter()
            .filter(|imported| {
                !self.store.workspaces[index].sessions.iter().any(|session| {
                    session.provider == imported.provider
                        && session.native_id == imported.native_id
                        && (self.session_control.runs.contains_key(&session.id)
                            || versions.is_some_and(|versions| {
                                !self.session_control.unchanged(versions, session.id)
                            }))
                })
            })
            .collect::<Vec<_>>();
        let mut dropped = imported.len() < considered;
        if complete {
            self.session_control.imports.remove(path);
        }
        let discovered = !imported.is_empty() || !reclassified.is_empty();
        if discovered {
            self.sidebar.invalidate_workspace(path);
            self.session_control.global_revision =
                self.session_control.global_revision.wrapping_add(1);
            // Native import can replace keys without changing message count.
            self.outline = MessageOutlineCache::default();
            self.timeline_session = None;
            self.message_focus = None;
            self.pending_message_jump = None;
        }
        for mut record in imported {
            if let Some(existing) =
                self.store.workspaces[index]
                    .sessions
                    .iter_mut()
                    .find(|session| {
                        session.provider == record.provider && session.native_id == record.native_id
                    })
            {
                // A deleted/recreated native conversation is a different identity.
                if record.id != existing.id {
                    dropped = true;
                    continue;
                }
                record.pinned = existing.pinned;
                *existing = record;
            } else if record.id == 0 {
                record.id = self.next_id;
                self.next_id += 1;
                self.store.workspaces[index].sessions.push(record);
            } else {
                // Deleted locally while the scan ran.
                dropped = true;
            }
        }
        self.store.workspaces[index]
            .sessions
            .sort_by_key(|session| std::cmp::Reverse((session.last_activity_at(), session.id)));
        if !reclassified.is_empty() {
            self.store
                .ui
                .recent_sessions
                .retain(|id| !reclassified.contains(id));
            let tabs: Vec<_> = reclassified.into_iter().map(DocumentTab::Chat).collect();
            self.close_documents(&tabs, window, cx);
        }
        self.ensure_selected_transcript(cx);
        self.trim_transcripts();
        // Open the newest session on the workspace the user just added, unless
        // they already picked one or started typing while history loaded.
        let follow = self.selected_workspace == Some(index)
            && self.selected_session.is_none()
            && self.input.read(cx).value().trim().is_empty()
            && self
                .current_files()
                .is_none_or(|files| files.references.is_empty());
        if follow
            && let Some(session) = self.store.workspaces[index]
                .sessions
                .iter()
                .find(|session| {
                    !session.archived
                        && !session.is_subagent
                        && self.session_in_mode_history(session.id)
                })
                .map(|session| session.id)
        {
            self.switch(index, Some(session), window, cx);
        }
        if discovered {
            self.dirty = true;
        }
        if discovered && persist {
            self.persist();
        }
        cx.notify();
        dropped
    }

    pub(super) fn new_session(
        &mut self,
        index: usize,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous_workspace = self.selected_workspace;
        let previous_session = self.selected_session;
        if let Some(id) = self.create_session(index, provider, cx) {
            // create_session selects its result; switch must first save the draft
            // from the conversation the user was actually editing.
            self.selected_workspace = previous_workspace;
            self.selected_session = previous_session;
            self.switch(index, Some(id), window, cx);
        }
    }

    /// Append a session without touching the composer draft. Used by the "+"
    /// buttons (which then switch to it) and by "type to start" (which sends
    /// the current prompt immediately).
    pub(super) fn create_session(
        &mut self,
        index: usize,
        provider: Provider,
        cx: &mut Context<Self>,
    ) -> Option<u64> {
        if !self.writable || self.closing || index >= self.store.workspaces.len() {
            return None;
        }
        let mut session = self.prepare_workspace_session(index, provider, true);
        session.permission = self.store.ui.default_session_permission;
        let id = session.id;
        self.store.workspaces[index].sessions.insert(0, session);
        self.select_created_session(index, id, provider);
        self.persist();
        cx.notify();
        Some(id)
    }

    /// Activity order, not pinning or vector order, determines workspace defaults.
    /// Child conversations and archived records do not configure a new root task.
    pub(super) fn workspace_latest_selection(
        &self,
        index: usize,
        engine: Option<Provider>,
    ) -> Option<ComposerSelection> {
        self.store
            .workspaces
            .get(index)?
            .visible_sessions()
            .filter(|session| {
                !session.archived
                    && self.session_in_mode_history(session.id)
                    && engine.is_none_or(|engine| session.provider == engine)
            })
            .max_by_key(|session| (session.last_activity_at(), session.id))
            .map(ComposerSelection::from_session)
    }

    pub(super) fn workspace_default_selection(
        &self,
        index: usize,
        engine: Provider,
    ) -> ComposerSelection {
        self.workspace_latest_selection(index, Some(engine))
            .unwrap_or_else(|| self.default_selection(engine))
    }

    /// Inherit only model settings, never the old thread, transcript or permissions.
    /// Explicit composer choices belong to their workspace and take precedence.
    pub(super) fn prepare_workspace_session(
        &mut self,
        index: usize,
        provider: Provider,
        use_composer: bool,
    ) -> SessionRecord {
        let mut session = self.prepare_session_with_defaults(provider, false);
        if let Some(selection) = self.workspace_latest_selection(index, Some(provider)) {
            selection.apply(&mut session);
        }
        if use_composer && self.selected_workspace == Some(index) {
            session.permission = self.pending_permission;
            if let Some(selection) = self
                .pending_model_selection
                .as_ref()
                .filter(|selection| selection.engine == provider)
            {
                selection.clone().apply(&mut session);
            }
        }
        session
    }

    /// Build the exact selection for validation without creating an empty session
    /// or consuming the composer's pending model selection.
    pub(super) fn prepare_session(&mut self, provider: Provider) -> SessionRecord {
        self.prepare_session_with_defaults(provider, true)
    }

    pub(super) fn prepare_session_with_defaults(
        &mut self,
        provider: Provider,
        use_composer: bool,
    ) -> SessionRecord {
        let id = self.next_id;
        if provider != Provider::OpenCode {
            self.catalogs
                .insert(provider, self.store.load_model_catalog(provider));
        }
        let model = self
            .catalogs
            .get(&provider)
            .and_then(|catalog| catalog.current.clone());
        let mut session = SessionRecord {
            task_list: None,
            subagents: Default::default(),
            is_subagent: false,
            branching: Default::default(),
            transcript: Default::default(),
            id,
            provider,
            created_at: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            exit_code: None,
            title: conduit::i18n::text_static("files.new_session").into(),
            archived: false,
            pinned: false,
            native_id: None,
            model,
            messages: vec![],
            interrupted: false,
            channel: Default::default(),
            reasoning_effort: ReasoningEffort::for_provider(provider),
            opencode: Default::default(),
            permission: if use_composer {
                self.pending_permission
            } else {
                self.store.ui.default_session_permission
            },
            usage: Usage::default(),
        };
        if self.store.session_defaults.contains_key(&provider) {
            self.default_selection(provider).apply(&mut session);
        }
        if use_composer
            && let Some(selection) = self
                .pending_model_selection
                .as_ref()
                .filter(|s| s.engine == provider)
        {
            selection.clone().apply(&mut session);
        }
        session
    }

    pub(super) fn select_created_session(&mut self, index: usize, id: u64, provider: Provider) {
        self.pending_permission = self.store.ui.default_session_permission;
        self.next_id = self.next_id.max(id + 1);
        self.collapsed_workspaces
            .remove(&self.store.workspaces[index].path);
        self.selected_workspace = Some(index);
        self.usage_ui.active = None;
        self.github_ui.active = None;
        self.active_file = None;
        self.active_diff = None;
        self.selected_session = Some(id);
        if self
            .pending_model_selection
            .as_ref()
            .is_some_and(|s| s.engine == provider)
        {
            self.pending_model_selection = None;
        }
        self.sidebar
            .invalidate_workspace(&self.store.workspaces[index].path);
        self.push_tab(id);
        self.new_session_provider = provider;
        self.store.ui.last_provider = Some(provider);
    }

    pub(super) fn remember_provider(&mut self, provider: Provider) {
        if self.store.ui.last_provider != Some(provider) {
            self.store.ui.last_provider = Some(provider);
            self.persist();
        }
    }

    /// Daily session counts across every workspace for the last `weeks * 7`
    /// days, anchored to today's local date. Buckets use the local timezone so
    /// a session made just after midnight lands on the same day the user sees.
    pub(super) fn session_activity(&self, weeks: usize) -> (chrono::NaiveDate, Vec<u32>) {
        let today = Local::now().date_naive();
        let days = weeks * 7;
        let start_day = today - chrono::Duration::days((days - 1) as i64);
        let mut counts = vec![0u32; days];
        for workspace in &self.store.workspaces {
            for session in workspace.visible_sessions() {
                if session.created_at == 0 {
                    continue;
                }
                let Some(created) = DateTime::from_timestamp(session.created_at as i64, 0) else {
                    continue;
                };
                let day = created.with_timezone(&Local).date_naive();
                let offset = (day - start_day).num_days();
                if (0..days as i64).contains(&offset) {
                    counts[offset as usize] += 1;
                }
            }
        }
        (today, counts)
    }

    pub(super) fn heatmap_cell_color(count: u32, max: u32) -> u32 {
        if count == 0 || max == 0 {
            return palette().surface;
        }
        let base = palette().surface_hover;
        let accent = palette().diff_add_text;
        let ratio = 0.25 + 0.75 * (count as f32 / max as f32);
        let mix = |a: u32, b: u32, t: f32| -> u8 { (a as f32 + (b as f32 - a as f32) * t) as u8 };
        let r = mix(base >> 16 & 0xff, accent >> 16 & 0xff, ratio);
        let g = mix(base >> 8 & 0xff, accent >> 8 & 0xff, ratio);
        let b = mix(base & 0xff, accent & 0xff, ratio);
        ((r as u32) << 16) | ((g as u32) << 8) | b as u32
    }

    /// Activity heatmap shown in place of the chat while no workspace is
    /// selected: 7 rows (weekdays) by trailing weeks, newest column last.
    pub(super) fn session_heatmap(&self, weeks: usize, cx: &mut Context<Self>) -> AnyElement {
        const WEEKDAYS: [&str; 7] = ["一", "二", "三", "四", "五", "六", "日"];
        let (today, counts) = self.session_activity(weeks);
        let start_day = today - chrono::Duration::days((weeks * 7 - 1) as i64);
        let total: u32 = counts.iter().sum();
        let max = counts.iter().copied().max().unwrap_or(0);

        let mut grid = h_flex().gap(px(3.));
        for week in 0..weeks {
            let mut column = v_flex().gap(px(3.));
            for weekday in 0..7 {
                let index = week * 7 + weekday;
                let count = counts[index];
                let day = start_day + chrono::Duration::days(index as i64);
                let label: SharedString = conduit::i18n::format(
                    "sessions.sessions",
                    &[
                        ("arg0", format!("{}", day.format("%Y-%m-%d"))),
                        ("arg1", format!("{}", count)),
                    ],
                )
                .into();
                column = column.child(
                    div()
                        .id(("heatmap-cell", index))
                        .w(px(24.))
                        .h(px(12.))
                        .rounded(px(3.))
                        .bg(rgb(Self::heatmap_cell_color(count, max)))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .when(day > today, |cell| cell.opacity(0.25))
                        .tooltip(move |window, cx| {
                            gpui_kit::component::tooltip::Tooltip::new(label.clone())
                                .build(window, cx)
                        }),
                );
            }
            grid = grid.child(column);
        }

        let mut weekday_labels = v_flex().gap(px(3.)).pt(px(0.));
        for weekday in WEEKDAYS {
            weekday_labels = weekday_labels.child(
                div()
                    .h(px(12.))
                    .text_size(ui_text_size(9.))
                    .text_color(rgb(palette().faint))
                    .child(conduit::i18n::source(weekday)),
            );
        }

        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_5()
            .py_20()
            .child(
                div()
                    .text_size(ui_text_size(30.))
                    .font_semibold()
                    .text_color(rgb(palette().text))
                    .child(conduit::i18n::text_static(
                        "sessions.connect_a_local_workspace",
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("welcome-add-workspace")
                            .label(conduit::i18n::text_static("sessions.add_workspace"))
                            .primary()
                            .disabled(!self.writable || self.closing)
                            .on_click(cx.listener(Self::add_workspace)),
                    )
                    .child(
                        Button::new("welcome-engine-settings")
                            .label(conduit::i18n::text_static("sessions.check_ai_engines"))
                            .secondary()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_engine_settings(window, cx)
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(conduit::i18n::format(
                                "sessions.sessions_in_the_last_weeks",
                                &[
                                    ("weeks", format!("{}", weeks)),
                                    ("total", format!("{}", total)),
                                ],
                            )),
                    )
                    .child(h_flex().gap_2().child(weekday_labels).child(grid)),
            )
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .text_color(rgb(palette().faint))
                    .child(conduit::i18n::text_static(
                        "sessions.the_selected_directory_is_used_as_the",
                    )),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod empty_session_cleanup_tests {
    use super::{EMPTY_SESSION_RETENTION_SECS, eligible_for_empty_session_cleanup};
    use crate::domain::SessionRecord;

    fn empty_session(created_at: u64) -> SessionRecord {
        serde_json::from_value(serde_json::json!({
            "id": 1,
            "provider": "Claude",
            "created_at": created_at,
            "title": "New session"
        }))
        .unwrap()
    }

    #[test]
    fn cleanup_requires_a_full_day_and_preserves_native_sessions() {
        let _locale = crate::test_support::chinese();
        let created_at = 10;
        let session = empty_session(created_at);
        assert!(!eligible_for_empty_session_cleanup(
            &session,
            created_at + EMPTY_SESSION_RETENTION_SECS - 1
        ));
        assert!(eligible_for_empty_session_cleanup(
            &session,
            created_at + EMPTY_SESSION_RETENTION_SECS
        ));
        assert!(!eligible_for_empty_session_cleanup(&session, 0));

        let mut native = session;
        native.native_id = Some("native-thread".into());
        assert!(!eligible_for_empty_session_cleanup(
            &native,
            created_at + EMPTY_SESSION_RETENTION_SECS
        ));
    }
}
