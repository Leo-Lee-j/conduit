use super::*;
use crate::run_configs::{Key as RunKey, RunConfig};
use crate::terminal::{RunState, Runtime, ShellProfile};
use conduit::plugins::context::WorkspaceKey;
use gpui_kit::component::badge::Badge;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;
mod view;

struct Session {
    id: u64,
    workspace: WorkspaceKey,
    source: Source,
    runtime: Arc<Runtime>,
    view: Entity<view::TerminalView>,
    last_state: RunState,
    close_requested: bool,
    restart_requested: bool,
    last_ready: bool,
}

#[derive(Clone)]
enum Source {
    Shell(ShellProfile),
    Remote(crate::environments::Environment),
    Run {
        key: RunKey,
        name: String,
        candidate: Option<Box<RunConfig>>,
    },
}

impl Source {
    fn title(&self) -> &str {
        match self {
            Self::Shell(profile) => profile.label(),
            Self::Remote(environment) => &environment.name,
            Self::Run { name, .. } => name,
        }
    }
    fn is_run(&self) -> bool {
        matches!(self, Self::Run { .. })
    }
}

fn run_runtime(config: RunConfig) -> Arc<Runtime> {
    Arc::new(Runtime::resolve_command(config.ready.clone(), move || {
        config.command()
    }))
}

fn terminal_exit_row(session: &Session) -> AnyElement {
    let colors = palette();
    let id = session.id;
    let state = session.runtime.state();
    let status = session.runtime.status_label(&state);
    let status_tooltip = status.clone();
    let title = session.source.title().to_owned();
    let title_tooltip = format!("{title} #{id}");
    let status_color = match state {
        RunState::CleanupFailed(_) => colors.danger_text,
        RunState::Starting | RunState::Stopping => colors.warning_text,
        _ => colors.activity_running,
    };
    h_flex()
        .id(("terminal-exit-row", id))
        .debug_selector(move || format!("terminal-exit-row-{id}"))
        .min_w_0()
        .h(px(28.))
        .flex_shrink_0()
        .pl_6()
        .pr_3()
        .gap_3()
        .text_size(ui_text_size(13.))
        .child(
            h_flex()
                .id(("terminal-exit-title", id))
                .flex_1()
                .min_w_0()
                .gap_2()
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(title_tooltip.clone())
                        .build(window, cx)
                })
                .child(
                    Icon::new(FullIconName::SquareTerminal)
                        .size(px(14.))
                        .text_color(rgb(colors.muted)),
                )
                .child(div().min_w_0().truncate().child(title))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(ui_text_size(11.))
                        .text_color(rgb(colors.muted))
                        .child(format!("#{id}")),
                ),
        )
        .child(
            h_flex()
                .id(("terminal-exit-status", id))
                .min_w_0()
                .max_w(relative(0.45))
                .gap_2()
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(status_tooltip.clone())
                        .build(window, cx)
                })
                .child(
                    div()
                        .size(px(6.))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(rgb(status_color)),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(colors.muted))
                        .child(status),
                ),
        )
        .into_any_element()
}

#[derive(Default)]
pub(super) struct TerminalUi {
    sessions: Vec<Session>,
    selected: HashMap<WorkspaceKey, u64>,
    next_id: u64,
    pub open: bool,
    maximized: bool,
    return_focus: Option<FocusHandle>,
    pub close_confirmed: bool,
    exit_dialog_open: bool,
    confirm_close: Option<u64>,
    feedback: Option<String>,
}
impl TerminalUi {
    pub fn forget_workspace(&mut self, path: &Path) {
        self.sessions.retain(|s| s.workspace.path() != path);
        self.selected.retain(|k, _| k.path() != path);
    }
    pub fn active(&self) -> bool {
        self.sessions.iter().any(|s| s.runtime.active())
    }
    pub fn workspace_busy(&self, path: &Path) -> bool {
        self.sessions
            .iter()
            .any(|s| s.workspace.path() == path && s.runtime.active())
    }
    pub fn stop_all(&mut self) {
        for s in &mut self.sessions {
            s.restart_requested = false;
            s.runtime.stop();
        }
    }
    pub fn cleanup_error(&self) -> Option<String> {
        self.sessions.iter().find_map(|s| match s.runtime.state() {
            RunState::CleanupFailed(e) => Some(e),
            _ => None,
        })
    }
    fn current(&self, path: &Path) -> Option<&Session> {
        let key = WorkspaceKey::from_host_path(path.into()).ok()?;
        let id = self.selected.get(&key)?;
        self.sessions
            .iter()
            .find(|s| s.id == *id && s.workspace == key)
    }
}

