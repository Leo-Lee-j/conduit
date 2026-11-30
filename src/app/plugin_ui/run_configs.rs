use super::{
    right::{RightAdapter, RightBody, RightView},
    *,
};
use crate::{
    run_configs::{Key, RunConfig, detect},
    terminal::RunState,
};
use conduit::plugins::{
    context::ScopeKey,
    contributions::StatusValue,
    ids::{CommandId, ItemId},
    registry::Registration,
    state::ViewInstanceKey,
};

mod editor;

pub(super) struct State {
    registration: Registration,
    selected: HashMap<PathBuf, Key>,
    scan: Option<Scan>,
    error: Option<(PathBuf, String)>,
}

struct Scan {
    workspace: PathBuf,
    result: Option<detect::Results>,
    _task: Task<()>,
}

fn label(key: &'static str) -> &'static str {
    conduit::i18n::text_static(key)
}

fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(ui_text_size(12.))
        .text_color(rgb(palette().muted))
        .child(text.into())
}

fn action_icon(id: &'static str, icon: FullIconName, title: impl Into<SharedString>) -> Button {
    let title = title.into();
    Button::new(id)
        .small()
        .ghost()
        .icon(icon)
        .tooltip(title.clone())
        .accessibility_label(title)
}

const RUN_TOGGLE_DURATION: Duration = Duration::from_millis(220);

#[derive(IntoElement)]
struct RunToggleGlyph {
    stop: bool,
    writable: bool,
}

struct RunToggleMotion {
    stop: bool,
    changed_at: Option<Instant>,
    revision: u64,
}

impl RenderOnce for RunToggleGlyph {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("run-toggle-motion", cx, |_, _| RunToggleMotion {
            stop: self.stop,
            changed_at: None,
            revision: 0,
        });
        let now = Instant::now();
        let (changed_at, revision) = state.update(cx, |state, _| {
            if state.stop != self.stop {
                state.stop = self.stop;
                state.changed_at = Some(now);
                state.revision += 1;
            }
            (state.changed_at, state.revision)
        });
        let colors = palette();
        let glyph = move |stop: bool, scale: f32, offset: f32, opacity: f32| {
            let (icon, color) = if stop {
                (FullIconName::Square, colors.error_text)
            } else {
                (FullIconName::Play, colors.activity_completed)
            };
            div()
                .absolute()
                .size_full()
                .left_0()
                .top(px(offset))
                .flex()
                .items_center()
                .justify_center()
                .opacity(opacity)
                .child(
                    Icon::new(icon)
                        .size(px(14. * scale))
                        .text_color(rgb(if self.writable { color } else { colors.muted })),
                )
        };
        let slot = div().relative().size(px(20.)).flex_shrink_0();
        if cx.reduce_motion()
            || changed_at.is_none_or(|at| now.duration_since(at) >= RUN_TOGGLE_DURATION)
        {
            return slot.child(glyph(self.stop, 1., 0., 1.)).into_any_element();
        }
        // Match the API quality indicator's outgoing lift and incoming pop.
        slot.with_animation(
            ("run-toggle-change", revision),
            Animation::new(RUN_TOGGLE_DURATION),
            move |slot, progress| {
                let exit = (progress / 0.4).min(1.);
                let enter = ((progress - 0.25) / 0.75).clamp(0., 1.);
                let pop = 1. + 3.4 * (enter - 1.).powi(3) + 2.4 * (enter - 1.).powi(2);
                slot.when(exit < 1., |slot| {
                    slot.child(glyph(!self.stop, 1. - 0.2 * exit, -3. * exit, 1. - exit))
                })
                .child(glyph(
                    self.stop,
                    0.7 + 0.3 * pop,
                    3. * (1. - pop),
                    (enter * 4.).min(1.),
                ))
            },
        )
        .into_any_element()
    }
}

