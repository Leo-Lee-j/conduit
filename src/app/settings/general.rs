//! General settings.

use super::*;
use gpui_kit::component::switch::Switch;

impl ConduitApp {
    pub(in crate::app) fn settings_general_page(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingPage {
        let sessions_limit = count_stepper_field(
            "sessions-limit",
            self.store.ui.sessions_per_workspace.clamp(1, 30),
            1,
            30,
            conduit::i18n::text_static("settings.general.decrease_workspace_session_count"),
            conduit::i18n::text_static("settings.general.increase_workspace_session_count"),
            disabled,
            view.clone(),
            |app, value| app.store.ui.sessions_per_workspace = value,
        );
        let max_tabs_limit = count_stepper_field(
            "max-tabs",
            self.store.ui.max_tabs.clamp(1, MAX_TAB_LIMIT),
            1,
            MAX_TAB_LIMIT,
            conduit::i18n::text_static("settings.general.decrease_maximum_tab_count"),
            conduit::i18n::text_static("settings.general.increase_maximum_tab_count"),
            disabled,
            view.clone(),
            |app, value| app.store.ui.max_tabs = value,
        );
        let full_width = switch_field(
            view.clone(),
            |app| app.store.ui.full_width_content,
            |app, value| app.store.ui.full_width_content = value,
        );
        let files_beside = switch_field(
            view.clone(),
            |app| app.store.ui.files_open_beside,
            |app, value| app.store.ui.files_open_beside = value,
        );
        let system_notifications = switch_field(
            view.clone(),
            |app| app.store.ui.system_notifications,
            |app, value| app.store.ui.system_notifications = value,
        );
        let system_notifications = SettingItem::new(
            conduit::i18n::text_static("settings.general.system_notifications"),
            system_notifications,
        )
        .disabled(disabled);
        let system_notifications = if self.store.ui.system_notifications
            && self.notifications.system_preference == Some(true)
            && !self.notifications.system_available
        {
            system_notifications.description(settings_description(conduit::i18n::text_static(
                "settings.general.system_notifications_unavailable",
            )))
        } else {
            system_notifications
        };
        let compact_middle_packages = switch_field(
            view.clone(),
            |app| app.store.ui.compact_middle_packages,
            |app, value| app.store.ui.compact_middle_packages = value,
        );
        let group_tabs = switch_field(
            view.clone(),
            |app| app.store.ui.group_tabs,
            |app, value| app.store.ui.group_tabs = value,
        );
        let language_view = view.clone();
        let language = self.store.ui.language.clone();
        let language_label = conduit::i18n::languages()
            .iter()
            .find(|entry| entry.id == language.as_str())
            .map(|entry| entry.name.clone())
            .unwrap_or_else(|| "English".into());
        let language_field = SettingField::render(move |_, _, _| {
            let view = language_view.clone();
            settings_choice("application-language")
                .debug_selector(|| "application-language".into())
                .w(ui_text_size(192.))
                .label(language_label.clone())
                .disabled(disabled)
                .choices(move |mut menu, _, _| {
                    for entry in conduit::i18n::languages() {
                        let view = view.clone();
                        let locale = conduit::i18n::Locale::from(entry.id.clone());
                        menu = menu.item(ChoiceItem::new(entry.name.clone()).on_select(
                            move |window, cx| {
                                view.update(cx, |app, cx| {
                                    app.select_language(locale.clone(), window, cx)
                                });
                            },
                        ));
                    }
                    menu
                })
        });
        settings_page(
            conduit::i18n::text_static("settings.general.general"),
            FullIconName::Settings,
        )
        .groups(vec![
            settings_section(conduit::i18n::text_static(
                "settings.general.workbench_layout",
            ))
            .items(vec![
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.full_width_content"),
                    full_width,
                )
                .description(settings_description(conduit::i18n::text_static(
                    "settings.general.fill_the_available_area_with_chat_content",
                )))
                .disabled(disabled),
                system_notifications,
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.composer_workspace_color"),
                    switch_field(
                        view.clone(),
                        |app| app.store.ui.composer_workspace_color,
                        |app, value| app.store.ui.composer_workspace_color = value,
                    ),
                )
                .description(settings_description(conduit::i18n::text_static(
                    "settings.general.composer_workspace_color_description",
                )))
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.files_open_beside"),
                    files_beside,
                )
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.compact_middle_packages"),
                    compact_middle_packages,
                )
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.group_tabs"),
                    group_tabs,
                )
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.sidebar_session_count"),
                    sessions_limit,
                )
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.tab_limit"),
                    max_tabs_limit,
                )
                .disabled(disabled),
            ]),
            settings_section(conduit::i18n::text("language.section")).items(vec![
                SettingItem::new(conduit::i18n::text("language.title"), language_field)
                    .disabled(disabled),
            ]),
            settings_section(conduit::i18n::text_static(
                "settings.general.workspace_behavior",
            ))
            .items([
                SettingItem::new(
                    conduit::i18n::text_static("settings.appearance.auto_sort_workspaces"),
                    switch_field(
                        view.clone(),
                        |app| app.store.ui.auto_sort_workspaces,
                        |app, value| app.store.ui.auto_sort_workspaces = value,
                    ),
                )
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static(
                        "settings.appearance.auto_collapse_inactive_workspaces",
                    ),
                    appearance::auto_collapse_field(view.clone()),
                )
                .disabled(disabled),
            ]),
        ])
    }

    pub(in crate::app) fn settings_maintenance_page(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingPage {
        let state_path = Store::path();
        let data_dir = state_path
            .parent()
            .map(display_path)
            .unwrap_or_else(|| "—".into());
        let state_file = display_path(&state_path);
        let include_beta = beta_updates_field(view.clone());
        let auto_check = switch_field(
            view.clone(),
            |app| app.store.updates.auto_check,
            |app, value| app.store.updates.auto_check = value,
        );
        let auto_download = switch_field(
            view.clone(),
            |app| app.store.updates.auto_download,
            |app, value| app.store.updates.auto_download = value,
        );
        let auto_install = switch_field(
            view.clone(),
            |app| app.store.updates.auto_install,
            |app, value| app.store.updates.auto_install = value,
        );
        let update_view = view.clone();
        let update_details = SettingField::render(move |_, _, _| {
            let view = update_view.clone();
            Button::new("settings-view-update")
                .label(conduit::i18n::text_static("update.view_update"))
                .settings_control()
                .secondary()
                .on_click(move |_, window, cx| {
                    view.update(cx, |app, cx| app.open_about_dialog(window, cx));
                })
        });
        let performance_view = view.clone();
        let performance_read = performance_view.clone();
        let performance = SettingField::switch(
            move |cx: &App| performance_read.read(cx).store.ui.performance_monitor,
            move |value, cx| {
                performance_view.update(cx, |this, cx| {
                    if !this.writable || this.closing {
                        return;
                    }
                    this.store.ui.performance_monitor = value;
                    if value {
                        this.performance.update(cx, |monitor, _| monitor.reset());
                    } else {
                        this.performance_open = false;
                    }
                    this.persist();
                    cx.notify();
                });
            },
        )
        .h(ui_text_size(28.))
        .flex()
        .items_center();
        settings_page(
            conduit::i18n::text_static("settings.general.data_and_updates"),
            FullIconName::Settings,
        )
        .groups(vec![
            settings_section(conduit::i18n::text_static("settings.general.local_data")).items(
                vec![
                    value_item(
                        conduit::i18n::text_static("settings.general.data_directory"),
                        data_dir,
                    ),
                    value_item(
                        conduit::i18n::text_static("settings.general.configuration_file"),
                        state_file,
                    ),
                ],
            ),
            settings_section(conduit::i18n::text_static(
                "settings.general.application_updates",
            ))
            .items(vec![
                SettingItem::new(conduit::i18n::text_static("update.status"), update_details)
                    .description(settings_description(format!(
                        "{}\n{}",
                        self.update_status(),
                        self.last_update_check_text(),
                    ))),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.automatically_check_for_updates"),
                    auto_check,
                )
                .disabled(disabled || conduit::update::PUBLIC_KEY.is_empty()),
                SettingItem::new(
                    conduit::i18n::text_static("update.include_beta"),
                    include_beta,
                )
                .description(settings_description(conduit::i18n::text_static(
                    "update.include_beta_hint",
                )))
                .disabled(disabled || self.updater.preparing() || self.updater.exiting),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.download_updates_in_background"),
                    auto_download,
                )
                .disabled(disabled || conduit::update::PUBLIC_KEY.is_empty()),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.install_and_restart_when_idle"),
                    auto_install,
                )
                .disabled(disabled || conduit::update::PUBLIC_KEY.is_empty()),
            ]),
            settings_section(conduit::i18n::text_static("settings.general.diagnostics")).item(
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.performance_monitoring"),
                    performance,
                )
                .disabled(disabled),
            ),
        ])
    }

    pub(in crate::app) fn settings_git_page(
        &self,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingPage {
        let provider_view = view.clone();
        let provider = SettingField::render(move |_, _, cx| {
            provider_view
                .read(cx)
                .git_provider_picker(provider_view.clone(), disabled)
        });
        let channel_view = view.clone();
        let channel = SettingField::render(move |_, _, cx| {
            channel_view
                .read(cx)
                .git_channel_picker(channel_view.clone(), disabled)
        });
        let model_view = view.clone();
        let model = SettingField::render(move |_, _, cx| {
            model_view
                .read(cx)
                .git_model_picker(model_view.clone(), disabled)
        });
        let prompt_input = self.git_prompt_input.clone();
        let prompt = SettingField::render(move |_, _, _| {
            settings_textarea(&prompt_input)
                .h(px(180.))
                .w_full()
                .text_size(ui_text_size(14.))
                .aria_label(conduit::i18n::text_static(
                    "settings.general.commit_message_generation_prompt",
                ))
                .disabled(disabled)
        });
        let reset_view = view.clone();
        let reset_input = self.git_prompt_input.clone();
        let reset = SettingField::render(move |_, _window, _| {
            Button::new("git-prompt-reset")
                .label(conduit::i18n::text_static(
                    "settings.appearance.restore_defaults",
                ))
                .settings_control()
                .ghost()
                .disabled(disabled)
                .when(!disabled, |button| button.cursor_pointer())
                .on_click({
                    let view = reset_view.clone();
                    let input = reset_input.clone();
                    move |_, window, cx| {
                        view.update(cx, |this, cx| {
                            if !this.writable || this.closing {
                                return;
                            }
                            this.store.git.commit_message_prompt =
                                crate::store::DEFAULT_COMMIT_PROMPT.into();
                            input.update(cx, |input, cx| {
                                input.set_value(crate::store::DEFAULT_COMMIT_PROMPT, window, cx);
                            });
                            this.persist();
                            cx.notify();
                        });
                    }
                })
        });
        let generation = self.generation_disclosure(
            false,
            view.clone(),
            vec![
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.generation_engine"),
                    provider,
                )
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.generation_service"),
                    channel,
                )
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.generation_model"),
                    model,
                )
                .disabled(disabled),
            ],
        );
        let tag_settings_view = view.clone();
        let tag_increment = self.store.git.tag_increment;
        let tag_strategy = SettingField::render(move |_, _, _| {
            let app = tag_settings_view.clone();
            settings_choice("git-tag-strategy")
                .w(ui_text_size(104.))
                .label(match tag_increment {
                    crate::store::TagIncrement::Patch => "Patch +1",
                    crate::store::TagIncrement::Minor => "Minor +1",
                    crate::store::TagIncrement::Major => "Major +1",
                })
                .disabled(disabled)
                .choices(move |mut menu, _, _| {
                    for (strategy, label) in [
                        (crate::store::TagIncrement::Patch, "Patch +1"),
                        (crate::store::TagIncrement::Minor, "Minor +1"),
                        (crate::store::TagIncrement::Major, "Major +1"),
                    ] {
                        let app = app.clone();
                        menu = menu.item(
                            ChoiceItem::new(label)
                                .checked(strategy == tag_increment)
                                .on_select(move |_, cx| {
                                    app.update(cx, |this, cx| {
                                        if this.writable && !this.closing {
                                            this.store.git.tag_increment = strategy;
                                            this.persist();
                                            cx.notify();
                                        }
                                    });
                                }),
                        );
                    }
                    menu
                })
        });
        let tag_step = count_stepper_field(
            "git-tag-step",
            self.store.git.tag_step.clamp(1, 100),
            1,
            100,
            conduit::i18n::text_static("settings.general.decrease_tag_increment"),
            conduit::i18n::text_static("settings.general.increase_tag_increment"),
            disabled,
            view.clone(),
            |app, value| app.store.git.tag_step = value,
        );
        let expanded = self.settings_ui.prompt_expanded;
        let preview = if self.store.git.commit_message_prompt.trim().is_empty() {
            crate::store::DEFAULT_COMMIT_PROMPT
        } else {
            &self.store.git.commit_message_prompt
        }
        .to_owned();
        let prompt_view = view.clone();
        let prompt_fields = [
            SettingItem::new(
                conduit::i18n::text_static("settings.general.prompt"),
                prompt,
            )
            .layout(Axis::Vertical)
            .disabled(disabled),
            SettingItem::new(
                conduit::i18n::text_static("settings.appearance.restore_defaults"),
                reset,
            )
            .disabled(disabled),
        ];
        let edit = SettingItem::render(move |options, window, cx| {
            let view = prompt_view.clone();
            settings_accordion(
                "git-prompt-expand",
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .debug_selector(|| "git-prompt-expand".into())
                            .child(conduit::i18n::text_static("settings.general.edit_prompt")),
                    )
                    .when(!expanded, |title| {
                        title.child(
                            div()
                                .truncate()
                                .text_size(ui_text_size(12.))
                                .text_color(rgb(palette().muted))
                                .child(preview.clone()),
                        )
                    }),
                expanded,
                v_flex().child(accordion_fields(&prompt_fields, options, window, cx)),
                move |open, _, cx| {
                    view.update(cx, |app, cx| {
                        app.settings_ui.prompt_expanded = open;
                        cx.notify();
                    })
                },
            )
        })
        .keywords([
            conduit::i18n::text_static("settings.general.prompt"),
            "prompt",
        ]);
        let auto_fetch_enabled = self.store.git.auto_fetch_incoming;
        let auto_fetch = SettingField::render(move |_, _, _| {
            let view = view.clone();
            Switch::new("git-auto-fetch-incoming")
                .small()
                .checked(auto_fetch_enabled)
                .accessibility_label(conduit::i18n::text_static(
                    "settings.general.auto_fetch_incoming",
                ))
                .disabled(disabled)
                .on_click(move |enabled, _, cx| {
                    view.update(cx, |app, cx| {
                        if !app.writable || app.closing {
                            return;
                        }
                        app.store.git.auto_fetch_incoming = *enabled;
                        if *enabled {
                            app.refresh_branches();
                        } else {
                            app.cancel_incoming_fetch();
                            app.git.incoming_fetch = None;
                        }
                        app.persist();
                        cx.notify();
                    });
                })
        })
        .h(ui_text_size(28.))
        .flex()
        .items_center();
        settings_page(
            conduit::i18n::text_static("settings.general.git_commits"),
            FullIconName::GitFork,
        )
        .groups([
            settings_section(conduit::i18n::text_static(
                "settings.general.tag_generation",
            ))
            .items(vec![
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.version_increment_strategy"),
                    tag_strategy,
                )
                .disabled(disabled),
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.increment"),
                    tag_step,
                )
                .disabled(disabled),
            ]),
            settings_section(conduit::i18n::text_static(
                "settings.general.generation_model",
            ))
            .item(generation),
            settings_section(conduit::i18n::text_static(
                "settings.general.commit_message_prompt",
            ))
            .item(edit),
            settings_section(conduit::i18n::text_static(
                "settings.general.branch_updates",
            ))
            .item(
                SettingItem::new(
                    conduit::i18n::text_static("settings.general.auto_fetch_incoming"),
                    auto_fetch,
                )
                .disabled(disabled),
            ),
        ])
    }
}
