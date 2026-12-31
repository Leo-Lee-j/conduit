//! Composer interaction and application bridge for source-owned chat commands.
use super::*;
use crate::commands::{
    self as core, Catalog, CommandContext, CommandId, Descriptor, Execution, HostAction, Query,
    RequestIntent, TurnInput,
};
use std::hash::{Hash, Hasher};

mod extensions;

#[derive(Default)]
pub(super) struct ChatCommands {
    pub catalog: Catalog,
    executables: HashMap<Provider, (Option<PathBuf>, u64)>,
    pub(super) editor: CommandEditor,
}

#[derive(Default)]
pub(super) struct CommandEditor {
    active: Option<(CommandContext, Query)>,
    dismissed: Option<(CommandContext, Query)>,
    results: Vec<Descriptor>,
    selected: Option<CommandId>,
    accepted: Option<(CommandContext, Descriptor)>,
    scroll: ScrollHandle,
}

impl std::ops::Deref for ChatCommands {
    type Target = CommandEditor;
    fn deref(&self) -> &Self::Target {
        &self.editor
    }
}

impl std::ops::DerefMut for ChatCommands {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.editor
    }
}

impl ConduitApp {
    /// Called only at launch validation. Composer queries use this cached identity.
    pub(super) fn remember_command_executable(
        &mut self,
        provider: Provider,
        path: &Path,
    ) -> Result<(), String> {
        let metadata =
            std::fs::metadata(path).map_err(|_| conduit::i18n::text("commands.stale"))?;
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        path.canonicalize()
            .map_err(|_| conduit::i18n::text("commands.stale"))?
            .hash(&mut hash);
        metadata.len().hash(&mut hash);
        metadata.modified().ok().hash(&mut hash);
        self.chat_commands.executables.insert(
            provider,
            (
                self.store.cli.path(provider).map(Path::to_path_buf),
                hash.finish(),
            ),
        );
        Ok(())
    }

    pub(super) fn command_context_for(
        &self,
        index: usize,
        target: Option<u64>,
        provider: Provider,
    ) -> Option<CommandContext> {
        let workspace = self.store.workspaces.get(index)?;
        let session = target.and_then(|id| workspace.sessions.iter().find(|s| s.id == id));
        if target.is_some() && session.is_none() {
            return None;
        }
        let provider = session.map_or(provider, |s| s.provider);
        let selection = session
            .map(ComposerSelection::from_session)
            .unwrap_or_else(|| {
                self.composer_selection(self.composer_session().unwrap_or_default())
            });
        let permission = session.map_or(self.composer_permission(), |s| s.permission);
        // Only hash in-memory configuration here: typing and repainting do no I/O.
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        serde_json::to_vec(&(
            self.store.cli.path(provider),
            self.store.cli.enabled(provider),
            &self.store.providers,
            &selection.channel,
            &selection.model,
            selection.effort,
            &selection.opencode.variant,
            permission,
        ))
        .ok()?
        .hash(&mut hash);
        self.diagnostics.get(&provider).hash(&mut hash);
        self.chat_commands
            .executables
            .get(&provider)
            .filter(|(configured, _)| configured.as_deref() == self.store.cli.path(provider))
            .map(|(_, identity)| identity)
            .hash(&mut hash);
        let engine = provider.descriptor();
        let execution_workspace = target
            .and_then(|id| self.store.design.conversation_owner(id))
            .and_then(|project| {
                project
                    .working_directory(Store::path().parent().unwrap())
                    .ok()
            })
            .unwrap_or_else(|| workspace.path.clone());
        Some(CommandContext {
            workspace: execution_workspace,
            session: target,
            native_id: session.and_then(|s| s.native_id.clone()),
            source: engine.commands.map_or(engine.id, |source| source.id).into(),
            registration: engine.commands.map_or(0, |source| source.registration),
            configuration: hash.finish(),
        })
    }

    fn chat_command_context(&self) -> Option<CommandContext> {
        if self.composer_read_only() {
            return None;
        }
        self.command_context_for(
            self.composer_workspace()?,
            self.send_target(true),
            self.composer_provider(),
        )
    }

    pub(super) fn session_command_context(&self, id: u64) -> Option<CommandContext> {
        let index = self
            .store
            .workspaces
            .iter()
            .position(|w| w.sessions.iter().any(|s| s.id == id))?;
        self.command_context_for(index, Some(id), self.session(id)?.provider)
    }

    fn chat_command_query(&self, cx: &App) -> Option<(CommandContext, Query)> {
        if self.closing || !self.writable {
            return None;
        }
        let input = self.composer_input().read(cx);
        Some((
            self.chat_command_context()?,
            core::query_at(&input.value(), input.selected_range())?,
        ))
    }

