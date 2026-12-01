//! Workspace run picker. Opening it never starts or stops a process.
use super::*;
use gpui_kit::component::popover::PopoverState;

#[cfg(all(test, feature = "ui-tests"))]
mod tests;

impl ConduitApp {
    // The containing status row is cached. Include every configuration's state
    // so its open picker also refreshes when an unselected process changes.
    pub(in crate::app::plugin_ui) fn run_controls_revision(
        &self,
    ) -> Vec<(Key, String, String, bool)> {
        let Some(workspace) = self
            .selected_workspace_path()
            .filter(|_| self.plugins.run_configs.is_some())
        else {
            return Vec::new();
        };
        self.toolbar_run_configs(&workspace)
            .into_iter()
            .map(|config| {
                (
                    config.key(),
                    config.name.clone(),
                    self.run_label(config),
                    self.run_restart_pending(&workspace, &config.key()),
                )
            })
            .collect()
    }
    fn toolbar_run_configs<'a>(&'a self, workspace: &'a Path) -> Vec<&'a RunConfig> {
        let mut configs: Vec<_> = self
            .store
            .workflow
            .run_configs
            .iter()
            .filter(|config| config.workspace == workspace)
            .collect();
        configs.sort_by_key(|config| !self.run_is_active(config));
        configs
    }

    pub(super) fn toolbar_selected_run(&self, workspace: &Path) -> Option<&RunConfig> {
        self.selected_run(workspace)
            .filter(|config| config.id != 0)
            .or_else(|| {
                self.store
                    .workflow
                    .run_configs
                    .iter()
                    .find(|config| config.workspace == workspace)
            })
    }

    fn run_is_active(&self, config: &RunConfig) -> bool {
        self.run_restart_pending(&config.workspace, &config.key())
            || self
                .run_terminal(&config.workspace, &config.key())
                .is_some_and(|run| run.active())
    }

    pub(super) fn active_run_count(&self, workspace: &Path) -> usize {
        self.toolbar_run_configs(workspace)
            .iter()
            .filter(|config| self.run_is_active(config))
            .count()
    }

    fn run_picker(
        &self,
        id: &'static str,
        workspace: PathBuf,
        trigger: Button,
        cx: &mut Context<Self>,
    ) -> Popover {
        let app = cx.weak_entity();
        Popover::new(SharedString::from(format!("{id}-{}", workspace.display())))
            .anchor(Anchor::BottomRight)
            .offset(px(6.))
            .p_1()
            .trigger(trigger)
            .content(move |_, _, cx| {
                let popover = cx.weak_entity();
                app.update(cx, |app, cx| app.render_run_list(&workspace, &popover, cx))
                    .unwrap_or_else(|_| div().into_any_element())
            })
    }

