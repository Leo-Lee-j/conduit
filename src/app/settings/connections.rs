//! One engine at a time, with task-oriented CLI and model service views.

use super::*;

pub(in crate::app) struct ConnectionsUi {
    pub engine: Provider,
    pub models_expanded: bool,
    pub sources_expanded: bool,
    pub path_help: bool,
    pub advanced: bool,
    pub syncing: bool,
    pub saving: bool,
    pub(super) engine_scroll: ScrollHandle,
    pub model_search: Entity<InputState>,
    pub model_limit: usize,
    pub(super) service_selection: Option<(Provider, ModelChannel)>,
    pub(super) service_detail_open: bool,
    pub(super) service_scroll: ScrollHandle,
    pub(super) service_detail_scroll: ScrollHandle,
    pub(super) service_tab: super::services::DetailTab,
    pub(super) cli_updates: HashMap<Provider, super::cli_settings::CliUpdateAction>,
}

impl ConnectionsUi {
    pub(in crate::app) fn new(engine: Provider, model_search: Entity<InputState>) -> Self {
        Self {
            engine,
            models_expanded: false,
            sources_expanded: false,
            path_help: false,
            advanced: false,
            syncing: false,
            saving: false,
            engine_scroll: ScrollHandle::new(),
            model_search,
            model_limit: 50,
            service_selection: None,
            service_detail_open: false,
            service_scroll: ScrollHandle::new(),
            service_detail_scroll: ScrollHandle::new(),
            service_tab: super::services::DetailTab::Models,
            cli_updates: HashMap::new(),
        }
    }
}