    fn command_items(&self, context: &CommandContext) -> Vec<Descriptor> {
        let mut items = core::host_commands();
        for item in &mut items {
            if let Execution::Host(action) = item.execution {
                item.unavailable = self.host_chat_command_unavailable(action, context);
            }
        }
        let builtins = core::Source::for_context(context)
            .map(|source| (source.builtins)())
            .unwrap_or_default();
        if let Some(snapshot) = self.chat_commands.catalog.get(context) {
            items.extend(
                snapshot
                    .commands
                    .iter()
                    .filter(|item| !builtins.iter().any(|b| b.id == item.id))
                    .cloned(),
            );
        }
        items.extend(builtins.into_iter().map(|mut item| {
            if item.unavailable.is_none() && context.native_id.is_none() {
                item.unavailable = Some(conduit::i18n::text("commands.requires_session"));
            }
            item
        }));
        items
    }

    fn host_chat_command_unavailable(
        &self,
        action: HostAction,
        context: &CommandContext,
    ) -> Option<String> {
        if matches!(
            action,
            HostAction::NewChat
                | HostAction::Settings
                | HostAction::Help
                | HostAction::Skill
                | HostAction::Mcp
        ) {
            return None;
        }
        let Some(id) = context.session.filter(|id| self.session(*id).is_some()) else {
            return Some(conduit::i18n::text("commands.requires_session"));
        };
        if action == HostAction::Stop {
            match self.session_control.runs.get(&id) {
                None => return Some(conduit::i18n::text("commands.nothing_running")),
                Some(run) if run.runtime.is_cancelled() => {
                    return Some(conduit::i18n::text("commands.stopping"));
                }
                Some(_) => {}
            }
        }
        None
    }

    pub(super) fn host_chat_command_ready(&self, cx: &App) -> bool {
        if self.composer_save_pending() {
            return false;
        }
        let text = self.composer_input().read(cx).value();
        let Some(query) = core::parse(&text) else {
            return false;
        };
        let Ok(Some((command, _))) = self.prepare_chat_submission(&text, &query) else {
            return false;
        };
        let Execution::Host(action) = command.execution else {
            return false;
        };
        command.unavailable.is_none()
            && command.accepts(&text[query.range.end..])
            && (action.preserves_attachments()
                || self
                    .current_files()
                    .is_none_or(|files| files.references.is_empty()))
    }

    /// Help replaces the command with a fresh query; other successful actions
    /// consume only the captured draft, using the existing composer guard.
    fn execute_host_chat_command(
        &mut self,
        action: HostAction,
        context: &CommandContext,
        arguments: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match (action, context.session) {
            (HostAction::Help, _) => {
                self.chat_commands.editor = CommandEditor::default();
                self.composer_input().update(cx, |input, cx| {
                    input.set_value("/", window, cx);
                    input.set_selected_range(1..1, cx);
                    input.focus_handle(cx).focus(window, cx);
                });
                self.refresh_chat_commands(cx);
                return false;
            }
            (HostAction::NewChat, _) => self.new_composer_session(window, cx),
            (HostAction::Settings, _) => self.open_settings(window, cx),
            (HostAction::Skill | HostAction::Mcp, _) => {
                let kind = if action == HostAction::Skill {
                    crate::extensions::Kind::Skill
                } else {
                    crate::extensions::Kind::Mcp
                };
                let context = self.chat_extension_context(context);
                let probe = crate::extensions::Probe::start(context.clone());
                extensions::show(context, kind, probe, window, cx);
            }
            (HostAction::Stop, Some(id)) => {
                self.stop_session_run(id);
            }
            (HostAction::Rename, Some(id)) => {
                let title = arguments.trim();
                if title.is_empty() {
                    self.open_rename_dialog(id, window, cx);
                } else if title.chars().any(char::is_control) {
                    self.notify_composer_warning(
                        conduit::i18n::text("commands.rename_single_line"),
                        cx,
                    );
                    return false;
                } else {
                    self.set_session_title(id, title);
                    self.persist();
                }
            }
            (HostAction::Pin | HostAction::Unpin, Some(id)) => {
                let pinned = action == HostAction::Pin;
                if self
                    .session(id)
                    .is_some_and(|session| session.pinned != pinned)
                {
                    self.toggle_pin(id, cx);
                }
            }
            (_, None) => return false,
        }
        true
    }

