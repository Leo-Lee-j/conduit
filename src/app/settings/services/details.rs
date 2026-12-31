use super::list::service_badge;
use super::*;

impl ConduitApp {
    pub(super) fn service_details(
        &self,
        engine: Provider,
        channel: &ModelChannel,
        view: Entity<Self>,
    ) -> AnyElement {
        let provider = match channel {
            ModelChannel::Provider(id) => self
                .store
                .providers
                .iter()
                .find(|p| p.id == *id && p.engine == engine),
            _ => None,
        };
        if matches!(channel, ModelChannel::Provider(_)) && provider.is_none() {
            return div()
                .p_4()
                .child(service_text(
                    "settings.defaults.service_unavailable_select_another_service",
                ))
                .into_any_element();
        }
        let native = *channel == ModelChannel::Cli;
        let imported = provider.is_some_and(|p| matches!(p.source, ProviderSource::Ccs { .. }));
        let defaults = self.displayed_service_defaults(engine);
        let current = defaults.channel == *channel;
        let label = if native {
            service_text("settings.defaults.native_cli_configuration").to_string()
        } else {
            self.channel_label(engine, channel)
        };
        let model_count = if native {
            self.managed_native_models(engine, true).len()
        } else {
            provider.map(|p| p.catalog().len()).unwrap_or_default()
        };
        let source = if native {
            service_text("settings.services.native_source")
        } else if imported {
            "cc-switch"
        } else {
            service_text("settings.services.local")
        };
        let models = if native {
            NativeServiceContent {
                engine,
                sources: false,
                view: view.clone(),
            }
            .into_any_element()
        } else {
            self.service_models_detail(engine, channel, provider, view.clone())
        };
        let mut technical: Vec<AnyElement> = vec![];
        if let Some(provider) = provider {
            technical.push(settings_row(
                service_text("settings.models.request_address"),
                Some(provider.base_url.clone().into()),
                None,
            ));
            technical.push(settings_row(
                service_text("settings.services.source"),
                Some(
                    if imported {
                        format!("cc-switch · {}", display_path(&self.ccs.database_path))
                    } else {
                        service_text("settings.services.local").into()
                    }
                    .into(),
                ),
                None,
            ));
        } else {
            technical.push(
                div()
                    .w_full()
                    .px_4()
                    .py_3()
                    .child(NativeServiceContent {
                        engine,
                        sources: true,
                        view: view.clone(),
                    })
                    .into_any_element(),
            );
        }
        let sessions = settings_list([settings_list_row()
            .id("service-sessions-section")
            .debug_selector(|| "service-sessions-section".into())
            .items_start()
            .child(self.service_sessions_detail(engine, channel, provider))
            .into_any_element()]);
        let delete = provider
            .filter(|provider| provider.source.is_local())
            .map(|provider| {
                let delete_id = provider.id.clone();
                let delete_view = view.clone();
                let in_use = !self.provider_references(&provider.id).is_empty();
                settings_list([settings_row(
                    service_text("settings.models.delete_provider"),
                    in_use.then(|| {
                        service_text("settings.models.first_change_the_sessions_naming_settings_or")
                            .into()
                    }),
                    Some(
                        Button::new("service-delete-local")
                            .debug_selector(|| "service-delete-local".into())
                            .settings_control()
                            .outline()
                            .text_color(rgb(palette().danger_text))
                            .label(service_text("settings.models.delete_provider"))
                            .disabled(
                                !self.writable
                                    || self.closing
                                    || self.connection_settings.saving
                                    || in_use,
                            )
                            .on_click(move |_, window, cx| {
                                confirm_delete(delete_view.clone(), delete_id.clone(), window, cx)
                            })
                            .into_any_element(),
                    ),
                )])
            });
        let summary = current.then(|| {
            conduit::i18n::format(
                "settings.services.default_model_summary",
                &[(
                    "model",
                    defaults.model.clone().unwrap_or_else(|| {
                        service_text("settings.defaults.use_service_default_model").into()
                    }),
                )],
            )
        });
        v_flex()
            .id("service-details")
            .test_support()
            .debug_selector(|| "service-details".into())
            .w_full()
            .min_w_0()
            .gap_6()
            .text_size(ui_text_size(14.))
            .child(settings_list([settings_list_row()
                .debug_selector(|| "service-detail-header".into())
                .flex_wrap()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(ui_text_size(160.))
                        .max_w_full()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(ui_text_size(16.))
                                        .font_semibold()
                                        .child(label),
                                )
                                .when(current, |row| {
                                    row.child(service_badge(service_text(
                                        "settings.services.current_default",
                                    )))
                                }),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .text_color(rgb(palette().muted))
                                .child(source),
                        )
                        .when_some(summary, |text, summary| {
                            text.child(
                                div()
                                    .mt_0p5()
                                    .text_size(ui_text_size(12.))
                                    .text_color(rgb(palette().muted))
                                    .child(summary),
                            )
                        }),
                )
                .child(self.service_detail_actions(engine, channel, view.clone()))
                .into_any_element()]))
            .child(
                v_flex()
                    .id("service-models-section")
                    .debug_selector(|| "service-models-section".into())
                    .w_full()
                    .min_w_0()
                    .child(if native {
                        settings_block(
                            Some(section_count("settings.models.model_list", model_count).into()),
                            None,
                            settings_list([div()
                                .w_full()
                                .px_4()
                                .py_3()
                                .child(models)
                                .into_any_element()]),
                        )
                    } else {
                        div().w_full().child(models)
                    }),
            )
            .child(settings_block(
                Some(service_text("settings.services.connection_details").into()),
                None,
                settings_list(technical),
            ))
            .child(
                settings_block(
                    Some(
                        section_count(
                            "settings.services.sessions",
                            self.service_session_count(engine, channel),
                        )
                        .into(),
                    ),
                    None,
                    sessions,
                )
                .debug_selector(|| "service-sessions-heading".into()),
            )
            .children(delete)
            .into_any_element()
    }
    fn service_models_detail(
        &self,
        engine: Provider,
        channel: &ModelChannel,
        provider: Option<&ModelProvider>,
        view: Entity<Self>,
    ) -> AnyElement {
        ServiceModels {
            engine,
            channel: channel.clone(),
            models: provider.map(|p| p.catalog()).unwrap_or_default(),
            disabled: !self.writable || self.closing || self.connection_settings.saving,
            defaults: self.displayed_service_defaults(engine),
            search: self.connection_settings.model_search.clone(),
            view,
        }
        .into_any_element()
    }

    fn service_sessions_detail(
        &self,
        engine: Provider,
        channel: &ModelChannel,
        provider: Option<&ModelProvider>,
    ) -> AnyElement {
        let session_count = self.service_session_count(engine, channel);
        let mut list = v_flex().w_full().gap_1();
        if session_count == 0 {
            list = list.child(
                div()
                    .py_1()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(palette().muted))
                    .child(service_text("settings.services.no_sessions")),
            );
        }
        let mut first = true;
        for workspace in &self.store.workspaces {
            for session in workspace
                .sessions
                .iter()
                .filter(|s| s.provider == engine && s.channel == *channel)
            {
                list = list.child(
                    v_flex()
                        .w_full()
                        .py_2()
                        .gap_1()
                        .when(!first, |row| {
                            row.border_t_1().border_color(settings_group_border())
                        })
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_size(14.))
                                .child(session.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .text_color(rgb(palette().muted))
                                .child(workspace.name()),
                        ),
                );
                first = false;
            }
        }
        if let Some(provider) = &provider {
            let uses = self.provider_configuration_references(&provider.id);
            if !uses.is_empty() {
                list = list
                    .child(
                        div()
                            .pt_2()
                            .font_medium()
                            .text_size(ui_text_size(14.))
                            .child(service_text("settings.services.other_uses")),
                    )
                    .children(uses.into_iter().map(|label| {
                        div()
                            .py_2()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(label)
                    }));
            }
        }
        list.into_any_element()
    }

    fn service_detail_actions(
        &self,
        engine: Provider,
        channel: &ModelChannel,
        view: Entity<Self>,
    ) -> AnyElement {
        let channel = channel.clone();
        let provider = match &channel {
            ModelChannel::Provider(id) => self
                .store
                .providers
                .iter()
                .find(|p| p.id == *id && p.engine == engine)
                .cloned(),
            _ => None,
        };
        let imported = provider
            .as_ref()
            .is_some_and(|p| matches!(p.source, ProviderSource::Ccs { .. }));
        let disabled = !self.writable || self.closing || self.connection_settings.saving;
        let defaults = self.displayed_service_defaults(engine);
        let current = defaults.channel == channel;
        let reset_model = current && defaults.model.is_some();
        let use_view = view.clone();
        let use_channel = channel;
        let mut footer = h_flex()
            .min_w_0()
            .max_w_full()
            .gap_2()
            .flex_wrap()
            .items_start();
        if let Some(provider) = provider {
            let edit_view = view.clone();
            let id = provider.id.clone();
            let edit_id = id;
            footer = footer.child(
                h_flex().gap_1().child(
                    Button::new("service-edit-local")
                        .debug_selector(|| "service-edit-local".into())
                        .settings_control()
                        .outline()
                        .label(service_text(if imported {
                            "settings.services.edit_imported"
                        } else {
                            "settings.extensions.edit"
                        }))
                        .disabled(disabled)
                        .on_click(move |_, window, cx| {
                            edit_view.update(cx, |app, cx| {
                                let provider = app
                                    .store
                                    .providers
                                    .iter()
                                    .find(|p| p.id == edit_id)
                                    .cloned();
                                if let Some(provider) = provider {
                                    app.open_provider_editor(Some(provider), window, cx);
                                }
                            })
                        }),
                ),
            );
        }
        footer = footer.when(!current || reset_model, |footer| {
            footer.child(
                Button::new("service-detail-default")
                    .debug_selector(|| "service-detail-default".into())
                    .settings_control()
                    .when(reset_model, |button| button.outline())
                    .when(!reset_model, |button| button.primary())
                    .label(service_text(if reset_model {
                        "settings.services.follow_service_model"
                    } else {
                        "settings.services.set_new_default"
                    }))
                    .disabled(disabled)
                    .tooltip(service_text(if reset_model {
                        "settings.services.new_sessions_only"
                    } else {
                        "settings.services.switch_default_hint"
                    }))
                    .on_click(move |_, window, cx| {
                        use_view.update(cx, |app, cx| {
                            app.set_service_default(engine, use_channel.clone(), None, window, cx);
                        })
                    }),
            )
        });

        footer.into_any_element()
    }
}