impl ConduitApp {
    pub(super) fn settings_connections_content(
        &self,
        available_width: f32,
        view: Entity<Self>,
    ) -> SettingsContent {
        let engine = self.connection_settings.engine;
        let services = self.settings_ui.page == 8;
        let disabled = !self.writable || self.closing || self.connection_settings.saving;
        let scale = self.store.ui.ui_font_size / DEFAULT_UI_FONT_SIZE;
        let narrow = available_width < 540. * scale;
        let mut actions = h_flex().gap_2().flex_wrap();
        if self.settings_ui.group.is_some() {
            let full = view.clone();
            actions = actions.child(
                Button::new("connections-show-full-page")
                    .debug_selector(|| "settings-show-full-page".into())
                    .settings_control()
                    .ghost()
                    .label(conduit::i18n::text_static(
                        "settings.connections.view_full_page",
                    ))
                    .on_click(move |_, window, cx| {
                        full.update(cx, |app, cx| {
                            app.select_settings_page(app.settings_ui.page, window, cx)
                        })
                    }),
            );
        }
        if services {
            let back = view.clone();
            actions = actions.child(
                Button::new("connections-back")
                    .debug_selector(|| "connections-back".into())
                    .settings_control()
                    .ghost()
                    .icon(FullIconName::ArrowLeft)
                    .label(conduit::i18n::text_static("settings.connections.back"))
                    .on_click(move |_, window, cx| {
                        back.update(cx, |app, cx| app.select_settings_page(3, window, cx));
                    }),
            );
            let refresh = view.clone();
            actions = actions.child(
                Button::new("settings-models-refresh")
                    .settings_control()
                    .outline()
                    .icon(FullIconName::RefreshCw)
                    .accessibility_label(conduit::i18n::text_static(
                        "settings.connections.reload_configuration",
                    ))
                    .tooltip(if self.connection_settings.syncing {
                        conduit::i18n::text_static("settings.connections.reading")
                    } else {
                        conduit::i18n::text_static("settings.connections.reload_configuration")
                    })
                    .when(!narrow, |button| {
                        button.label(if self.connection_settings.syncing {
                            conduit::i18n::text_static("settings.connections.reading")
                        } else {
                            conduit::i18n::text_static("settings.connections.reload_configuration")
                        })
                    })
                    .disabled(
                        self.closing
                            || self.connection_settings.syncing
                            || self.connection_settings.saving,
                    )
                    .on_click(move |_, window, cx| {
                        refresh.update(cx, |app, cx| app.reload_all_models_async(true, window, cx))
                    }),
            );
            if engine.descriptor().capabilities.model_services {
                let add = view.clone();
                actions = actions.child(
                    Button::new("add-custom-provider")
                        .debug_selector(|| "settings-add-service".into())
                        .settings_control()
                        .primary()
                        .icon(FullIconName::Plus)
                        .accessibility_label(conduit::i18n::text_static(
                            "settings.connections.add_service",
                        ))
                        .tooltip(conduit::i18n::text_static(
                            "settings.connections.add_service",
                        ))
                        .when(!narrow, |button| {
                            button.label(conduit::i18n::text_static(
                                "settings.connections.add_service",
                            ))
                        })
                        .disabled(disabled)
                        .on_click(move |_, window, cx| {
                            add.update(cx, |app, cx| app.open_provider_editor(None, window, cx))
                        }),
                );
            }
        }
        if services && self.settings_ui.group.is_none() {
            return self.model_services_page(available_width, actions.into_any_element(), view);
        }
        if !services && self.settings_ui.group.is_none() {
            return self.settings_connection_overview(available_width, disabled, view);
        }
        let mut groups = vec![];
        if services {
            if engine.descriptor().capabilities.model_services {
                groups.push(self.providers_group(engine, disabled, view.clone()));
            }
            groups.push(self.models_provider_group(engine, view.clone()));
            if engine.descriptor().capabilities.model_services {
                groups.push(self.models_source_group(engine, view.clone()));
            }
        } else {
            groups.push(self.settings_provider_group(engine, disabled, view.clone()));
            let links = view.clone();
            groups.push(SettingGroup::new().variant(GroupBoxVariant::Normal).item(
                SettingItem::render(move |_, _, _| {
                    let skills = links.clone();
                    let mcp = links.clone();
                    h_flex()
                        .w_full()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("settings-view-extensions")
                                .settings_control()
                                .ghost()
                                .icon(FullIconName::Blocks)
                                .label(conduit::i18n::text_static(
                                    "settings.connections.manage_skills",
                                ))
                                .on_click(move |_, window, cx| {
                                    skills.update(cx, |app, cx| {
                                        app.select_settings_engine(engine, window, cx);
                                        app.select_settings_page(4, window, cx);
                                    })
                                }),
                        )
                        .child(
                            Button::new("settings-view-mcp")
                                .settings_control()
                                .ghost()
                                .icon(FullIconName::Server)
                                .label(conduit::i18n::text_static(
                                    "settings.connections.manage_mcp",
                                ))
                                .on_click(move |_, window, cx| {
                                    mcp.update(cx, |app, cx| {
                                        app.select_settings_engine(engine, window, cx);
                                        app.select_settings_page(9, window, cx);
                                    })
                                }),
                        )
                }),
            ));
        }
        let page = SettingPage {
            page: gpui_kit::component::setting::SettingPage::new("")
                .resettable(false)
                .header_style(&StyleRefinement::default().hidden()),
            groups,
        };
        SettingsContent::new(settings_controls(
            format!(
                "conduit-connections-{}-{:?}-{:?}",
                self.settings_ui.page, engine, self.settings_ui.group
            ),
            page.into_page(self.settings_ui.group, view.clone())
                .header_style(&StyleRefinement::default().hidden()),
        ))
        .with_toolbar(management_toolbar(
            available_width,
            engine,
            false,
            None,
            (services || self.settings_ui.group.is_some()).then(|| actions.into_any_element()),
            view,
        ))
    }

    /// A short form keeps labels beside their task, with maintenance out of the way.
    fn settings_connection_overview(
        &self,
        available_width: f32,
        disabled: bool,
        view: Entity<Self>,
    ) -> SettingsContent {
        let engine = self.connection_settings.engine;
        let status_view = view.clone();
        let status = SettingItem::render(move |_, _, cx| {
            status_view
                .read(cx)
                .settings_cli_status(disabled, status_view.clone())
        });
        let actions_view = view.clone();
        let actions = SettingItem::render(move |_, _, cx| {
            actions_view
                .read(cx)
                .settings_connection_actions(disabled, actions_view.clone())
        });
        let advanced = self.connection_settings.advanced;
        let advanced_view = view.clone();
        let advanced_item = SettingItem::render(move |_, _, cx| {
            let toggle = advanced_view.clone();
            settings_accordion(
                "connection-advanced",
                conduit::i18n::text_static("settings.connections.engine_maintenance"),
                advanced,
                advanced_view.read(cx).settings_provider_detail(
                    engine,
                    disabled,
                    advanced_view.clone(),
                ),
                move |open, _, cx| {
                    toggle.update(cx, |app, cx| {
                        app.connection_settings.advanced = open;
                        cx.notify();
                    });
                },
            )
        });
        let saving = self.connection_settings.saving;
        let page = settings_page("", FullIconName::Settings)
            .group(
                SettingGroup::new()
                    .variant(GroupBoxVariant::Normal)
                    .content_style(&settings_group_style().p_3().gap_0())
                    .item(status),
            )
            .group(
                self.settings_new_session_defaults_group(disabled, view.clone())
                    .title(conduit::i18n::text_static(
                        "settings.connections.conversation_setup",
                    ))
                    .content_style(&settings_group_style().p_3().gap_0().font_normal())
                    .item(actions)
                    .footer(move |_, _| {
                        settings_description(conduit::i18n::text_static(if saving {
                            "settings.connections.saving_defaults"
                        } else {
                            "settings.services.new_sessions_only"
                        }))
                    }),
            )
            .group(
                SettingGroup::new()
                    .variant(GroupBoxVariant::Normal)
                    .content_style(&settings_group_style().p_0().border_0())
                    .item(advanced_item),
            );
        SettingsContent::new(
            div()
                .size_full()
                .max_w(ui_text_size(760.))
                .child(settings_controls(
                    "connection-overview",
                    page.into_page(None, view.clone()),
                )),
        )
        .with_toolbar(management_toolbar(
            available_width,
            engine,
            false,
            None,
            None,
            view,
        ))
    }

    fn settings_cli_status(&self, disabled: bool, view: Entity<Self>) -> Div {
        let engine = self.connection_settings.engine;
        let available = cli::resolve(engine, &self.store.cli).is_ok();
        let enabled = self.store.cli.enabled(engine);
        let disabled = disabled || self.cli_installing();
        let toggle = view.clone();
        let choose = view;
        v_flex()
            .w_full()
            .min_w_0()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .text_size(ui_text_size(16.))
                                    .font_semibold()
                                    .child(engine.label()),
                            )
                            .child(
                                div()
                                    .debug_selector(|| "connection-cli-status".into())
                                    .text_size(ui_text_size(12.))
                                    .text_color(rgb(palette().muted))
                                    .child(conduit::i18n::text_static(if !enabled {
                                        "settings.connections.disabled_status"
                                    } else if available {
                                        "settings.connections.ready"
                                    } else {
                                        "settings.connections.setup_needed"
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(move || {
                                format!("connection-enabled-{}", engine as usize)
                            })
                            .child(
                                gpui_kit::component::switch::Switch::new((
                                    "connection-enabled",
                                    engine as usize,
                                ))
                                .small()
                                .checked(enabled)
                                .label(conduit::i18n::text_static(
                                    "settings.connections.enable_cli",
                                ))
                                .disabled(disabled)
                                .on_click(
                                    move |enabled, _, cx| {
                                        toggle.update(cx, |app, cx| {
                                            app.set_engine_enabled(engine, *enabled, cx)
                                        })
                                    },
                                ),
                            ),
                    ),
            )
            .when(!available, |body| {
                body.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("connection-setup")
                                .settings_control()
                                .primary()
                                .label(conduit::i18n::text_static(
                                    "settings.connections.install_guide",
                                ))
                                .on_click(move |_, _, cx| cx.open_url(engine.descriptor().guide)),
                        )
                        .child(
                            Button::new("connection-choose-cli")
                                .debug_selector(|| "connection-choose-cli".into())
                                .settings_control()
                                .outline()
                                .disabled(disabled)
                                .label(conduit::i18n::text_static(
                                    "settings.connections.choose_cli",
                                ))
                                .on_click(move |_, window, cx| {
                                    choose.update(cx, |app, cx| app.choose_cli(engine, window, cx))
                                }),
                        ),
                )
            })
    }

    fn settings_connection_actions(&self, disabled: bool, view: Entity<Self>) -> Div {
        let engine = self.connection_settings.engine;
        let channel = super::defaults::default_channel_for_display(
            engine,
            &self.default_selection(engine).channel,
            &self.store.providers,
        );
        let provider_id = match channel {
            ModelChannel::Provider(id) => Some(id),
            _ => None,
        };
        let add = view.clone();
        let edit = view.clone();
        let manage = view;
        h_flex()
            .w_full()
            .gap_2()
            .flex_wrap()
            .when(engine.descriptor().capabilities.model_services, |actions| {
                actions.child(
                    Button::new("connection-add-service")
                        .debug_selector(|| "settings-add-service".into())
                        .settings_control()
                        .outline()
                        .icon(FullIconName::Plus)
                        .label(conduit::i18n::text_static(
                            "settings.connections.add_connection",
                        ))
                        .disabled(disabled)
                        .on_click(move |_, window, cx| {
                            add.update(cx, |app, cx| app.open_provider_editor(None, window, cx))
                        }),
                )
            })
            .when_some(provider_id, |actions, id| {
                actions.child(
                    Button::new("connection-edit-service")
                        .debug_selector(|| "connection-edit-service".into())
                        .settings_control()
                        .ghost()
                        .label(conduit::i18n::text_static(
                            "settings.connections.edit_connection",
                        ))
                        .disabled(disabled)
                        .on_click(move |_, window, cx| {
                            edit.update(cx, |app, cx| {
                                if app.connection_settings.engine != engine {
                                    return;
                                }
                                if let Some(provider) = app
                                    .store
                                    .providers
                                    .iter()
                                    .find(|p| p.id == id && p.engine == engine)
                                    .cloned()
                                {
                                    app.open_provider_editor(Some(provider), window, cx);
                                }
                            })
                        }),
                )
            })
            .child(
                Button::new("connection-manage-services")
                    .debug_selector(|| "connection-manage-services".into())
                    .settings_control()
                    .ghost()
                    .label(conduit::i18n::text_static(
                        "settings.connections.manage_services",
                    ))
                    .on_click(move |_, window, cx| {
                        manage.update(cx, |app, cx| app.select_settings_page(8, window, cx))
                    }),
            )
    }
}