    pub(super) fn refresh_chat_commands(&mut self, cx: &mut Context<Self>) {
        let query = self.chat_command_query(cx);
        if query != self.chat_commands.dismissed {
            self.chat_commands.dismissed = None;
        }
        let active = query.filter(|query| Some(query) != self.chat_commands.dismissed.as_ref());
        let results = active
            .as_ref()
            .map(|(context, query)| core::filter(self.command_items(context), &query.name))
            .unwrap_or_default();
        let query_changed = active != self.chat_commands.active;
        let changed = query_changed || results != self.chat_commands.results;
        self.chat_commands.active = active;
        self.chat_commands.results = results;
        if query_changed
            || !self
                .chat_commands
                .results
                .iter()
                .any(|item| Some(&item.id) == self.chat_commands.selected.as_ref())
        {
            self.chat_commands.selected = self
                .chat_commands
                .results
                .first()
                .map(|item| item.id.clone());
        }
        if changed
            && let Some(index) = self
                .chat_commands
                .results
                .iter()
                .position(|item| Some(&item.id) == self.chat_commands.selected.as_ref())
        {
            self.chat_commands.scroll.scroll_to_item(index);
        }
        if let Some((_, accepted)) = &self.chat_commands.accepted
            && core::parse(&self.composer_input().read(cx).value())
                .is_none_or(|query| !accepted.matches_name(&query.name))
        {
            self.chat_commands.accepted = None;
        }
        if changed {
            cx.notify();
        }
    }

    pub(super) fn chat_commands_open(&self, window: &Window, cx: &App) -> bool {
        !self.chat_commands.results.is_empty() && self.chat_command_menu_open(window, cx)
    }

    pub(super) fn chat_command_menu_open(&self, window: &Window, cx: &App) -> bool {
        self.chat_commands.active.is_some()
            && self.chat_commands.active == self.chat_command_query(cx)
            && self
                .composer_input()
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
    }

    pub(super) fn dismiss_chat_commands(&mut self, cx: &mut Context<Self>) {
        self.chat_commands.dismissed = self.chat_commands.active.take();
        cx.notify();
    }

    pub(super) fn move_chat_command(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer_is_composing(window, cx) {
            return;
        }
        let items = &self.chat_commands.results;
        if items.is_empty() {
            return;
        }
        let index = items
            .iter()
            .position(|item| Some(&item.id) == self.chat_commands.selected.as_ref())
            .unwrap_or(0);
        let next = (index as isize + delta).rem_euclid(items.len() as isize) as usize;
        self.chat_commands.selected = Some(items[next].id.clone());
        self.chat_commands.scroll.scroll_to_item(next);
        cx.notify();
    }