fn section_count(label: &'static str, count: usize) -> String {
    format!("{} · {count}", service_text(label))
}

/// Render native fields in the page's own scroll area instead of reserving a
/// fixed-height nested settings viewport for a potentially empty catalog.
#[derive(IntoElement)]
struct NativeServiceContent {
    engine: Provider,
    sources: bool,
    view: Entity<ConduitApp>,
}

impl RenderOnce for NativeServiceContent {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let app = self.view.read(cx);
        let (items, note) = if self.sources {
            (
                app.models_source_items(self.engine, self.view.clone()),
                None,
            )
        } else {
            app.models_provider_items(self.engine, self.view.clone())
        };
        let options = gpui_kit::component::setting::RenderOptions::new()
            .with_size(gpui_kit::component::Size::Small)
            .with_layout(Axis::Vertical)
            .with_group_variant(GroupBoxVariant::Normal);
        v_flex()
            .id(if self.sources {
                "service-source-settings"
            } else {
                "service-native-model-settings"
            })
            .w_full()
            .min_w_0()
            .gap_2()
            .children(
                items.into_iter().enumerate().map(|(index, item)| {
                    item.render_item(&options.with_item_ix(index), window, cx)
                }),
            )
            .when_some(note, |body, note| {
                body.child(
                    div()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(palette().muted))
                        .child(note),
                )
            })
    }
}