pub(super) fn init(cx: &mut App) {
    // Suppress global/composer actions while still delivering raw terminal keys.
    for key in [
        "ctrl-c",
        "ctrl-v",
        "ctrl-w",
        "ctrl-e",
        "ctrl-p",
        "ctrl-k",
        "ctrl-m",
        "ctrl-,",
        "ctrl-l",
        "ctrl-a",
        "ctrl-shift-c",
        "ctrl-shift-v",
        "shift-insert",
        "enter",
        "tab",
        "escape",
    ] {
        cx.bind_keys([KeyBinding::new(key, NoAction, Some("ConduitTerminal"))]);
    }
}
impl ConduitApp {
    pub(super) fn terminal_command(
        &mut self,
        create: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use conduit::plugins::builtins;
        self.sync_plugin_context();
        if let Some(command) = self.plugins.host_command(if create {
            builtins::NEW_TERMINAL
        } else {
            builtins::TOGGLE_TERMINAL
        }) {
            self.dispatch_plugin_command(&command, window, cx);
        }
    }
    fn terminal_key(&self) -> Option<WorkspaceKey> {
        WorkspaceKey::from_host_path(self.selected_workspace_path()?).ok()
    }
    pub(super) fn terminal_focused(&self, window: &Window, cx: &App) -> bool {
        self.selected_workspace_path()
            .and_then(|p| self.terminals.current(&p))
            .is_some_and(|s| s.view.read(cx).focus.is_focused(window))
    }
    fn remember_terminal_focus(&mut self, window: &Window, cx: &App) {
        let in_terminal = self
            .terminals
            .sessions
            .iter()
            .any(|s| s.view.read(cx).focus.is_focused(window));
        if !in_terminal {
            self.terminals.return_focus = window.focused(cx);
        }
    }
    pub(super) fn confirm_terminal_exit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.terminals.exit_dialog_open {
            return true;
        }
        if !self.terminals.active() || self.terminals.close_confirmed || self.updater.exiting {
            return false;
        }
        self.terminals.exit_dialog_open = true;
        let app = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, window, _| {
            let body = app.clone();
            let close = app.clone();
            let cancel = app.clone();
            let confirm = app.clone();
            dialog
                .title(
                    h_flex()
                        .gap_2()
                        .pr_6()
                        .text_size(ui_text_size(17.))
                        .line_height(px(24.))
                        .child(
                            Icon::new(FullIconName::CircleAlert)
                                .size(px(20.))
                                .text_color(rgb(palette().muted)),
                        )
                        .child(conduit::i18n::text_static(
                            "terminal.terminate_terminals_and_exit",
                        )),
                )
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(560.)))
                .p_5()
                .gap_4()
                .rounded(px(12.))
                .bg(rgb(palette().surface))
                .border_color(rgb(palette().border))
                .text_color(rgb(palette().text))
                .overlay_closable(false)
                // Enter in the dialog must not accidentally terminate running commands.
                .on_ok(|_, _, _| false)
                .on_close(move |_, _, cx| {
                    let _ = close.update(cx, |app, cx| {
                        app.terminals.exit_dialog_open = false;
                        cx.notify();
                    });
                })
                .content(move |content, window, cx| {
                    content
                        .min_h_0()
                        .gap_4()
                        .child(
                            div()
                                .text_size(ui_text_size(13.))
                                .line_height(relative(1.5))
                                .text_color(rgb(palette().muted))
                                .child(conduit::i18n::text_static(
                                    "terminal.terminals_are_still_running_exiting_terminates_all",
                                )),
                        )
                        .when_some(body.upgrade(), |content, app| {
                            content.child(app.read(cx).terminal_exit_list(window))
                        })
                })
                .footer(
                    h_flex()
                        .w_full()
                        .pt_3()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("terminal-exit-cancel")
                                .debug_selector(|| "terminal-exit-cancel".into())
                                .outline()
                                .h(px(32.))
                                .min_w(px(80.))
                                .label(conduit::i18n::text_static("terminal.cancel_exit"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = cancel.update(cx, |app, cx| {
                                        app.terminals.exit_dialog_open = false;
                                        cx.notify();
                                    });
                                }),
                        )
                        .child(
                            Button::new("terminal-exit-confirm")
                                .debug_selector(|| "terminal-exit-confirm".into())
                                .danger()
                                .h(px(32.))
                                .min_w(px(112.))
                                .label(conduit::i18n::text_static("terminal.force_close"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = confirm.update(cx, |app, cx| {
                                        app.terminals.exit_dialog_open = false;
                                        app.terminals.close_confirmed = true;
                                        app.request_close(window, cx);
                                    });
                                }),
                        ),
                )
        });
        true
    }

    fn terminal_exit_list(&self, window: &Window) -> AnyElement {
        let mut groups: Vec<(&WorkspaceKey, Vec<&Session>)> = Vec::new();
        for session in self
            .terminals
            .sessions
            .iter()
            .filter(|s| s.runtime.active())
        {
            if let Some((_, sessions)) = groups
                .iter_mut()
                .find(|(key, _)| **key == session.workspace)
            {
                sessions.push(session);
            } else {
                groups.push((&session.workspace, vec![session]));
            }
        }
        let colors = palette();
        let count: usize = groups.iter().map(|(_, sessions)| sessions.len()).sum();
        let summary = conduit::i18n::format(
            "terminal.exit_summary",
            &[
                ("workspaces", groups.len().to_string()),
                ("terminals", count.to_string()),
            ],
        );
        // The viewport must have its own height: a percentage-sized scroll
        // area inside an auto-sized dialog can otherwise collapse to zero.
        let content_height = if groups.is_empty() {
            52.
        } else {
            count as f32 * 28.
                + groups.len() as f32 * 60.
                + groups.len().saturating_sub(1) as f32
                + 2.
        };
        let list_height = px(content_height)
            .min((window.viewport_size().height - px(272.)).clamp(px(64.), px(360.)));
        let list = v_flex()
            .id("terminal-exit-scroll")
            .h_full()
            .min_h_0()
            .min_w_0()
            .overflow_y_scrollbar()
            .when(groups.is_empty(), |list| {
                list.child(
                    div()
                        .p_4()
                        .text_size(ui_text_size(13.))
                        .text_color(rgb(colors.muted))
                        .child(conduit::i18n::text_static("terminal.all_stopped")),
                )
            })
            .children(
                groups
                    .into_iter()
                    .enumerate()
                    .map(|(index, (key, sessions))| {
                        let path = display_path(key.path());
                        let name = self
                            .store
                            .workspaces
                            .iter()
                            .find(|workspace| workspace.path == key.path())
                            .map(|workspace| workspace.name())
                            .unwrap_or_else(|| path.clone());
                        let first_id = sessions[0].id;
                        let tooltip_path = path.clone();
                        let count = conduit::i18n::format(
                            "terminal.exit_workspace_count",
                            &[("count", sessions.len().to_string())],
                        );
                        v_flex()
                            .min_w_0()
                            .flex_shrink_0()
                            .when(index > 0, |group| {
                                group.border_t_1().border_color(rgb(colors.border))
                            })
                            .debug_selector(move || format!("terminal-exit-workspace-{first_id}"))
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .px_3()
                                    .py_2()
                                    .gap_2()
                                    .bg(rgb(colors.surface_strong))
                                    .child(
                                        Icon::new(FullIconName::Folder)
                                            .size(px(16.))
                                            .text_color(rgb(colors.muted)),
                                    )
                                    .child(
                                        v_flex()
                                            .id(("terminal-exit-path", first_id))
                                            .flex_1()
                                            .min_w_0()
                                            .tooltip(move |window, cx| {
                                                gpui_kit::component::tooltip::Tooltip::new(
                                                    tooltip_path.clone(),
                                                )
                                                .build(window, cx)
                                            })
                                            .child(
                                                h_flex()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .truncate()
                                                            .text_size(ui_text_size(13.))
                                                            .line_height(px(20.))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .child(name),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(ui_text_size(11.))
                                                            .text_color(rgb(colors.muted))
                                                            .child(count),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(ui_text_size(11.))
                                                    .line_height(px(16.))
                                                    .text_color(rgb(colors.muted))
                                                    .child(path),
                                            ),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .py_1()
                                    .children(sessions.into_iter().map(terminal_exit_row)),
                            )
                    }),
            );
        v_flex()
            .min_h_0()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(colors.muted))
                    .child(summary),
            )
            .child(
                v_flex()
                    .debug_selector(|| "terminal-exit-list".into())
                    .h(list_height)
                    .min_h_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(rgb(colors.border))
                    .bg(rgb(colors.canvas))
                    .overflow_hidden()
                    .child(list),
            )
            .into_any_element()
    }
    pub(super) fn new_terminal(
        &mut self,
        profile: ShellProfile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.launch_terminal(Source::Shell(profile), None, window, cx);
    }

    pub(super) fn environment_terminal(
        &mut self,
        environment: crate::environments::Environment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.writable
            || self.closing
            || self.updater.preparing()
            || self.selected_workspace_path().as_ref() != Some(&environment.workspace)
        {
            return Err(conduit::i18n::text("workflow.unavailable"));
        }
        let workspace = environment.workspace.clone();
        if !self.launch_terminal(Source::Remote(environment), None, window, cx) {
            return Err(self
                .terminals
                .feedback
                .clone()
                .unwrap_or_else(|| conduit::i18n::text("workflow.unavailable")));
        }
        window.close_dialog(cx);
        // Dismissal restores dialog focus; the new terminal must receive keyboard input.
        if let Some(session) = self.terminals.current(&workspace) {
            session.view.read(cx).focus.clone().focus(window, cx);
        }
        Ok(())
    }

    fn launch_terminal(
        &mut self,
        source: Source,
        run: Option<RunConfig>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.writable || self.closing || self.updater.preparing() {
            return false;
        }
        let Some(key) = self.terminal_key() else {
            self.terminals.feedback = Some(
                conduit::i18n::text_static("terminal.select_a_workspace_to_open_a_terminal").into(),
            );
            self.terminals.open = true;
            cx.notify();
            return false;
        };
        let is_run = source.is_run();
        let (global_limit, workspace_limit) = if is_run { (12, 6) } else { (8, 4) };
        let same_kind = || {
            self.terminals
                .sessions
                .iter()
                .filter(|s| s.source.is_run() == is_run)
        };
        if same_kind().count() >= global_limit
            || same_kind().filter(|s| s.workspace == key).count() >= workspace_limit
        {
            self.terminals.feedback = Some(
                conduit::i18n::text_static(if is_run {
                    "run_configs.terminal_limit"
                } else {
                    "terminal.up_to_4_terminals_per_workspace_and"
                })
                .into(),
            );
            self.terminals.open = true;
            cx.notify();
            return false;
        }
        self.remember_terminal_focus(window, cx);
        self.terminals.close_confirmed = false;
        self.terminals.next_id += 1;
        let id = self.terminals.next_id;
        let runtime = match &source {
            Source::Remote(environment) => match environment.command() {
                Ok((exe, args)) => {
                    Arc::new(Runtime::command(exe, args, key.path().into(), Vec::new()))
                }
                Err(error) => {
                    self.terminals.feedback = Some(format!("{error:#}"));
                    self.terminals.open = true;
                    cx.notify();
                    return false;
                }
            },
            Source::Shell(profile) => Arc::new(Runtime::start(*profile, key.path().into())),
            Source::Run { .. } => run_runtime(run.expect("run configuration for new tab")),
        };
        let view = cx.new(|cx| view::TerminalView::new(runtime.clone(), cx));
        view.read(cx).focus.clone().focus(window, cx);
        self.terminals.selected.insert(key.clone(), id);
        self.terminals.sessions.push(Session {
            id,
            workspace: key,
            source,
            runtime,
            view,
            last_state: RunState::Starting,
            close_requested: false,
            restart_requested: false,
            last_ready: false,
        });
        self.terminals.open = true;
        self.terminals.feedback = None;
        self.terminals.confirm_close = None;
        cx.notify();
        true
    }
    pub(super) fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminals.open && self.terminal_focused(window, cx) {
            self.hide_terminal(window, cx);
            return;
        }
        self.terminals.open = true;
        self.remember_terminal_focus(window, cx);
        if let Some(session) = self
            .selected_workspace_path()
            .and_then(|p| self.terminals.current(&p))
        {
            session.view.read(cx).focus.clone().focus(window, cx);
            cx.notify();
        } else {
            self.new_terminal(self.store.ui.terminal_profile, window, cx);
        }
    }
    pub(super) fn hide_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminals.open = false;
        self.terminals.confirm_close = None;
        for s in &self.terminals.sessions {
            s.view.update(cx, |v, _| v.blur());
        }
        self.leave_terminal(window, cx);
        cx.notify();
    }
    pub(super) fn leave_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.terminals.return_focus.take() {
            focus.focus(window, cx);
        } else {
            self.input.read(cx).focus_handle(cx).focus(window, cx);
        }
    }
    pub(super) fn cycle_terminal(
        &mut self,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.terminal_key() else {
            return;
        };
        let ids: Vec<_> = self
            .terminals
            .sessions
            .iter()
            .filter(|s| s.workspace == key)
            .map(|s| s.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        let index = ids
            .iter()
            .position(|id| self.terminals.selected.get(&key) == Some(id))
            .unwrap_or(0);
        let id = ids[(index + if back { ids.len() - 1 } else { 1 }) % ids.len()];
        self.select_terminal(id, window, cx);
    }
    fn select_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.terminal_key() else {
            return;
        };
        for s in &self.terminals.sessions {
            s.view.update(cx, |v, _| v.blur());
        }
        if let Some(s) = self
            .terminals
            .sessions
            .iter()
            .find(|s| s.id == id && s.workspace == key)
        {
            self.terminals.selected.insert(key, id);
            s.view.read(cx).focus.clone().focus(window, cx);
            self.terminals.confirm_close = None;
            cx.notify();
        }
    }
    fn close_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.terminal_key() else {
            return;
        };
        let last_pending_terminal = !self
            .terminals
            .sessions
            .iter()
            .any(|s| s.id != id && s.workspace == key && !s.close_requested);
        let Some(s) = self
            .terminals
            .sessions
            .iter_mut()
            .find(|s| s.id == id && s.workspace == key)
        else {
            return;
        };
        if s.runtime.active() && self.terminals.confirm_close != Some(id) {
            self.terminals.confirm_close = Some(id);
            cx.notify();
            return;
        }
        s.close_requested = true;
        s.restart_requested = false;
        s.runtime.stop();
        if last_pending_terminal {
            self.hide_terminal(window, cx);
        } else {
            self.terminals.confirm_close = None;
        }
        self.poll_terminals(window, cx);
        cx.notify();
    }
    fn restart_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable || self.closing || self.updater.preparing() {
            return;
        }
        let Some(key) = self.terminal_key() else {
            return;
        };
        let Some(s) = self
            .terminals
            .sessions
            .iter()
            .find(|s| s.id == id && s.workspace == key && !s.runtime.active())
        else {
            return;
        };
        if s.source.is_run() {
            if let Some(config) = self.config_for_terminal(s) {
                let _ = self.launch_run_terminal(config, true, window, cx);
            }
        } else {
            let source = s.source.clone();
            self.terminals.sessions.retain(|s| s.id != id);
            self.launch_terminal(source, None, window, cx);
        }
    }
    pub(super) fn poll_terminals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.terminal_key();
        let visible = self.terminals.open
            && !self.settings_ui.open
            && self.usage_ui.active.is_none()
            && self.startup.is_none();
        let mut changed = false;
        if let Some(id) = self.terminals.confirm_close
            && (!visible
                || !self.terminals.sessions.iter().any(|s| {
                    s.id == id && key.as_ref() == Some(&s.workspace) && s.runtime.active()
                }))
        {
            self.terminals.confirm_close = None;
            changed = true;
        }
        let restart: Vec<_> = self
            .terminals
            .sessions
            .iter()
            .filter(|s| s.restart_requested && !s.runtime.active())
            .map(|s| (s.id, self.config_for_terminal(s)))
            .collect();
        for (id, config) in restart {
            if let Some(config) = config {
                self.replace_run_terminal(id, config, cx);
            } else if let Some(session) = self.terminals.sessions.iter_mut().find(|s| s.id == id) {
                session.restart_requested = false;
            }
            changed = true;
        }
        for s in &mut self.terminals.sessions {
            let ready = s.runtime.ready().is_some();
            if ready != s.last_ready {
                s.last_ready = ready;
                changed = true;
            }
            let state = s.runtime.state();
            if state != s.last_state {
                s.last_state = state;
                changed = true;
            }
            let selected = visible
                && key.as_ref() == Some(&s.workspace)
                && self.terminals.selected.get(&s.workspace) == Some(&s.id);
            if selected && s.runtime.dirty.swap(false, Ordering::AcqRel) {
                s.view.update(cx, |_, cx| cx.notify());
            }
            if !selected {
                if s.view.read(cx).focus.is_focused(window) {
                    self.input.read(cx).focus_handle(cx).focus(window, cx);
                }
                s.view.update(cx, |v, _| v.blur());
            }
            s.view.update(cx, |v, _| {
                v.input_enabled =
                    selected && self.writable && !self.closing && !self.updater.preparing()
            });
        }
        let old = self.terminals.sessions.len();
        let removed_focus = self.terminals.sessions.iter().any(|s| {
            s.close_requested && !s.runtime.active() && s.view.read(cx).focus.is_focused(window)
        });
        self.terminals
            .sessions
            .retain(|s| !s.close_requested || s.runtime.active());
        changed |= old != self.terminals.sessions.len();
        self.terminals.selected.retain(|key, id| {
            if self
                .terminals
                .sessions
                .iter()
                .any(|s| s.id == *id && &s.workspace == key)
            {
                true
            } else if let Some(s) = self
                .terminals
                .sessions
                .iter()
                .rev()
                .find(|s| &s.workspace == key)
            {
                *id = s.id;
                true
            } else {
                false
            }
        });
        if removed_focus {
            if let Some(session) = self
                .selected_workspace_path()
                .and_then(|p| self.terminals.current(&p))
            {
                session.view.read(cx).focus.clone().focus(window, cx);
            } else {
                self.leave_terminal(window, cx);
            }
        }
        if self.closing
            && let Some(error) = self.terminals.cleanup_error()
        {
            self.closing = false;
            self.terminals.close_confirmed = false;
            self.notify_feedback(
                NoticeSource::App,
                NoticeLevel::Error,
                conduit::i18n::format(
                    "terminal.exit_paused_because_terminal_cleanup_is_incomplete",
                    &[("error", error.to_string())],
                ),
                None,
                cx,
            );
            changed = true;
        }
        if changed {
            if self.terminals.exit_dialog_open {
                window.refresh();
            }
            cx.notify();
        }
    }
    pub(super) fn terminal_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.selected_workspace_path().map_or(0, |p| {
            self.terminals
                .sessions
                .iter()
                .filter(|s| s.workspace.path() == p)
                .count()
        });
        div()
            .flex_shrink_0()
            .pr_1()
            .child(
                Badge::new().count(count).child(
                    Button::new("toggle-terminal")
                        .cursor_pointer()
                        .debug_selector(|| "toggle-terminal".into())
                        .ghost()
                        .small()
                        .compact()
                        .icon(FullIconName::SquareTerminal)
                        .selected(self.terminals.open)
                        .tooltip(conduit::i18n::format(
                            "terminal.toggle_terminal_in_this_workspace_ctrl_backtick",
                            &[("count", format!("{}", count))],
                        ))
                        .accessibility_label(conduit::i18n::format(
                            "terminal.open_workspace_terminal_terminals",
                            &[("count", format!("{}", count))],
                        ))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.terminal_command(false, window, cx)
                        })),
                ),
            )
            .into_any_element()
    }
    pub(super) fn with_terminal_panel(
        &mut self,
        content: AnyElement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if !self.terminals.open {
            return content;
        }
        let key = self.terminal_key();
        if key.is_none()
            || !self
                .terminals
                .sessions
                .iter()
                .any(|session| Some(&session.workspace) == key.as_ref())
        {
            self.terminals.open = false;
            self.terminals.confirm_close = None;
            self.leave_terminal(window, cx);
            return content;
        }
        let panel = self.render_terminal_panel(cx);
        if self.terminals.maximized || f32::from(window.viewport_size().height) < 510. {
            return panel;
        }
        let state = window.use_keyed_state("terminal-split", cx, |_, _| ResizableState::default());
        let height = self
            .store
            .ui
            .terminal_height
            .clamp(180., 800.)
            .min(f32::from(window.viewport_size().height) * 0.5);
        let app = cx.entity();
        v_resizable("terminal-split-group")
            .with_state(&state)
            .child(
                resizable_panel()
                    .size_range(px(200.)..px(5000.))
                    .child(content),
            )
            .child(
                resizable_panel()
                    .size(px(height))
                    .size_range(px(180.)..px(800.))
                    .child(panel),
            )
            .on_resize(move |state, _, cx| {
                let height = state.read(cx).sizes().get(1).copied();
                if let Some(height) = height {
                    app.update(cx, |app, _| {
                        app.store.ui.terminal_height = f32::from(height).clamp(180., 800.);
                        app.dirty = true;
                    });
                }
            })
            .into_any_element()
    }
    fn render_terminal_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let key = self.terminal_key();
        let ids: Vec<_> = self
            .terminals
            .sessions
            .iter()
            .filter(|s| Some(&s.workspace) == key.as_ref())
            .map(|s| s.id)
            .collect();
        let selected = key
            .as_ref()
            .and_then(|k| self.terminals.selected.get(k))
            .copied();
        let mut tabs = TabBar::new("terminal-tabs").small().min_w_0().flex_1();
        for id in ids {
            let s = self.terminals.sessions.iter().find(|s| s.id == id).unwrap();
            let title = format!(
                "{} {}{}",
                s.source.title(),
                id,
                if s.runtime.active() {
                    ""
                } else {
                    conduit::i18n::text_static("terminal.exited")
                }
            );
            let close_selector = format!("terminal-tab-close-{id}");
            let confirming = self.terminals.confirm_close == Some(id) && s.runtime.active();
            let close_label = if confirming {
                conduit::i18n::format(
                    "terminal.click_again_to_terminate_and_close_including",
                    &[("title", title.to_string())],
                )
            } else if s.runtime.active() {
                conduit::i18n::format(
                    "terminal.terminate_and_close_click_again_to_confirm",
                    &[("title", title.to_string())],
                )
            } else {
                conduit::i18n::format("terminal.close", &[("title", title.to_string())])
            };
            tabs =
                tabs.child(
                    Tab::new()
                        .debug_selector(move || format!("terminal-tab-{id}"))
                        .label(title)
                        .selected(selected == Some(id))
                        .suffix(
                            h_flex().items_center().pl_0p5().pr_1().child(
                                Button::new(SharedString::from(close_selector.clone()))
                                    .cursor_pointer()
                                    .debug_selector(move || close_selector.clone())
                                    .ghost()
                                    .xsmall()
                                    .compact()
                                    .icon(
                                        Icon::new(if confirming {
                                            FullIconName::CircleX
                                        } else {
                                            FullIconName::X
                                        })
                                        .when(confirming, |icon| {
                                            icon.text_color(rgb(palette().danger_text))
                                        }),
                                    )
                                    .tooltip(close_label.clone())
                                    .accessibility_label(close_label)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.close_terminal(id, window, cx);
                                        cx.stop_propagation();
                                    })),
                            ),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.select_terminal(id, window, cx)
                        })),
                );
        }
        let app = cx.entity();
        let can_create =
            self.writable && !self.closing && !self.updater.preparing() && key.is_some();
        let header = h_flex()
            .h(px(34.))
            .items_center()
            .gap_1()
            .px_2()
            .flex_shrink_0()
            .border_t_1()
            .border_color(rgb(palette().border))
            .child(
                div()
                    .text_size(ui_text_size(12.))
                    .child(conduit::i18n::text_static("shortcuts.terminal")),
            )
            .child(tabs)
            .child(
                Button::new("terminal-attach-selection")
                    .cursor_pointer()
                    .small()
                    .compact()
                    .ghost()
                    .icon(FullIconName::MessageSquarePlus)
                    .tooltip(conduit::i18n::text_static("artifact.terminal_attach"))
                    .accessibility_label(conduit::i18n::text_static("artifact.terminal_attach"))
                    .disabled(!can_create)
                    .on_click(cx.listener(|this, _, window, cx| {
                        let Some(workspace) = this.selected_workspace_path() else {
                            return;
                        };
                        let Some(session) = this.terminals.current(&workspace) else {
                            return;
                        };
                        let Some(text) = session
                            .runtime
                            .selected_text()
                            .filter(|text| !text.trim().is_empty())
                        else {
                            return;
                        };
                        if text.len() > 64 * 1024 {
                            this.terminals.feedback =
                                Some(conduit::i18n::text("workflow.context_limit"));
                            cx.notify();
                            return;
                        }
                        let source = match &session.source {
                            Source::Remote(e) => format!("{}:{}", e.host, e.directory),
                            source => source.title().to_string(),
                        };
                        let context = conduit::i18n::format(
                            "artifact.terminal_context",
                            &[
                                ("workspace", workspace.display().to_string()),
                                ("source", source),
                                ("text", text),
                            ],
                        );
                        if let Err(error) = this.append_review_draft(
                            &workspace,
                            this.selected_session,
                            None,
                            &context,
                            window,
                            cx,
                        ) {
                            this.terminals.feedback = Some(error);
                        }
                        cx.notify();
                    })),
            )
            .child(
                Button::new("terminal-new")
                    .cursor_pointer()
                    .debug_selector(|| "terminal-new".into())
                    .ghost()
                    .small()
                    .compact()
                    .icon(FullIconName::Plus)
                    .tooltip(conduit::i18n::text_static(
                        "terminal.new_terminal_ctrl_shift_backtick",
                    ))
                    .accessibility_label(conduit::i18n::text_static("shortcuts.new_terminal"))
                    .disabled(!can_create)
                    .on_click(cx.listener(|this, _, w, cx| this.terminal_command(true, w, cx))),
            )
            .child(
                Button::new("terminal-shell")
                    .cursor_pointer()
                    .ghost()
                    .small()
                    .compact()
                    .icon(FullIconName::ChevronDown)
                    .tooltip(conduit::i18n::text_static("terminal.select_shell"))
                    .accessibility_label(conduit::i18n::text_static("terminal.select_shell"))
                    .disabled(!can_create)
                    .dropdown_menu(move |menu, _, _| {
                        let mut menu = menu;
                        for profile in [
                            ShellProfile::Auto,
                            ShellProfile::PowerShell,
                            ShellProfile::Cmd,
                        ] {
                            let app = app.clone();
                            menu = menu.item(PopupMenuItem::new(profile.label()).on_click(
                                move |_, w, cx| {
                                    app.update(cx, |app, cx| {
                                        app.store.ui.terminal_profile = profile;
                                        app.dirty = true;
                                        app.new_terminal(profile, w, cx);
                                    });
                                },
                            ));
                        }
                        menu
                    }),
            )
            .child(
                self.environments_button(cx, None)
                    .tooltip(conduit::i18n::text_static("environment.title")),
            )
            .child(
                Button::new("terminal-maximize")
                    .cursor_pointer()
                    .ghost()
                    .small()
                    .compact()
                    .icon(FullIconName::Maximize)
                    .tooltip(conduit::i18n::text_static(
                        "terminal.maximize_restore_terminal",
                    ))
                    .accessibility_label(conduit::i18n::text_static(
                        "terminal.maximize_or_restore_terminal",
                    ))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.terminals.maximized = !this.terminals.maximized;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("terminal-hide")
                    .cursor_pointer()
                    .ghost()
                    .small()
                    .compact()
                    .icon(FullIconName::ChevronDown)
                    .tooltip(conduit::i18n::text_static(
                        "terminal.collapse_panel_and_keep_processes_running",
                    ))
                    .accessibility_label(conduit::i18n::text_static("terminal.collapse_terminal"))
                    .on_click(cx.listener(|this, _, w, cx| this.hide_terminal(w, cx))),
            );
        let mut panel = v_flex()
            .id("terminal-panel")
            .debug_selector(|| "terminal-panel".into())
            .size_full()
            .min_h_0()
            .min_w_0()
            .bg(rgb(palette().canvas))
            .child(header);
        if let Some(error) = &self.terminals.feedback {
            panel = panel.child(
                div()
                    .px_2()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        if let Some(s) = selected.and_then(|id| self.terminals.sessions.iter().find(|s| s.id == id))
        {
            let id = s.id;
            let status = s.runtime.state();
            let active = status.active();
            let family = self
                .store
                .ui
                .code_font_family
                .clone()
                .map(SharedString::from)
                .unwrap_or_else(|| self.default_mono_font.clone());
            s.view.update(cx, |v, cx| {
                v.input_enabled = self.writable && !self.closing && !self.updater.preparing();
                v.configure(family, self.store.ui.code_font_size, cx)
            });
            let view = s.view.clone();
            if status != RunState::Running
                && (!s.source.is_run()
                    || matches!(status, RunState::Failed(_) | RunState::CleanupFailed(_)))
            {
                panel = panel.child(
                    h_flex()
                        .h(px(28.))
                        .px_2()
                        .gap_2()
                        .items_center()
                        .flex_shrink_0()
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(ui_text_size(11.))
                                .text_color(rgb(palette().muted))
                                .child(s.runtime.status_label(&status)),
                        )
                        .when(!active && !s.source.is_run(), |row| {
                            row.child(
                                Button::new("terminal-restart")
                                    .ghost()
                                    .xsmall()
                                    .label(conduit::i18n::text_static(
                                        if matches!(&s.source, Source::Remote(_)) {
                                            "environment.reconnect"
                                        } else {
                                            "terminal.restart"
                                        },
                                    ))
                                    .disabled(!can_create)
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.restart_terminal(id, w, cx)
                                    })),
                            )
                        }),
                );
            }
            panel = panel.child(
                div()
                    .p_2()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .child(view.cached(StyleRefinement::default().size_full())),
            );
        } else {
            panel = panel.child(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(if key.is_some() {
                        conduit::i18n::text_static("terminal.no_terminals_in_this_workspace")
                    } else {
                        conduit::i18n::text_static("terminal.select_a_workspace_to_open_a_terminal")
                    })
                    .child(
                        Button::new("terminal-create-first")
                            .label(conduit::i18n::text_static("shortcuts.new_terminal"))
                            .disabled(!can_create)
                            .on_click(
                                cx.listener(|this, _, w, cx| this.terminal_command(true, w, cx)),
                            ),
                    ),
            );
        }
        panel.into_any_element()
    }
}
impl ConduitApp {
    fn config_for_terminal(&self, session: &Session) -> Option<RunConfig> {
        if !self.store.ui.run_configs_enabled
            || !self.writable
            || self.closing
            || self.updater.preparing()
        {
            return None;
        }
        match &session.source {
            Source::Run {
                key: RunKey::Saved(id),
                ..
            } => self
                .store
                .workflow
                .run_configs
                .iter()
                .find(|config| config.id == *id && config.workspace == session.workspace.path())
                .cloned(),
            Source::Run { candidate, .. } => candidate.as_deref().cloned(),
            _ => None,
        }
    }