    pub(in crate::app::plugin_ui) fn run_status_control(
        &self,
        width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(workspace) = self.selected_workspace_path() else {
            return div().into_any_element();
        };
        let selected = self.toolbar_selected_run(&workspace);
        let running = self.active_run_count(&workspace);
        let name = selected.map_or_else(
            || label("run_configs.title").to_owned(),
            |config| config.name.clone(),
        );
        let tooltip = selected.map_or_else(
            || label("run_configs.choose_configuration").into(),
            |config| {
                format!(
                    "{} · {} · {}",
                    config.name,
                    self.run_label(config),
                    label("run_configs.choose_configuration")
                )
            },
        );
        let controls_width = if running > 1 {
            40.
        } else if selected.is_some() {
            52.
        } else {
            0.
        };
        let trigger = Button::new("run-configs-status")
            .debug_selector(|| "run-configs-status".into())
            .ghost()
            .small()
            .h(px(26.))
            .w(px(width - controls_width))
            .px_2()
            .cursor_pointer()
            .tooltip(tooltip)
            .accessibility_label(label("run_configs.choose_configuration"))
            .child(
                h_flex()
                    .min_w_0()
                    .w_full()
                    .items_center()
                    .gap_1()
                    .child(Icon::new(FullIconName::Play).size(px(12.)).flex_shrink_0())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text_size(11.))
                            .child(name),
                    )
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(12.))
                            .flex_shrink_0(),
                    ),
            );
        let mut row = h_flex()
            .w(px(width))
            .flex_shrink_0()
            .items_center()
            .child(self.run_picker("run-configs-picker", workspace.clone(), trigger, cx));
        if running > 1 {
            let title = conduit::i18n::format(
                "run_configs.running_count",
                &[("count", running.to_string())],
            );
            let trigger = Button::new("run-configs-running")
                .debug_selector(|| "run-configs-running".into())
                .ghost()
                .small()
                .h(px(26.))
                .w(px(40.))
                .px_1()
                .cursor_pointer()
                .tooltip(title.clone())
                .accessibility_label(title)
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Icon::new(FullIconName::Square)
                                .size(px(12.))
                                .text_color(rgb(palette().danger_text)),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(11.))
                                .child(running.to_string()),
                        ),
                );
            row = row.child(self.run_picker("run-configs-running-picker", workspace, trigger, cx));
        } else if let Some(config) = selected {
            let state = self
                .run_terminal(&workspace, &config.key())
                .map(|run| run.state());
            let writable = self.run_scope(&workspace);
            row = row
                .gap(px(2.))
                .child(self.run_toggle("run-toolbar-toggle", config, state.as_ref(), writable, cx))
                .child(
                    self.restart_button(
                        config,
                        writable && self.can_restart_run(config, state.as_ref()),
                        cx,
                    )
                    .size_6()
                    .px_0(),
                );
        }
        row.into_any_element()
    }

    fn can_restart_run(&self, config: &RunConfig, state: Option<&RunState>) -> bool {
        state.is_some_and(|state| !matches!(state, RunState::Stopping | RunState::CleanupFailed(_)))
            && !self.run_restart_pending(&config.workspace, &config.key())
    }

    fn render_run_list(
        &self,
        workspace: &Path,
        popover: &WeakEntity<PopoverState>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.plugins.run_configs.is_none()
            || self.selected_workspace_path().as_deref() != Some(workspace)
        {
            return div().into_any_element();
        }
        let selected = self.toolbar_selected_run(workspace).map(RunConfig::key);
        let configs = self.toolbar_run_configs(workspace);
        let writable = self.run_scope(workspace);
        let mut list = v_flex()
            .id("run-config-list")
            .debug_selector(|| "run-config-list".into())
            .w(px(320.))
            .max_h(px(280.))
            .overflow_y_scroll()
            .gap(px(2.));
        if configs.is_empty() {
            list = list.child(caption(label("run_configs.no_saved")).px_2().py_1());
        }
        for config in configs {
            let key = config.key();
            let id = format!("run-list-{:?}", key);
            let runtime = self.run_terminal(workspace, &key);
            let state = runtime.map(|run| run.state());
            let active = self.run_is_active(config);
            let status = self.run_label(config);
            let is_selected = selected.as_ref() == Some(&key);
            let path = workspace.to_owned();
            let choice = key.clone();
            let popup = popover.clone();
            let host = cx.weak_entity();
            let name = Button::new("select-run-list-config")
                .ghost()
                .small()
                .flex_1()
                .min_w_0()
                .h(px(28.))
                .px(px(6.))
                .cursor_pointer()
                .tooltip(format!("{} · {status}", config.name))
                .accessibility_label(format!(
                    "{} · {status} · {}",
                    config.name,
                    label("run_configs.select")
                ))
                .debug_selector({
                    let id = id.clone();
                    move || format!("{id}-select")
                })
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            Icon::new(if is_selected {
                                FullIconName::CircleCheck
                            } else {
                                FullIconName::Play
                            })
                            .size(px(14.))
                            .flex_shrink_0()
                            .text_color(rgb(if active {
                                palette().activity_completed
                            } else {
                                palette().muted
                            })),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_size(12.))
                                .child(config.name.clone()),
                        )
                        .child(
                            caption(status)
                                .text_size(ui_text_size(11.))
                                .max_w(px(92.))
                                .flex_shrink_0()
                                .truncate(),
                        ),
                )
                .on_click(move |_, window, cx| {
                    let _ = popup.update(cx, |popup, cx| popup.dismiss(window, cx));
                    let _ = host.update(cx, |app, cx| {
                        if app.selected_workspace_path().as_deref() != Some(&path) {
                            return;
                        }
                        if let Some(state) = &mut app.plugins.run_configs {
                            state.selected.insert(path.clone(), choice.clone());
                            state.error = None;
                        } else {
                            return;
                        }
                        app.show_run_logs(&path, &choice, window, cx);
                        cx.notify();
                    });
                });
            let toggle = self
                .run_toggle("run-list-toggle", config, state.as_ref(), writable, cx)
                .accessibility_label(format!(
                    "{} · {}",
                    config.name,
                    label(if active {
                        "run_configs.stop"
                    } else {
                        "run_configs.run"
                    })
                ))
                .debug_selector({
                    let id = id.clone();
                    move || format!("{id}-{}", if active { "stop" } else { "run" })
                });
            let popup = popover.clone();
            let command = config.clone();
            let host = cx.weak_entity();
            let toggle = toggle.on_click(move |_, window, cx| {
                let _ = host.update(cx, |app, cx| {
                    if active {
                        app.stop_config(&command.workspace, &command.key(), cx);
                    } else {
                        app.start_config(command.clone(), false, window, cx);
                    }
                });
                let _ = popup.update(cx, |popup, cx| popup.focus_handle(cx).focus(window, cx));
            });
            let restart = self
                .restart_button(
                    config,
                    writable && self.can_restart_run(config, state.as_ref()),
                    cx,
                )
                .size_6()
                .px_0()
                .accessibility_label(format!("{} · {}", config.name, label("terminal.restart")))
                .debug_selector({
                    let id = id.clone();
                    move || format!("{id}-restart")
                });
            let popup = popover.clone();
            let command = config.clone();
            let host = cx.weak_entity();
            let restart = restart.on_click(move |_, window, cx| {
                let _ = host.update(cx, |app, cx| {
                    app.start_config(command.clone(), true, window, cx)
                });
                let _ = popup.update(cx, |popup, cx| popup.focus_handle(cx).focus(window, cx));
            });
            list = list.child(
                h_flex()
                    .id(SharedString::from(id))
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(2.))
                    .pr(px(2.))
                    .rounded(px(4.))
                    .when(is_selected, |row| row.bg(rgb(palette().surface_hover)))
                    .child(name)
                    .child(toggle)
                    .child(restart),
            );
        }
        let popup = popover.clone();
        let path = workspace.to_owned();
        let host = cx.weak_entity();
        list.child(
            Button::new("run-list-manage")
                .ghost()
                .small()
                .w_full()
                .h(px(26.))
                .text_size(ui_text_size(11.))
                .flex_shrink_0()
                .cursor_pointer()
                .label(label("run_configs.manage"))
                .icon(FullIconName::Settings)
                .on_click(move |_, window, cx| {
                    let _ = popup.update(cx, |popup, cx| popup.dismiss(window, cx));
                    let _ = host.update(cx, |app, cx| {
                        if app.plugins.run_configs.is_some()
                            && app.selected_workspace_path().as_deref() == Some(&path)
                        {
                            app.open_run_configs(window, cx);
                        }
                    });
                }),
        )
        .into_any_element()
    }
}