fn confirm_delete(view: Entity<ConduitApp>, id: String, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog, window, _| {
        let view = view.clone();
        let id = id.clone();
        dialog
            .title(service_text("settings.models.delete_provider"))
            .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(440.)))
            .content(move |body, _, _| {
                let view = view.clone();
                let id = id.clone();
                body.child(
                    v_flex()
                        .gap_4()
                        .child(service_text("settings.services.delete_confirm"))
                        .child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("service-delete-cancel")
                                        .ghost()
                                        .label(service_text("git_branches.cancel"))
                                        .on_click(|_, window, cx| window.close_dialog(cx)),
                                )
                                .child(
                                    Button::new("service-delete-confirm")
                                        .primary()
                                        .label(service_text("settings.models.delete_provider"))
                                        .on_click(move |_, window, cx| {
                                            let deleted = view.update(cx, |app, cx| {
                                                app.delete_model_service(&id, cx)
                                            });
                                            window.close_dialog(cx);
                                            if !deleted {
                                                window.push_notification(
                                                    Notification::error(service_text(
                                                        "settings.services.delete_blocked",
                                                    )),
                                                    cx,
                                                );
                                            }
                                        }),
                                ),
                        ),
                )
            })
    });
}

/// A shared, searchable catalog list. Render-time input reads keep it in sync with deep links.
#[derive(IntoElement)]
struct ServiceModels {
    engine: Provider,
    channel: ModelChannel,
    models: Vec<crate::models::ModelOption>,
    disabled: bool,
    defaults: ComposerSelection,
    search: Entity<InputState>,
    view: Entity<ConduitApp>,
}
impl RenderOnce for ServiceModels {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            engine,
            channel,
            models,
            disabled,
            defaults,
            search,
            view,
        } = self;
        let query = search.read(cx).value().trim().to_lowercase();
        let total = models.len();
        let mut models: Vec<_> = models
            .iter()
            .filter(|model| {
                let text = format!("{} {} {}", model.id, model.label, model.note).to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .cloned()
            .collect();
        // A model deep link uses its stable ID as the query. Put that exact row first.
        models.sort_by_key(|model| model.id.to_lowercase() != query);
        let matches = models.len();
        let mut rows = vec![];
        for (index, model) in models.into_iter().enumerate() {
            let selected =
                defaults.channel == channel && defaults.model.as_ref() == Some(&model.id);
            let use_view = view.clone();
            let use_channel = channel.clone();
            let model_id = model.id.clone();
            let mut description = vec![];
            if model.label != model.id {
                description.push(model.id.clone());
            }
            if !model.note.is_empty() {
                description.push(model.note.clone());
            }
            rows.push(
                settings_list_row()
                    .debug_selector(move || format!("service-model-row-{index}"))
                    .flex_wrap()
                    .when(model.id.to_lowercase() == query, |row| {
                        row.bg(rgb(palette().surface_strong))
                    })
                    .when(selected, |row| {
                        row.bg(gpui_kit::rgba((palette().activity_running << 8) | 0x0c))
                    })
                    .child(
                        settings_row_text(
                            model.label.clone(),
                            (!description.is_empty()).then(|| description.join(" · ").into()),
                        )
                        .min_w(ui_text_size(144.))
                        .max_w_full(),
                    )
                    .when(selected, |row| {
                        row.child(service_badge(service_text(
                            "settings.services.current_default",
                        )))
                    })
                    .when(!selected, |row| {
                        row.child(
                            Button::new(SharedString::from(format!(
                                "service-model-default-{}",
                                model.id
                            )))
                            .debug_selector(move || format!("service-model-default-{index}"))
                            .settings_control()
                            .ghost()
                            .label(service_text("settings.services.set_new_default"))
                            .accessibility_label(format!(
                                "{} · {}",
                                model.label,
                                service_text("settings.services.set_new_default")
                            ))
                            .disabled(disabled)
                            .tooltip(service_text("settings.services.choose_model_hint"))
                            .on_click(move |_, window, cx| {
                                use_view.update(cx, |app, cx| {
                                    app.set_service_default(
                                        engine,
                                        use_channel.clone(),
                                        Some(model_id.clone()),
                                        window,
                                        cx,
                                    );
                                })
                            }),
                        )
                    })
                    .into_any_element(),
            );
        }
        if total == 0 {
            rows.push(settings_list_note(service_text(
                "settings.services.no_models",
            )));
        }
        if total > 0 && matches == 0 {
            rows.push(settings_list_note(conduit::i18n::text_static(
                "settings.model_management.no_matching_models_adjust_the_search",
            )));
        }
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        settings_section_heading(
                            if query.is_empty() {
                                section_count("settings.models.model_list", total)
                            } else {
                                format!(
                                    "{} · {matches}/{total}",
                                    service_text("settings.models.model_list")
                                )
                            },
                            None,
                        )
                        .w_auto()
                        .flex_1()
                        .min_w(ui_text_size(120.))
                        .max_w_full(),
                    )
                    .when(total > 0 || !query.is_empty(), |header| {
                        header.child(
                            div()
                                .w(ui_text_size(240.))
                                .max_w_full()
                                .debug_selector(|| "service-model-search".into())
                                .child(
                                    settings_input(&search).cleanable(true).aria_label(
                                        service_text("settings.services.search_models"),
                                    ),
                                ),
                        )
                    }),
            )
            .child(settings_list(rows))
    }
}