impl PluginUi {
    pub(in crate::app) fn set_run_configs_enabled(&mut self, enabled: bool) -> bool {
        if enabled == self.run_configs.is_some() {
            return true;
        }
        if enabled {
            let Ok(set) = builtins::run_configs() else {
                return false;
            };
            let Ok(registration) = self.registry.register(set, Default::default()) else {
                return false;
            };
            self.renderer_registrations
                .insert(builtins::RUN_PANEL.into(), registration.clone());
            self.right_renderers.insert(
                builtins::RUN_PANEL.into(),
                RightAdapter {
                    render: ConduitApp::render_run_configs,
                    icon: FullIconName::Play,
                    close_id: "close-run-configs",
                    with_branches: false,
                    activate: |_, _, _| {},
                    deactivate: |app, _, _| {
                        if let Some(state) = &mut app.plugins.run_configs {
                            state.scan = None;
                        }
                    },
                },
            );
            self.run_configs = Some(State {
                registration,
                selected: HashMap::new(),
                scan: None,
                error: None,
            });
            self.bind_status(
                builtins::RUN_STATUS,
                Some("run-configs-status"),
                ConduitApp::run_configs_status,
            );
            self.bind_command(builtins::RUN_OPEN, |app, _, window, cx| {
                app.open_run_configs(window, cx)
            });
            self.bind_command(builtins::RUN_SELECTED, |app, _, window, cx| {
                app.run_selected(false, window, cx)
            });
            self.bind_command(builtins::RUN_RESTART, |app, _, window, cx| {
                app.run_selected(true, window, cx)
            });
            self.bind_command(builtins::RUN_STOP, |app, _, _, cx| {
                app.stop_selected_run(cx)
            });
        } else if let Some(state) = self.run_configs.take() {
            let _ = self.registry.unregister(&state.registration);
            self.renderer_registrations.remove(builtins::RUN_PANEL);
            self.right_renderers.remove(builtins::RUN_PANEL);
            self.status_providers
                .remove(&ItemId::new(builtins::RUN_STATUS).unwrap());
            for id in [
                builtins::RUN_OPEN,
                builtins::RUN_SELECTED,
                builtins::RUN_RESTART,
                builtins::RUN_STOP,
            ] {
                self.commands.remove(&CommandId::new(id).unwrap());
            }
        }
        true
    }
}

impl ConduitApp {
    pub(in crate::app) fn toggle_run_configs(
        &mut self,
        enabled: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable
            || self.closing
            || self.updater.preparing()
            || enabled == self.store.ui.run_configs_enabled
        {
            return;
        }
        if !enabled && self.plugins.right_is(builtins::RUN_PANEL) {
            self.close_right_view(window, cx);
        }
        if self.plugins.set_run_configs_enabled(enabled) {
            self.store.ui.run_configs_enabled = enabled;
            self.persist();
            cx.notify();
        }
    }