    pub(super) fn running_candidate(&self, workspace: &Path, key: &RunKey) -> Option<&RunConfig> {
        match &self
            .run_session(workspace, key)
            .filter(|s| !s.close_requested)?
            .source
        {
            Source::Run { candidate, .. } => candidate.as_deref(),
            _ => None,
        }
    }

    pub(super) fn run_candidates<'a>(
        &'a self,
        workspace: &'a Path,
    ) -> impl Iterator<Item = &'a RunConfig> + 'a {
        self.terminals
            .sessions
            .iter()
            .filter_map(move |session| match &session.source {
                Source::Run { candidate, .. }
                    if !session.close_requested && session.workspace.path() == workspace =>
                {
                    candidate.as_deref()
                }
                _ => None,
            })
    }

    pub(super) fn adopt_run_terminal(
        &mut self,
        workspace: &Path,
        prior: &RunKey,
        id: u64,
        name: String,
    ) {
        if let Some(session) = self.terminals.sessions.iter_mut().find(|session| {
            session.workspace.path() == workspace
                && matches!(&session.source, Source::Run { key, .. } if key == prior)
        }) {
            session.source = Source::Run {
                key: RunKey::Saved(id),
                name,
                candidate: None,
            };
        }
    }

    fn run_session(&self, workspace: &Path, key: &RunKey) -> Option<&Session> {
        self.terminals.sessions.iter().find(|session| {
            session.workspace.path() == workspace
                && matches!(&session.source, Source::Run { key: stored, .. } if stored == key)
        })
    }

    pub(super) fn run_terminal(&self, workspace: &Path, key: &RunKey) -> Option<&Runtime> {
        self.run_session(workspace, key)
            .filter(|session| !session.close_requested)
            .map(|session| session.runtime.as_ref())
    }

    pub(super) fn run_restart_pending(&self, workspace: &Path, key: &RunKey) -> bool {
        self.run_session(workspace, key)
            .is_some_and(|session| session.restart_requested)
    }

    pub(super) fn show_run_logs(
        &mut self,
        workspace: &Path,
        key: &RunKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.terminal_key().as_ref().map(WorkspaceKey::path) != Some(workspace) {
            return;
        }
        if let Some(session) = self
            .run_session(workspace, key)
            .filter(|s| !s.close_requested)
        {
            self.focus_run_terminal(session.id, window, cx);
        }
    }

    pub(super) fn stop_run_terminal(&mut self, workspace: &Path, key: &RunKey) -> bool {
        let Some(session) = self.terminals.sessions.iter_mut().find(|session| {
            session.workspace.path() == workspace
                && matches!(&session.source, Source::Run { key: stored, .. } if stored == key)
        }) else {
            return false;
        };
        let restart_cancelled = std::mem::take(&mut session.restart_requested);
        let active = session.runtime.active();
        if active {
            session.runtime.stop();
        }
        active || restart_cancelled
    }

    fn focus_run_terminal(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_terminal_focus(window, cx);
        self.terminals.open = true;
        self.terminals.feedback = None;
        self.select_terminal(id, window, cx);
    }

    fn replace_run_terminal(&mut self, id: u64, config: RunConfig, cx: &mut Context<Self>) {
        let Some(session) = self.terminals.sessions.iter_mut().find(|s| s.id == id) else {
            return;
        };
        let runtime = run_runtime(config.clone());
        session.view.update(cx, |view, cx| {
            let focus = view.focus.clone();
            *view = view::TerminalView::new(runtime.clone(), cx);
            view.focus = focus;
            cx.notify();
        });
        session.runtime = runtime;
        session.last_state = RunState::Starting;
        session.last_ready = false;
        session.restart_requested = false;
        session.source = run_source(&config);
        self.terminals.close_confirmed = false;
    }

    pub(super) fn launch_run_terminal(
        &mut self,
        config: RunConfig,
        restart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.store.ui.run_configs_enabled
            || !self.writable
            || self.closing
            || self.updater.preparing()
            || self.terminal_key().as_ref().map(WorkspaceKey::path)
                != Some(config.workspace.as_path())
        {
            return Err(conduit::i18n::text("workflow.unavailable"));
        }
        let key = config.key();
        if let RunKey::Saved(id) = key
            && !self
                .store
                .workflow
                .run_configs
                .iter()
                .any(|saved| saved.id == id && saved.workspace == config.workspace)
        {
            return Err(conduit::i18n::text("workflow.missing"));
        }
        if let Some(session) = self.terminals.sessions.iter_mut().find(|s| {
            s.workspace.path() == config.workspace
                && matches!(&s.source, Source::Run { key: stored, .. } if stored == &key)
        }) {
            let id = session.id;
            if session.close_requested {
                return Err(conduit::i18n::text("run_configs.closing_tab"));
            }
            if session.runtime.active() {
                if restart {
                    if let Source::Run {
                        candidate: Some(snapshot),
                        ..
                    } = &mut session.source
                    {
                        **snapshot = config;
                    }
                    session.restart_requested = true;
                    session.runtime.stop();
                }
            } else {
                self.replace_run_terminal(id, config, cx);
            }
            self.focus_run_terminal(id, window, cx);
            return Ok(());
        }
        if self.launch_terminal(run_source(&config), Some(config), window, cx) {
            Ok(())
        } else {
            Err(self
                .terminals
                .feedback
                .clone()
                .unwrap_or_else(|| conduit::i18n::text("workflow.unavailable")))
        }
    }
}

fn run_source(config: &RunConfig) -> Source {
    Source::Run {
        key: config.key(),
        name: config.name.clone(),
        candidate: (config.id == 0).then(|| Box::new(config.clone())),
    }
}
