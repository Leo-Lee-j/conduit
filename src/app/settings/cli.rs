//! Cli settings.

use super::*;

const LATEST_FEEDBACK_DURATION: std::time::Duration = std::time::Duration::from_secs(2);

pub(super) enum CliUpdateAction {
    Available {
        path: std::path::PathBuf,
    },
    Latest {
        path: std::path::PathBuf,
        until: Instant,
    },
}

impl CliUpdateAction {
    fn path(&self) -> &std::path::Path {
        match self {
            Self::Available { path } | Self::Latest { path, .. } => path,
        }
    }
}

impl ConduitApp {
    pub(in crate::app) fn set_engine_enabled(
        &mut self,
        provider: Provider,
        enabled: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing || self.cli_installing() {
            return;
        }
        let previous = self.store.cli.clone();
        self.store.cli.set_enabled(provider, enabled);
        if !self.persist() {
            self.store.cli = previous;
        }
        cx.emit(crate::providers::ProviderCatalogChanged);
        cx.notify();
    }
    pub(in crate::app) fn choose_cli(
        &mut self,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing || self.cli_installing() {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(
                conduit::i18n::format(
                    "settings.cli.select_executable_exe_or_cmd",
                    &[("arg0", provider.label().to_string())],
                )
                .into(),
            ),
        });
        cx.spawn_in(window, async move |this, cx| match paths.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = this.update(cx, |this, cx| {
                        match cli::validate_executable(&path) {
                            Ok(path) => this.set_cli_path(provider, Some(path), cx),
                            Err(error) => {
                                this.diagnostics.insert(
                                    provider,
                                    conduit::i18n::format(
                                        "settings.cli.path_not_saved",
                                        &[("error", format!("{:#}", error))],
                                    ),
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
                    this.diagnostics.insert(
                        provider,
                        conduit::i18n::format(
                            "settings.cli.failed_to_open_file",
                            &[("other", format!("{:?}", other))],
                        ),
                    );
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(in crate::app) fn set_cli_path(
        &mut self,
        provider: Provider,
        path: Option<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing || self.cli_installing() {
            return;
        }
        let previous = self.store.cli.clone();
        self.store.cli.set(provider, path);
        if self.persist() {
            self.connection_settings.cli_updates.remove(&provider);
            self.extensions_ui.invalidate();
            if provider == Provider::OpenCode {
                self.opencode_model_probes.clear();
                self.opencode_catalogs.clear();
            }
            if let Some(probe) = self.probes.remove(&provider) {
                probe.cancel();
            }
            self.probe_cli(provider, cx);
        } else {
            self.store.cli = previous;
            self.diagnostics.insert(
                provider,
                self.persistence.error.clone().unwrap_or_else(|| {
                    conduit::i18n::text_static("settings.cli.configuration_save_failed").into()
                }),
            );
        }
        cx.notify();
    }

    pub(in crate::app) fn probe_cli(&mut self, provider: Provider, cx: &mut Context<Self>) {
        self.start_cli_probe(provider, false, cx);
    }

    pub(in crate::app) fn check_cli_updates(&mut self, provider: Provider, cx: &mut Context<Self>) {
        self.start_cli_probe(provider, true, cx);
    }

    fn cli_update_action(&mut self, provider: Provider, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        if let Some(probe) = self.probes.get(&provider) {
            if !probe.is_cancelled() && (probe.checking_updates || probe.installing_update) {
                probe.cancel();
                self.diagnostics.insert(
                    provider,
                    if probe.installing_update {
                        conduit::i18n::text_static("settings.cli.stopping_the_update_process")
                            .into()
                    } else {
                        conduit::i18n::text_static("settings.cli.cancelling_update_check").into()
                    },
                );
                cx.notify();
            }
            return;
        }
        let resolved = cli::resolve(provider, &self.store.cli).ok();
        let action = self
            .connection_settings
            .cli_updates
            .get(&provider)
            .filter(|action| {
                resolved
                    .as_ref()
                    .is_some_and(|cli| cli.path == action.path())
            });
        match action {
            Some(CliUpdateAction::Available { .. }) => self.install_cli_update(provider, cx),
            Some(CliUpdateAction::Latest { until, .. }) if *until > Instant::now() => {}
            _ => self.check_cli_updates(provider, cx),
        }
    }

    pub(in crate::app) fn cli_installing(&self) -> bool {
        self.probes.values().any(|probe| probe.installing_update)
    }

    pub(super) fn cli_update_busy(&self, provider: Provider) -> bool {
        self.session_control
            .runs
            .values()
            .any(|run| run.runtime.cli_provider() == Some(provider))
            || self
                .session_control
                .namings
                .values()
                .any(|naming| naming.runtime.cli_provider() == Some(provider))
            || self
                .git
                .generation
                .as_ref()
                .is_some_and(|generation| generation.runtime.cli_provider() == Some(provider))
            || (provider == Provider::OpenCode && !self.opencode_model_probes.is_empty())
    }

    pub(in crate::app) fn install_cli_update(
        &mut self,
        provider: Provider,
        cx: &mut Context<Self>,
    ) {
        if self.closing
            || !self.writable
            || self.cli_installing()
            || self.probes.contains_key(&provider)
        {
            return;
        }
        if self.cli_update_busy(provider) {
            self.diagnostics.insert(
                provider,
                conduit::i18n::format(
                    "settings.cli.wait_for_running_cli_tasks_to_finish",
                    &[("engine", provider.label().to_string())],
                ),
            );
            cx.notify();
            return;
        }
        match cli::resolve(provider, &self.store.cli) {
            Ok(cli) => {
                self.probes
                    .insert(provider, VersionProbe::start_install(provider, cli.path));
                self.diagnostics.insert(
                    provider,
                    conduit::i18n::text_static(
                        "settings.cli.checking_version_and_detecting_installation_method",
                    )
                    .into(),
                );
            }
            Err(error) => {
                self.diagnostics.insert(
                    provider,
                    conduit::i18n::format(
                        "settings.cli.unable_to_update",
                        &[("error", format!("{:#}", error))],
                    ),
                );
            }
        }
        cx.notify();
    }

    fn start_cli_probe(
        &mut self,
        provider: Provider,
        checking_updates: bool,
        cx: &mut Context<Self>,
    ) {
        if self.closing || self.cli_installing() || self.probes.contains_key(&provider) {
            return;
        }
        match cli::resolve(provider, &self.store.cli) {
            Ok(cli) => {
                let probe = if checking_updates {
                    VersionProbe::start_update_check(provider, cli.path)
                } else {
                    VersionProbe::start(provider, cli.path)
                };
                self.probes.insert(provider, probe);
                self.connection_settings.cli_updates.remove(&provider);
                self.diagnostics.insert(
                    provider,
                    if checking_updates {
                        conduit::i18n::text_static(
                            "settings.cli.reading_local_version_and_checking_the_latest",
                        )
                        .into()
                    } else {
                        conduit::i18n::text_static("settings.cli.running_version_up_to_10_seconds")
                            .into()
                    },
                );
            }
            Err(error) => {
                self.diagnostics.insert(
                    provider,
                    conduit::i18n::format(
                        "settings.cli.unable_to_detect_version",
                        &[("error", format!("{:#}", error))],
                    ),
                );
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn poll_cli_probes(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let previous = self.connection_settings.cli_updates.len();
        self.connection_settings.cli_updates.retain(
            |_, action| !matches!(action, CliUpdateAction::Latest { until, .. } if *until <= now),
        );
        if previous != self.connection_settings.cli_updates.len() {
            cx.notify();
        }
        let mut completed = vec![];
        for (provider, probe) in &self.probes {
            if !probe.is_cancelled()
                && let Some(progress) = &probe.progress
                && let Some(text) = progress.try_iter().last()
            {
                self.diagnostics.insert(*provider, text);
                cx.notify();
            }
            match probe.events.try_recv() {
                Ok(result) => completed.push((
                    *provider,
                    probe.path.clone(),
                    probe.checking_updates,
                    probe.installing_update,
                    probe.is_cancelled(),
                    result,
                )),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => completed.push((
                    *provider,
                    probe.path.clone(),
                    probe.checking_updates,
                    probe.installing_update,
                    probe.is_cancelled(),
                    Err(conduit::i18n::text_static(
                        "settings.cli.detection_thread_exited_run_detection_again",
                    )
                    .into()),
                )),
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        for (provider, path, checking_updates, installing_update, cancelled, result) in completed {
            self.probes.remove(&provider);
            if (checking_updates || installing_update) && cancelled {
                self.diagnostics.insert(
                    provider,
                    if installing_update {
                        conduit::i18n::text_static(
                            "settings.cli.update_stopped_installation_may_be_incomplete_detect",
                        )
                        .into()
                    } else {
                        conduit::i18n::text_static("settings.cli.update_check_cancelled").into()
                    },
                );
                cx.notify();
                continue;
            }
            let diagnostic_level = if match &result {
                Err(_) => true,
                Ok(info) => info.update.as_ref().is_some_and(Result::is_err),
            } {
                NoticeLevel::Error
            } else {
                NoticeLevel::Success
            };
            let text = if cli::resolve(provider, &self.store.cli)
                .ok()
                .is_none_or(|cli| cli.path != path)
            {
                self.connection_settings.cli_updates.remove(&provider);
                conduit::i18n::text_static("settings.cli.configuration_changed_run_detection_again")
                    .into()
            } else {
                if checking_updates || installing_update {
                    if let Ok(info) = &result
                        && let Some(Ok(update)) = &info.update
                    {
                        let action = match update.status {
                            cli::updates::UpdateStatus::Available => {
                                CliUpdateAction::Available { path: path.clone() }
                            }
                            cli::updates::UpdateStatus::Current
                            | cli::updates::UpdateStatus::Ahead => CliUpdateAction::Latest {
                                path: path.clone(),
                                until: Instant::now() + LATEST_FEEDBACK_DURATION,
                            },
                        };
                        self.connection_settings
                            .cli_updates
                            .insert(provider, action);
                    } else if checking_updates {
                        self.connection_settings.cli_updates.remove(&provider);
                    }
                }
                match result {
                    Ok(info) => {
                        if installing_update {
                            self.extensions_ui.invalidate();
                            if provider == Provider::OpenCode {
                                self.opencode_model_probes.clear();
                                self.opencode_catalogs.clear();
                            }
                            conduit::i18n::format(
                                "settings.cli.update_complete_detection_refreshed",
                                &[("arg0", info.diagnostic().to_string())],
                            )
                        } else {
                            info.diagnostic()
                        }
                    }
                    Err(error) if cancelled => error,
                    Err(error) => conduit::i18n::format(
                        "settings.cli.failed",
                        &[
                            (
                                "arg0",
                                (if installing_update {
                                    conduit::i18n::text_static("settings.cli.update_now")
                                } else if checking_updates {
                                    conduit::i18n::text_static("settings.cli.check_for_updates")
                                } else {
                                    conduit::i18n::text_static("settings.cli.detect")
                                })
                                .to_string(),
                            ),
                            ("error", error.to_string()),
                        ],
                    ),
                }
            };
            self.notify_user(
                Notice::new(
                    NoticeSource::Settings,
                    diagnostic_level,
                    format!(
                        "{} CLI {}",
                        provider.label(),
                        if installing_update {
                            conduit::i18n::text_static("settings.cli.update_now")
                        } else if checking_updates {
                            conduit::i18n::text_static("settings.cli.update_check")
                        } else {
                            conduit::i18n::text_static("settings.cli.detect")
                        }
                    ),
                    text.clone(),
                )
                .target(NoticeTarget::Settings)
                .presentation(NoticePresentation::History),
                cx,
            );
            self.diagnostics.insert(provider, text);
            cx.notify();
        }
    }

    /// Launch path and version maintenance as two ordinary setting rows.
    pub(super) fn settings_engine_maintenance_group(
        &self,
        provider: Provider,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingGroup {
        let index = provider as usize;
        let has_path = self.store.cli.path(provider).is_some();
        let (effective, resolved_path) = match cli::resolve(provider, &self.store.cli) {
            Ok(cli) => (
                format!("{} · {}", cli.source.label(), display_path(&cli.path)),
                Some(cli.path),
            ),
            Err(error) => (
                conduit::i18n::format(
                    "settings.cli.unavailable",
                    &[("error", format!("{:#}", error))],
                ),
                None,
            ),
        };
        let available = resolved_path.is_some();
        let action = self
            .connection_settings
            .cli_updates
            .get(&provider)
            .filter(|action| {
                resolved_path
                    .as_ref()
                    .is_some_and(|path| path == action.path())
            });
        let install_available = matches!(action, Some(CliUpdateAction::Available { .. }));
        let latest = matches!(action, Some(CliUpdateAction::Latest { until, .. }) if *until > Instant::now());
        let probe = self.probes.get(&provider);
        let installing = probe.is_some_and(|probe| probe.installing_update);
        let any_installing = self.cli_installing();
        let update_busy = self.cli_update_busy(provider);
        let disabled = disabled || any_installing;
        let probing = probe.is_some();
        let checking_updates = probe.is_some_and(|probe| probe.checking_updates);
        let cancelling = probe.is_some_and(VersionProbe::is_cancelled);
        let mut diagnostic = self.diagnostics.get(&provider).cloned().unwrap_or_else(|| {
            conduit::i18n::text_static("settings.cli.check_for_updates_to_get_the_installed").into()
        });
        if update_busy && install_available && !installing {
            diagnostic = conduit::i18n::format(
                "settings.cli.wait_for_running_cli_tasks_to_finish",
                &[("engine", provider.label().to_string())],
            );
        }
        let self_writable = self.writable;
        let closing = self.closing;
        let update_label = if cancelling {
            if installing {
                "settings.cli.stopping"
            } else {
                "settings.cli.cancelling"
            }
        } else if installing {
            "settings.cli.stop_update"
        } else if checking_updates {
            "settings.cli.cancel_check"
        } else if probing {
            "settings.cli.detecting"
        } else if install_available {
            "settings.cli.update_now"
        } else if latest {
            "settings.cli.up_to_date"
        } else {
            "settings.cli.check_for_updates"
        };
        let update_disabled = closing
            || cancelling
            || latest
            || (any_installing && !installing)
            || (probing && !checking_updates && !installing)
            || (!probing && (!available || (install_available && (!self_writable || update_busy))));
        let emphasized = install_available || installing;

        let choose = view.clone();
        let clear = view.clone();
        let path_field = SettingField::render(move |_, _, _| {
            let choose = choose.clone();
            let clear = clear.clone();
            h_flex()
                .gap_2()
                .flex_wrap()
                .justify_end()
                .when(has_path, |row| {
                    row.child(
                        Button::new(("settings-clear", index))
                            .settings_control()
                            .ghost()
                            .label(conduit::i18n::text_static(
                                "settings.cli.restore_automatic_detection",
                            ))
                            .disabled(disabled)
                            .on_click(move |_, _, cx| {
                                clear.update(cx, |app, cx| app.set_cli_path(provider, None, cx))
                            }),
                    )
                })
                .child(
                    Button::new(("settings-choose", index))
                        .settings_control()
                        .outline()
                        .label(conduit::i18n::text_static("settings.cli.choose_file"))
                        .disabled(disabled)
                        .on_click(move |_, window, cx| {
                            choose.update(cx, |app, cx| app.choose_cli(provider, window, cx))
                        }),
                )
        });
        let update = view;
        let version_field = SettingField::render(move |_, _, _| {
            let update = update.clone();
            h_flex()
                .gap_2()
                .flex_wrap()
                .justify_end()
                .child(
                    Button::new(("settings-update-guide", index))
                        .settings_control()
                        .ghost()
                        .label(conduit::i18n::text_static(
                            "settings.cli.official_release_notes",
                        ))
                        .on_click(move |_, _, cx| cx.open_url(cli::updates::guide_url(provider))),
                )
                .child(
                    Button::new(("settings-check-updates", index))
                        .debug_selector(move || format!("settings-check-updates-{index}"))
                        .settings_control()
                        .when(emphasized, |button| button.primary())
                        .when(!emphasized, |button| button.outline())
                        .label(conduit::i18n::text_static(update_label))
                        .disabled(update_disabled)
                        .on_click(move |_, _, cx| {
                            update.update(cx, |app, cx| app.cli_update_action(provider, cx))
                        }),
                )
        });
        settings_section(conduit::i18n::text_static(
            "settings.connections.engine_maintenance",
        ))
        .items(vec![
            SettingItem::new(
                conduit::i18n::text_static("settings.cli.executable_path"),
                path_field,
            )
            .description(settings_description(effective)),
            SettingItem::new(
                conduit::i18n::text_static("settings.cli.version_and_updates"),
                version_field,
            )
            .description(settings_description(diagnostic)),
        ])
    }
}