    fn open_run_configs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.open_right_view(&ViewId::new(builtins::RUN_PANEL).unwrap(), window, cx)
    }

    fn scan_run_configs(&mut self, workspace: PathBuf, cx: &mut Context<Self>) {
        let Some(state) = &mut self.plugins.run_configs else {
            return;
        };
        let path = workspace.clone();
        let job = cx
            .background_executor()
            .spawn(async move { detect::scan(&path) });
        let expected = workspace.clone();
        let task = cx.spawn(async move |this, cx| {
            let results = job.await;
            let _ = this.update(cx, |app, cx| {
                if let Some(scan) = app
                    .plugins
                    .run_configs
                    .as_mut()
                    .and_then(|state| state.scan.as_mut())
                    && scan.workspace == expected
                {
                    scan.result = Some(results);
                    cx.notify();
                }
            });
        });
        state.scan = Some(Scan {
            workspace,
            result: None,
            _task: task,
        });
    }

    fn run_scope(&self, workspace: &Path) -> bool {
        self.plugins.run_configs.is_some()
            && self.writable
            && !self.closing
            && !self.updater.preparing()
            && self.selected_workspace_path().as_deref() == Some(workspace)
    }

    fn selected_run(&self, workspace: &Path) -> Option<&RunConfig> {
        let state = self.plugins.run_configs.as_ref()?;
        let saved = || {
            self.store
                .workflow
                .run_configs
                .iter()
                .filter(|config| config.workspace == workspace)
        };
        if let Some(key) = state.selected.get(workspace) {
            match key {
                Key::Saved(id) => {
                    if let Some(config) = saved().find(|config| config.id == *id) {
                        return Some(config);
                    }
                }
                Key::Detected { .. } => {
                    if let Some(config) = self
                        .run_candidate(workspace, key)
                        .or_else(|| self.running_candidate(workspace, key))
                    {
                        return Some(config);
                    }
                }
            }
        }
        saved().next()
    }

    fn run_candidate(&self, workspace: &Path, key: &Key) -> Option<&RunConfig> {
        let scan = self.plugins.run_configs.as_ref()?.scan.as_ref()?;
        if scan.workspace != workspace {
            return None;
        }
        scan.result
            .as_ref()?
            .candidates
            .iter()
            .find(|candidate| candidate.config.key() == *key)
            .map(|candidate| &candidate.config)
    }

    fn run_selected(&mut self, restart: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(workspace) = self.selected_workspace_path() else {
            return false;
        };
        if let Some(config) = self.selected_run(&workspace).cloned() {
            self.start_config(config, restart, window, cx);
            true
        } else {
            self.open_run_configs(window, cx)
        }
    }

    fn start_config(
        &mut self,
        config: RunConfig,
        restart: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let workspace = config.workspace.clone();
        if !self.run_scope(&workspace) {
            return;
        }
        let key = config.key();
        let failure = self.launch_run_terminal(config, restart, window, cx).err();
        if let Some(state) = &mut self.plugins.run_configs {
            state.selected.insert(workspace.clone(), key);
            state.error = failure.map(|error| (workspace, error));
        }
        cx.notify();
    }

    fn stop_selected_run(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(workspace) = self.selected_workspace_path() else {
            return false;
        };
        if !self.run_scope(&workspace) {
            return false;
        }
        let Some(config) = self.selected_run(&workspace) else {
            return false;
        };
        self.stop_config(&workspace, &config.key(), cx)
    }

    fn stop_config(&mut self, workspace: &Path, key: &Key, cx: &mut Context<Self>) -> bool {
        if !self.run_scope(workspace) || !self.stop_run_terminal(workspace, key) {
            return false;
        }
        cx.notify();
        true
    }

    pub(in crate::app) fn delete_run_config(
        &mut self,
        workspace: &Path,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if !self.run_scope(workspace) {
            return Err(conduit::i18n::text("workflow.unavailable"));
        }
        if !self.store.workflow.delete_run_config(workspace, id) {
            return Err(conduit::i18n::text("workflow.missing"));
        }
        let key = Key::Saved(id);
        // Keep the terminal tab readable after deleting its configuration.
        self.stop_run_terminal(workspace, &key);
        if let Some(state) = &mut self.plugins.run_configs {
            if state.selected.get(workspace) == Some(&key) {
                state.selected.remove(workspace);
            }
            state.error = None;
        }
        self.persist();
        cx.notify();
        Ok(())
    }

    fn confirm_delete_run(
        &self,
        workspace: &Path,
        id: u64,
        from_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(config) = self
            .store
            .workflow
            .run_configs
            .iter()
            .find(|config| config.id == id && config.workspace == workspace)
            .filter(|_| self.run_scope(workspace))
        else {
            return;
        };
        let app = cx.entity().downgrade();
        let workspace = workspace.to_owned();
        let active = self
            .run_terminal(&workspace, &config.key())
            .is_some_and(|run| run.active());
        let message = conduit::i18n::format(
            if active {
                "run_configs.delete_active"
            } else {
                "run_configs.delete_prompt"
            },
            &[("name", config.name.clone())],
        );
        window.open_dialog(cx, move |dialog, window, _| {
            let app = app.clone();
            let workspace = workspace.clone();
            dialog
                .title(label("run_configs.delete"))
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(440.)))
                .content({
                    let message = message.clone();
                    move |body, _, _| body.child(div().child(message.clone()))
                })
                .footer(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            Button::new("run-config-delete-cancel")
                                .outline()
                                .label(label("run_configs.cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("run-config-delete-confirm")
                                .danger()
                                .label(label("run_configs.delete"))
                                .debug_selector(|| "run-config-delete-confirm".into())
                                .on_click(move |_, window, cx| {
                                    let Some(app) = app.upgrade() else { return };
                                    let result = app.update(cx, |app, cx| {
                                        app.delete_run_config(&workspace, id, cx)
                                    });
                                    window.close_dialog(cx);
                                    if result.is_ok() && from_editor {
                                        window.close_dialog(cx);
                                    }
                                    if let Err(error) = result {
                                        window.push_notification(
                                            gpui_kit::component::notification::Notification::error(
                                                error,
                                            ),
                                            cx,
                                        );
                                    }
                                }),
                        ),
                )
        });
    }

    fn run_configs_status(&self, scope: &ScopeKey) -> StatusValue {
        let config = match scope {
            ScopeKey::Workspace(workspace) => self.selected_run(workspace.path()),
            _ => None,
        };
        let text = config.map_or_else(
            || label("run_configs.title").into(),
            |config| format!("{} · {}", config.name, self.run_label(config)),
        );
        StatusValue {
            tooltip: Some(text.clone()),
            text,
        }
    }

    fn run_label(&self, config: &RunConfig) -> String {
        self.run_terminal(&config.workspace, &config.key())
            .map_or_else(
                || label("run_configs.idle").into(),
                |runtime| runtime.status_label(&runtime.state()),
            )
    }

    fn render_run_configs(
        &mut self,
        instance: &ViewInstanceKey,
        _: &Window,
        cx: &mut Context<Self>,
    ) -> RightView {
        let ScopeKey::Workspace(key) = &instance.scope else {
            return RightBody::Loading.into();
        };
        let workspace = key.path();
        if self
            .plugins
            .run_configs
            .as_ref()
            .and_then(|state| state.scan.as_ref())
            .is_none_or(|scan| scan.workspace != workspace)
        {
            self.scan_run_configs(workspace.to_owned(), cx);
        }
        let Some(state) = &self.plugins.run_configs else {
            return RightBody::Loading.into();
        };
        let result = state.scan.as_ref().and_then(|scan| scan.result.as_ref());
        let selected = self.selected_run(workspace).map(RunConfig::key);
        let writable = self.run_scope(workspace);
        let mut body = v_flex()
            .id("run-configs-panel")
            .min_h_0()
            .size_full()
            .overflow_y_scroll()
            .gap_3()
            .p_3();
        if let Some((_, error)) = state.error.as_ref().filter(|(path, _)| path == workspace) {
            body = body.child(
                div()
                    .text_color(rgb(palette().error_text))
                    .child(error.clone()),
            );
        }
        if let Some(config) = self.selected_run(workspace) {
            let current = self.run_terminal(workspace, &config.key());
            body = body.child(caption(conduit::i18n::format(
                "run_configs.selected",
                &[("name", config.name.clone())],
            )));
            let status = current.map(|runtime| runtime.state());
            let can_restart = status.as_ref().is_some_and(|state| {
                !matches!(state, RunState::Stopping | RunState::CleanupFailed(_))
            }) && !self.run_restart_pending(workspace, &config.key());
            let url = current
                .filter(|_| status == Some(RunState::Running))
                .and_then(|runtime| runtime.ready())
                .and_then(|signal| signal.url.clone());
            body = body.child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(self.run_toggle(
                        "run-selected-toggle",
                        config,
                        status.as_ref(),
                        writable,
                        cx,
                    ))
                    .child(self.restart_button(config, writable && can_restart, cx))
                    .when_some(url, |row, url| {
                        row.child(
                            action_icon(
                                "run-configs-open-url",
                                FullIconName::ExternalLink,
                                label("run_configs.open_url"),
                            )
                            .tooltip(format!("{} · {url}", label("run_configs.open_url")))
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    }),
            );
        }
        let stored = self
            .store
            .workflow
            .run_configs
            .iter()
            .filter(|config| config.workspace == workspace);
        for config in stored {
            body = body.child(self.run_card(config, selected.as_ref(), None, writable, cx));
        }
        body = body.child(div().font_medium().child(label("run_configs.detected")));
        let previous = self
            .run_candidates(workspace)
            .filter(|config| self.run_candidate(workspace, &config.key()).is_none())
            .collect::<Vec<_>>();
        if let Some(result) = result {
            if result.partial {
                body = body.child(caption(label("run_configs.partial")));
            }
            if result.candidates.is_empty() && previous.is_empty() {
                body = body.child(caption(label("run_configs.empty")));
            }
            for candidate in &result.candidates {
                body = body.child(self.run_card(
                    &candidate.config,
                    selected.as_ref(),
                    Some(candidate),
                    writable,
                    cx,
                ));
            }
        } else {
            body = body.child(caption(label("run_configs.scanning")));
        }
        for config in previous {
            let candidate = detect::Candidate {
                config: config.clone(),
                guessed: false,
                reason: label("run_configs.previous_detection").into(),
                profiles: Vec::new(),
            };
            body = body.child(self.run_card(
                config,
                selected.as_ref(),
                Some(&candidate),
                writable,
                cx,
            ));
        }
        let path = workspace.to_path_buf();
        let create_path = path.clone();
        RightView {
            body: RightBody::Content(body.into_any_element()),
            actions: vec![
                Button::new("run-configs-add")
                    .small()
                    .ghost()
                    .icon(FullIconName::Plus)
                    .tooltip(label("run_configs.add"))
                    .disabled(!writable)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.open_run_editor(
                            editor::new_config(create_path.clone()),
                            Vec::new(),
                            None,
                            window,
                            cx,
                        )
                    }))
                    .into_any_element(),
                Button::new("run-configs-refresh")
                    .small()
                    .ghost()
                    .icon(FullIconName::RefreshCw)
                    .tooltip(label("run_configs.refresh"))
                    .disabled(result.is_none())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if app.selected_workspace_path().as_ref() == Some(&path)
                            && app.plugins.right_is(builtins::RUN_PANEL)
                        {
                            app.scan_run_configs(path.clone(), cx);
                            cx.notify();
                        }
                    }))
                    .into_any_element(),
            ],
        }
    }

    fn run_toggle(
        &self,
        id: &'static str,
        config: &RunConfig,
        state: Option<&RunState>,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> Button {
        let key = config.key();
        let restarting = self.run_restart_pending(&config.workspace, &key);
        let stop = restarting || state.is_some_and(RunState::active);
        let stopping = matches!(state, Some(RunState::Stopping | RunState::CleanupFailed(_)));
        let (title, tooltip) = if restarting {
            let title = label("run_configs.cancel_restart");
            (title, title)
        } else if stop {
            (label("run_configs.stop"), label("run_configs.stop_hint"))
        } else {
            let title = label("run_configs.run");
            (title, title)
        };
        let config = config.clone();
        Button::new(id)
            .small()
            .ghost()
            .size_6()
            .px_0()
            .child(RunToggleGlyph { stop, writable })
            .tooltip(tooltip)
            .accessibility_label(title)
            .debug_selector(move || format!("{id}-{}", if stop { "stop" } else { "run" }))
            .disabled(!writable || (stopping && !restarting))
            .on_click(cx.listener(move |app, _, window, cx| {
                if stop {
                    app.stop_config(&config.workspace, &key, cx);
                } else {
                    app.start_config(config.clone(), false, window, cx);
                }
            }))
    }

    fn restart_button(&self, config: &RunConfig, enabled: bool, cx: &mut Context<Self>) -> Button {
        let config = config.clone();
        action_icon(
            "run-config-restart",
            FullIconName::RotateCcw,
            label("terminal.restart"),
        )
        .disabled(!enabled)
        .on_click(cx.listener(move |app, _, window, cx| {
            app.start_config(config.clone(), true, window, cx);
        }))
    }

    fn run_card(
        &self,
        config: &RunConfig,
        selected: Option<&Key>,
        candidate: Option<&detect::Candidate>,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let key = config.key();
        let is_selected = selected == Some(&key);
        let workspace = config.workspace.clone();
        let edit = config.clone();
        let editing_candidate = candidate.map(|_| config.key());
        let profiles = candidate
            .map(|candidate| candidate.profiles.clone())
            .or_else(|| {
                self.plugins
                    .run_configs
                    .as_ref()?
                    .scan
                    .as_ref()?
                    .result
                    .as_ref()?
                    .candidates
                    .iter()
                    .find(|candidate| {
                        candidate.config.cwd == config.cwd && !candidate.profiles.is_empty()
                    })
                    .map(|candidate| candidate.profiles.clone())
            })
            .unwrap_or_default();
        let runtime = self.run_terminal(&config.workspace, &key);
        let run_state = runtime.map(|runtime| runtime.state());
        let status = runtime
            .zip(run_state.as_ref())
            .map(|(runtime, state)| runtime.status_label(state));
        let active = run_state.as_ref().is_some_and(RunState::active);
        let stopping = matches!(
            run_state,
            Some(RunState::Stopping | RunState::CleanupFailed(_))
        );
        let restarting = self.run_restart_pending(&config.workspace, &key);
        let origin = candidate.map(|candidate| {
            if candidate.guessed {
                format!("{} · {}", label("run_configs.guessed"), candidate.reason)
            } else {
                candidate.reason.clone()
            }
        });
        let logs_workspace = config.workspace.clone();
        let logs_key = key.clone();
        let manage = config.clone();
        let card_id: ElementId = match &key {
            Key::Saved(id) => ("run-saved", *id).into(),
            Key::Detected { cwd, name } => {
                SharedString::from(format!("run-candidate:{}:{cwd}{name}", cwd.len())).into()
            }
        };
        v_flex()
            .id(card_id)
            .bg(rgb(palette().surface_strong))
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(if is_selected {
                palette().focus
            } else {
                palette().border
            }))
            .child(div().truncate().font_medium().child(config.name.clone()))
            .when_some(origin, |card, origin| card.child(caption(origin)))
            .when_some(
                status.or_else(|| {
                    candidate
                        .is_none()
                        .then(|| label("run_configs.idle").into())
                }),
                |card, status| card.child(caption(status)),
            )
            .when(!config.cwd.is_empty(), |card| {
                card.child(caption(config.cwd.clone()))
            })
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1()
                    .child(self.run_toggle(
                        "run-config-toggle",
                        config,
                        run_state.as_ref(),
                        writable,
                        cx,
                    ))
                    .when(active || restarting, |row| {
                        row.child(self.restart_button(
                            config,
                            writable && !stopping && !restarting,
                            cx,
                        ))
                    })
                    .when(candidate.is_none(), |row| {
                        let (icon, title) = if is_selected {
                            (
                                FullIconName::CircleCheck,
                                conduit::i18n::format(
                                    "run_configs.selected",
                                    &[("name", config.name.clone())],
                                ),
                            )
                        } else {
                            (FullIconName::Circle, label("run_configs.select").into())
                        };
                        row.child(
                            action_icon("select-run", icon, title)
                                .disabled(is_selected)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if app.selected_workspace_path().as_ref() == Some(&workspace)
                                        && let Some(state) = &mut app.plugins.run_configs
                                    {
                                        state.selected.insert(workspace.clone(), key.clone());
                                        state.error = None;
                                        cx.notify();
                                    }
                                })),
                        )
                    })
                    .when(runtime.is_some(), |row| {
                        row.child(
                            action_icon(
                                "run-config-logs",
                                FullIconName::SquareTerminal,
                                label("run_configs.logs"),
                            )
                            .on_click(cx.listener(
                                move |app, _, window, cx| {
                                    app.show_run_logs(&logs_workspace, &logs_key, window, cx);
                                },
                            )),
                        )
                    })
                    .child(
                        if candidate.is_some() {
                            action_icon(
                                "run-config-save",
                                FullIconName::Save,
                                label("run_configs.save"),
                            )
                        } else {
                            action_icon(
                                "run-config-edit",
                                FullIconName::Pencil,
                                label("run_configs.edit"),
                            )
                        }
                        .disabled(!writable)
                        .on_click(cx.listener(
                            move |app, _, window, cx| {
                                app.open_run_editor(
                                    edit.clone(),
                                    profiles.clone(),
                                    editing_candidate.clone(),
                                    window,
                                    cx,
                                )
                            },
                        )),
                    )
                    .when(candidate.is_none(), |row| {
                        row.child(self.run_config_menu(manage, writable, cx))
                    }),
            )
    }

    fn run_config_menu(
        &self,
        config: RunConfig,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let app = cx.entity().downgrade();
        action_icon(
            "run-config-more",
            FullIconName::Ellipsis,
            label("run_configs.more"),
        )
        .disabled(!writable)
        .dropdown_menu(move |menu, _, _| {
            let duplicate = config.clone();
            let remove = config.clone();
            let copy_app = app.clone();
            let delete_app = app.clone();
            menu.item(PopupMenuItem::new(label("run_configs.duplicate")).on_click(
                move |_, window, cx| {
                    let Some(app) = copy_app.upgrade() else {
                        return;
                    };
                    let mut draft = duplicate.clone();
                    draft.id = 0;
                    let suffix = label("run_configs.copy_suffix");
                    let limit = 256usize.saturating_sub(suffix.len());
                    draft.name.truncate(draft.name.floor_char_boundary(limit));
                    draft.name.push_str(suffix);
                    app.update(cx, |app, cx| {
                        app.open_run_editor(draft, Vec::new(), None, window, cx)
                    });
                },
            ))
            .item(
                PopupMenuItem::new(label("run_configs.delete")).on_click(move |_, window, cx| {
                    if let Some(app) = delete_app.upgrade() {
                        app.update(cx, |app, cx| {
                            app.confirm_delete_run(&remove.workspace, remove.id, false, window, cx)
                        });
                    }
                }),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use conduit::plugins::context::ContextInput;

    #[cfg(feature = "ui-tests")]
    mod ui {
        use super::super::{RunState, editor};
        use gpui_kit::px;
        use std::time::{Duration, Instant};

        #[gpui_kit::test]
        fn saved_card_switches_the_same_button_between_run_and_stop(
            cx: &mut gpui_kit::TestAppContext,
        ) {
            use crate::{run_configs::Template, terminal::ShellProfile};
            use gpui_kit::{Modifiers, MouseButton, VisualTestContext};

            fn draw(cx: &mut VisualTestContext) {
                cx.run_until_parked();
                cx.update(|window, cx| {
                    let _ = window.draw(cx);
                });
            }

            let (app, cx, root) = crate::app::queue::tests::fixture(cx, "run-config-toggle");
            cx.simulate_resize(gpui_kit::size(px(1100.), px(800.)));
            let key = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.toggle_run_configs(true, window, cx);
                    let mut config = editor::new_config(root.clone());
                    config.name = "Configured shell".into();
                    config.template = Template::Command {
                        program: ShellProfile::Cmd
                            .resolve()
                            .unwrap()
                            .0
                            .to_string_lossy()
                            .into(),
                        args: vec!["/d".into(), "/q".into()],
                    };
                    config.id = app.store.workflow.save_run_config(config.clone()).unwrap();
                    assert!(app.open_run_configs(window, cx));
                    config.key()
                })
            });
            draw(cx);
            let run = cx
                .debug_bounds("run-config-toggle-run")
                .expect("run button");
            assert!(cx.debug_bounds("run-config-toggle-stop").is_none());
            cx.simulate_mouse_down(run.center(), MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(run.center(), MouseButton::Left, Modifiers::default());
            draw(cx);
            let stop = cx
                .debug_bounds("run-config-toggle-stop")
                .expect("stop button");
            assert_eq!(stop, run);
            assert!(cx.debug_bounds("run-config-toggle-run").is_none());
            cx.simulate_mouse_down(stop.center(), MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(stop.center(), MouseButton::Left, Modifiers::default());
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let state = cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.poll_terminals(window, cx);
                        app.run_terminal(&root, &key).unwrap().state()
                    })
                });
                if !state.active() {
                    assert_eq!(state, RunState::Interrupted);
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "terminal did not stop: {state:?}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            draw(cx);
            assert_eq!(cx.debug_bounds("run-config-toggle-run"), Some(run));
        }
    }

    #[::core::prelude::v1::test]
    fn run_configuration_registration_is_opt_in_and_does_not_scan() {
        let mut ui = PluginUi::new();
        let panel = ViewId::new(builtins::RUN_PANEL).unwrap();
        let status = ItemId::new(builtins::RUN_STATUS).unwrap();
        assert!(ui.run_configs.is_none());
        assert!(ui.registry.view(&panel).is_none());
        assert!(ui.registry.status(&status).is_none());
        for _ in 0..2 {
            assert!(ui.set_run_configs_enabled(true));
            ui.update_context(ContextInput {
                workspace: Some(
                    WorkspaceKey::from_host_path(PathBuf::from(r"C:\project")).unwrap(),
                ),
                writable: true,
                ..Default::default()
            });
            assert!(ui.run_configs.as_ref().unwrap().scan.is_none());
            assert!(ui.registry.view(&panel).is_some());
            assert!(ui.registry.status(&status).is_some());
            assert!(ui.host_command(builtins::RUN_SELECTED).is_some());
            assert!(ui.set_run_configs_enabled(false));
            assert!(ui.run_configs.is_none());
            assert!(ui.registry.view(&panel).is_none());
            assert!(ui.registry.status(&status).is_none());
            assert!(ui.host_command(builtins::RUN_SELECTED).is_none());
        }
    }
}