    pub(super) fn accept_chat_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.composer_is_composing(window, cx) {
            return false;
        }
        let Some((context, query)) = self.chat_commands.active.clone() else {
            return false;
        };
        if Some((context.clone(), query.clone())) != self.chat_command_query(cx) {
            return false;
        }
        let Some(item) = self
            .chat_commands
            .results
            .iter()
            .find(|item| Some(&item.id) == self.chat_commands.selected.as_ref())
            .cloned()
        else {
            return false;
        };
        let (text, caret) = core::complete(&self.composer_input().read(cx).value(), &query, &item);
        self.chat_commands.accepted = Some((context, item));
        self.dismiss_chat_commands(cx);
        self.composer_input().update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.set_selected_range(caret..caret, cx);
        });
        cx.notify();
        true
    }

    /// True means this submission is owned by the command path, including errors.
    pub(super) fn submit_chat_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.composer_read_only() {
            return true;
        }
        let text = self.composer_input().read(cx).value().to_string();
        let Some(query) = core::parse(&text) else {
            return false;
        };
        let result = self.prepare_chat_submission(&text, &query);
        match result {
            Ok(None) => return false,
            Ok(Some((command, context))) => {
                let preserve_attachments = matches!(
                    command.execution,
                    Execution::Host(action) if action.preserves_attachments()
                );
                if self
                    .current_files()
                    .is_some_and(|files| !files.references.is_empty())
                    && !preserve_attachments
                {
                    self.notify_composer_warning(conduit::i18n::text("commands.attachments"), cx);
                } else if let Some(reason) = &command.unavailable {
                    self.notify_composer_warning(reason.clone(), cx);
                } else if !command.accepts(&text[query.range.end..]) {
                    self.notify_composer_warning(conduit::i18n::text("commands.arguments"), cx);
                } else {
                    match command.execution {
                        Execution::Host(action) => {
                            let sent = self.sent_composer(cx);
                            if self.execute_host_chat_command(
                                action,
                                &context,
                                &text[query.range.end..],
                                window,
                                cx,
                            ) {
                                if let Some(mut sent) = sent {
                                    sent.preserve_attachments = preserve_attachments;
                                    self.clear_saved_composer(&sent, window, cx);
                                }
                                self.chat_commands.accepted = None;
                                self.dismiss_chat_commands(cx);
                            }
                        }
                        Execution::Engine => {
                            match self.prepare_engine_chat_command(&context, &command, text.clone())
                            {
                                Ok(call) => {
                                    self.send_input(
                                        TurnInput {
                                            images: Vec::new(),
                                            text,
                                            intent: RequestIntent::Command(Box::new(call)),
                                        },
                                        true,
                                        window,
                                        cx,
                                    );
                                }
                                Err(error) => self.notify_composer_warning(error, cx),
                            }
                        }
                    }
                }
            }
            Err(error) => self.notify_composer_warning(error, cx),
        }
        cx.notify();
        true
    }

    fn prepare_engine_chat_command(
        &mut self,
        context: &CommandContext,
        command: &Descriptor,
        text: String,
    ) -> Result<core::CommandCall, String> {
        if self.chat_command_context().as_ref() != Some(context) {
            return Err(conduit::i18n::text("commands.stale"));
        }
        // Static operations can be used immediately after restoring a session.
        // Capture the executable before minting their call, then the existing
        // launch/save checks can detect replacements as usual.
        if core::Source::for_context(context)
            .is_some_and(|source| (source.builtins)().contains(command))
        {
            let provider = self.composer_provider();
            let captured =
                self.chat_commands
                    .executables
                    .get(&provider)
                    .is_some_and(|(configured, _)| {
                        configured.as_deref() == self.store.cli.path(provider)
                    });
            if !captured {
                let executable = cli::resolve_for_launch(provider, &self.store.cli)
                    .map_err(|error| format!("{error:#}"))?
                    .path;
                self.remember_command_executable(provider, &executable)?;
                let current = self
                    .chat_command_context()
                    .ok_or_else(|| conduit::i18n::text("commands.stale"))?;
                // A busy/save gate may retain this completed draft for retry.
                if let Some((accepted, item)) = &mut self.chat_commands.accepted
                    && *accepted == *context
                    && *item == *command
                {
                    *accepted = current.clone();
                }
                return self.chat_commands.catalog.prepare(&current, command, text);
            }
        }
        self.chat_commands.catalog.prepare(context, command, text)
    }

    fn prepare_chat_submission(
        &self,
        text: &str,
        query: &Query,
    ) -> Result<Option<(Descriptor, CommandContext)>, String> {
        let context = self
            .chat_command_context()
            .ok_or_else(|| conduit::i18n::text("commands.stale"))?;
        let mut command = if let Some((captured, item)) = &self.chat_commands.accepted
            && item.matches_name(&query.name)
        {
            if captured != &context {
                return Err(conduit::i18n::text("commands.stale"));
            }
            item.clone()
        } else {
            let mut exact = self
                .command_items(&context)
                .into_iter()
                .filter(|item| item.matches_name(&query.name));
            let Some(command) = exact.next() else {
                return Ok(None);
            };
            if exact.next().is_some() {
                return Err(conduit::i18n::text("commands.ambiguous"));
            }
            command
        };
        if text.len() > core::MAX_INPUT_BYTES {
            return Err(conduit::i18n::text("commands.arguments"));
        }
        if let Execution::Host(action) = command.execution {
            // The run can finish or start after completion was accepted.
            command.unavailable = self.host_chat_command_unavailable(action, &context);
        }
        Ok(Some((command, context)))
    }

    fn connect_commands(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composer_is_composing(window, cx)
            || self.composer_provider().descriptor().commands.is_none()
        {
            return;
        }
        self.send_input(
            TurnInput {
                images: Vec::new(),
                text: conduit::i18n::text("commands.connecting"),
                intent: RequestIntent::Discover,
            },
            true,
            window,
            cx,
        );
    }

    pub(super) fn render_chat_commands(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let context = &self.chat_commands.active.as_ref().unwrap().0;
        let snapshot = self.chat_commands.catalog.get(context);
        let engine = self.composer_provider().descriptor();
        let busy = self.send_blocked(true);
        let state = if engine.commands.is_none() {
            conduit::i18n::text("commands.unsupported")
        } else if let Some(error) = snapshot.and_then(|s| s.error.clone()) {
            error
        } else if snapshot.is_some_and(|s| s.loading) {
            conduit::i18n::text("commands.loading")
        } else if snapshot.is_some_and(|s| s.loaded) && self.chat_commands.results.is_empty() {
            conduit::i18n::text("commands.no_match_keys")
        } else if snapshot.is_some_and(|s| s.loaded) {
            conduit::i18n::text("commands.keys")
        } else {
            conduit::i18n::text("commands.needs_connection")
        };
        let rows = self
            .chat_commands
            .results
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let selected = Some(&item.id) == self.chat_commands.selected.as_ref();
                let id = item.id.clone();
                let hint = match &item.arguments {
                    core::Arguments::None => String::new(),
                    core::Arguments::TailText { hint, .. } if !hint.is_empty() => hint.clone(),
                    _ => conduit::i18n::text("commands.optional_arguments"),
                };
                let unavailable = if item.execution == Execution::Engine {
                    busy
                } else {
                    None
                };
                let detail = item
                    .unavailable
                    .clone()
                    .or_else(|| unavailable.map(str::to_owned))
                    .unwrap_or_else(|| item.summary.clone());
                let label = format!("/{}  {} · {}", item.name, hint, item.id.source);
                v_flex()
                    .id(("chat-command", index))
                    .role(Role::ListBoxOption)
                    .aria_label(format!("{label}. {detail}"))
                    .debug_selector(move || format!("chat-command-{index}"))
                    .min_w_0()
                    .w_full()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(rgb(palette().surface_hover)))
                    .hover(|row| row.bg(rgb(palette().surface_hover)))
                    .child(div().truncate().text_size(ui_text_size(12.)).child(label))
                    .child(
                        div()
                            .truncate()
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(palette().muted))
                            .child(detail.clone()),
                    )
                    .tooltip(move |window, cx| {
                        gpui_kit::component::tooltip::Tooltip::new(detail.clone()).build(window, cx)
                    })
                    .on_click(self.composer_listener(cx, move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.chat_commands.selected = Some(id.clone());
                        this.accept_chat_command(window, cx);
                    }))
            });
        let menu = v_flex()
            .id("chat-command-menu")
            .debug_selector(|| "chat-command-menu".into())
            .role(Role::ListBox)
            .aria_label(conduit::i18n::text_static("commands.title"))
            .w((window.viewport_size().width - px(32.)).min(px(540.)))
            .min_w_0()
            .p_1()
            .gap_1()
            .rounded(px(12.))
            .border_1()
            .border_color(rgb(palette().border))
            .bg(rgb(palette().surface_strong))
            .text_color(rgb(palette().text))
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_mouse_down_out(
                self.composer_listener(cx, |this, _, _, cx| this.dismiss_chat_commands(cx)),
            )
            .child(
                div()
                    .px_2()
                    .text_size(ui_text_size(12.))
                    .child(conduit::i18n::text_static("commands.title")),
            )
            .when(self.chat_commands.results.is_empty(), |menu| {
                menu.child(
                    div()
                        .debug_selector(|| "chat-command-empty".into())
                        .px_2()
                        .py_2()
                        .text_size(ui_text_size(12.))
                        .child(conduit::i18n::text_static("commands.no_matches")),
                )
            })
            .child(
                v_flex()
                    .id("chat-command-rows")
                    .max_h((window.viewport_size().height * 0.4).min(px(260.)))
                    .overflow_y_scroll()
                    .track_scroll(&self.chat_commands.scroll)
                    .children(rows),
            )
            .child(
                div()
                    .px_2()
                    .text_size(ui_text_size(11.))
                    .text_color(rgb(palette().muted))
                    .child(state),
            )
            .when(engine.commands.is_some(), |menu| {
                menu.child(
                    Button::new("connect-chat-commands")
                        .debug_selector(|| "connect-chat-commands".into())
                        .ghost()
                        .small()
                        .label(conduit::i18n::text_static("commands.connect"))
                        .disabled(busy.is_some())
                        .on_click(self.composer_listener(cx, |this, _, window, cx| {
                            cx.stop_propagation();
                            this.connect_commands(window, cx);
                        })),
                )
            });
        deferred(
            gpui_kit::base::Positioner::side(
                self.composer_input()
                    .read(cx)
                    .cursor_layout()
                    .map(|(mut bounds, _)| {
                        bounds.origin.y += self.composer_input().read(cx).scroll_offset().y;
                        bounds
                    })
                    .unwrap_or_default(),
            )
            .placement(gpui_kit::base::Placement::Top)
            .align(gpui_kit::base::Align::Start)
            .offset(px(8.))
            .margin(px(8.))
            .occlude()
            .child(menu),
        )
        .with_priority(gpui_kit::base::POPUP_PRIORITY)
        .into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
