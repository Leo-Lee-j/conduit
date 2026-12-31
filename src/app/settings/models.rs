//! Models settings.

use super::*;
use gpui_kit::component::notification::Notification;
#[path = "models/editor_models.rs"]
mod editor_models;
use editor_models::{FetchModels, ModelsChanged, ProviderModels};

struct ProviderEditor {
    app: Entity<ConduitApp>,
    id: Option<String>,
    source: ProviderSource,
    engine: Provider,
    fields: [Entity<InputState>; 3],
    models: Entity<ProviderModels>,
    error: Option<String>,
    key: Entity<InputState>,
    protected_key: Option<String>,
    env_auth: bool,
    probing: bool,
    saving: bool,
    probe_task: Option<Task<()>>,
    feedback: Option<String>,
    subscriptions: Vec<Subscription>,
    initial: ([String; 3], Provider, bool, Option<String>),
    confirm_discard: bool,
    advanced_open: bool,
    /// Only newly added services are revealed; editing keeps the originating view.
    settings_origin: Option<(usize, usize, Provider)>,
}

impl ProviderEditor {
    fn new(
        app: Entity<ConduitApp>,
        provider: Option<ModelProvider>,
        default_engine: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let values = provider
            .as_ref()
            .map(|p| [p.name.clone(), p.base_url.clone(), p.api_key_env.clone()])
            .unwrap_or_default();
        let placeholders = [
            conduit::i18n::text_static("settings.models.e_g_my_proxy"),
            "https://api.example.com/v1",
            conduit::i18n::text_static("settings.models.e_g_my_provider_api_key_optional"),
        ];
        let fields = std::array::from_fn(|i| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholders[i])
                    .default_value(values[i].clone())
            })
        });
        let engine = provider.as_ref().map(|p| p.engine).unwrap_or_else(|| {
            if !default_engine.descriptor().capabilities.model_services {
                Provider::Codex
            } else {
                default_engine
            }
        });
        let key = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(conduit::i18n::text_static(
                    "settings.models.enter_api_key_leave_empty_to_keep",
                ))
        });
        let models = cx.new(|cx| ProviderModels::new(provider.as_ref(), engine, window, cx));
        let mut subscriptions: Vec<_> = fields
            .iter()
            .chain(std::iter::once(&key))
            .map(|field| {
                cx.subscribe(field, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.feedback = None;
                        this.error = None;
                        cx.notify();
                    }
                })
            })
            .collect();
        subscriptions.push(cx.subscribe(&models, |this, _, _: &ModelsChanged, cx| {
            this.error = None;
            cx.notify();
        }));
        let view = cx.entity();
        subscriptions.push(
            window.subscribe(&models, cx, move |_, _: &FetchModels, window, cx| {
                view.update(cx, |this, cx| this.discover(window, cx));
            }),
        );
        Self {
            initial: (
                values,
                engine,
                provider.as_ref().is_some_and(|p| !p.api_key_env.is_empty()),
                provider.as_ref().and_then(|p| p.protected_api_key.clone()),
            ),
            confirm_discard: false,
            advanced_open: true,
            settings_origin: None,
            key,
            protected_key: provider.as_ref().and_then(|p| p.protected_api_key.clone()),
            env_auth: provider.as_ref().is_some_and(|p| !p.api_key_env.is_empty()),
            probing: false,
            saving: false,
            probe_task: None,
            feedback: None,
            subscriptions,
            app,
            id: provider.as_ref().map(|p| p.id.clone()),
            source: provider
                .as_ref()
                .map(|p| p.source.clone())
                .unwrap_or_default(),
            engine,
            fields,
            models,
            error: None,
        }
    }

    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.saving {
            return false;
        }
        self.stop_discovery(cx);
        let dirty = self
            .fields
            .iter()
            .zip(&self.initial.0)
            .any(|(field, value)| field.read(cx).value().as_str() != value)
            || self.engine != self.initial.1
            || self.env_auth != self.initial.2
            || self.protected_key != self.initial.3
            || self.models.read(cx).is_dirty(cx)
            || !self.key.read(cx).value().is_empty();
        if dirty {
            self.confirm_discard = true;
            cx.notify();
        }
        !dirty
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.probing || self.saving {
            return;
        }
        let app = self.app.read(cx);
        if !app.writable || app.closing || app.connection_settings.saving {
            self.error = Some(
                conduit::i18n::text_static("settings.models.save_failed_check_storage_status")
                    .into(),
            );
            cx.notify();
            return;
        }
        let protected_key = if self.env_auth {
            None
        } else if self.key.read(cx).value().trim().is_empty() {
            self.protected_key.clone()
        } else {
            match crate::providers::credentials::protect(self.key.read(cx).value().trim()) {
                Ok(key) => Some(key),
                Err(error) => {
                    self.error = Some(error.to_string());
                    cx.notify();
                    return;
                }
            }
        };
        let values: Vec<_> = self
            .fields
            .iter()
            .map(|f| f.read(cx).value().trim().to_string())
            .collect();
        let draft = match self.models.read(cx).draft(cx) {
            Ok(draft) => draft,
            Err(error) => {
                self.advanced_open = true;
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let provider = ModelProvider {
            id: self.id.clone().unwrap_or_else(|| {
                format!(
                    "custom-{}-{}",
                    std::process::id(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_nanos()
                )
            }),
            name: values[0].clone(),
            engine: self.engine,
            base_url: values[1].clone(),
            api_key_env: if self.env_auth {
                values[2].clone()
            } else {
                String::new()
            },
            protected_api_key: protected_key,
            models: draft.models,
            source: self.source.clone(),
            model_metadata: draft.metadata,
            claude_models: draft.claude,
        };
        if let Err(error) = provider.validate() {
            self.advanced_open = true;
            self.error = Some(error.to_string());
            cx.notify();
            return;
        }
        let id = provider.id.clone();
        let previous = self
            .app
            .read(cx)
            .store
            .providers
            .iter()
            .enumerate()
            .find(|(_, p)| p.id == id)
            .map(|(index, provider)| (index, provider.clone()));
        let receipt = self.app.update(cx, |app, cx| {
            if let Some(current) = app.store.providers.iter_mut().find(|p| p.id == provider.id) {
                *current = provider;
            } else {
                app.store.providers.push(provider);
            }
            app.connection_settings.saving = true;
            let receipt = app.persist_confirmed();
            cx.notify();
            receipt
        });
        // Keep the dialog and its draft alive until this exact snapshot is durable.
        self.saving = true;
        self.error = None;
        self.models.update(cx, |models, cx| {
            models.disabled = true;
            cx.notify();
        });
        let app = self.app.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = match receipt {
                Ok(receipt) => receipt.wait(cx.background_executor()).await,
                Err(error) => Err(error),
            };
            let failed = result.is_err();
            let _ = cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.connection_settings.saving = false;
                    if failed {
                        // Roll back only this service; preserve unrelated concurrent edits.
                        app.store.providers.retain(|p| p.id != id);
                        if let Some((index, previous)) = previous {
                            app.store
                                .providers
                                .insert(index.min(app.store.providers.len()), previous);
                        }
                        app.dirty = true;
                    }
                    cx.emit(crate::providers::ProviderCatalogChanged);
                    cx.notify();
                })
            });
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.saving = false;
                editor.models.update(cx, |models, cx| {
                    models.disabled = false;
                    cx.notify();
                });
                match result {
                    Ok(()) => {
                        window.close_dialog(cx);
                        if let Some((presentation, page, engine)) = editor.settings_origin {
                            editor.app.update(cx, |app, cx| {
                                if app.settings_ui.open
                                    && !app.closing
                                    && app.settings_ui.presentation_id == presentation
                                    && app.settings_ui.page == page
                                    && app.connection_settings.engine == engine
                                    && editor.engine == engine
                                {
                                    app.open_service_details(
                                        engine,
                                        ModelChannel::Provider(id.clone()),
                                        super::services::DetailTab::Overview,
                                        window,
                                        cx,
                                    );
                                    app.settings_ui.focus.focus(window, cx);
                                }
                            });
                        }
                    }
                    Err(error) => {
                        editor.error = Some(conduit::i18n::format(
                            "notifications.save_failed",
                            &[("error", error)],
                        ));
                        editor.fields[0].read(cx).focus_handle(cx).focus(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

impl ProviderEditor {
    fn discover(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.probing || self.saving || self.engine == Provider::Gemini {
            return;
        }
        let key = if self.env_auth {
            let name = self.fields[2].read(cx).value().trim().to_owned();
            if name.is_empty() {
                Ok(None)
            } else {
                std::env::var(&name).map(Some).map_err(|_| {
                    anyhow::anyhow!(conduit::i18n::format(
                        "settings.models.environment_variable_not_found_you_can_also",
                        &[("name", name.to_string())]
                    ))
                })
            }
        } else if !self.key.read(cx).value().trim().is_empty() {
            Ok(Some(self.key.read(cx).value().trim().to_owned()))
        } else {
            self.protected_key
                .as_deref()
                .map(crate::providers::credentials::unprotect)
                .transpose()
        };
        let key = match key {
            Ok(key) => key,
            Err(error) => {
                self.error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let base = self.fields[1].read(cx).value().trim().to_owned();
        if let Err(error) = crate::providers::discovery::endpoint(&base) {
            self.error = Some(error.to_string());
            cx.notify();
            return;
        }
        let engine = self.engine;
        self.probing = true;
        self.models.update(cx, |models, cx| {
            models.disabled = true;
            cx.notify();
        });
        self.error = None;
        self.feedback = None;
        cx.notify();
        self.probe_task = Some(cx.spawn_in(window, async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        crate::providers::discovery::fetch(engine, &base, key.as_deref())
                    })
                    .await;
            let _ = this.update_in(cx, |editor, window, cx| {
                editor.probe_task = None;
                editor.probing = false;
                editor.models.update(cx, |models, cx| {
                    models.disabled = false;
                    cx.notify();
                });
                match result {
                    Ok(models) => {
                        let count = models.len();
                        editor
                            .models
                            .update(cx, |editor, cx| editor.set_catalog(models, window, cx));
                        editor.feedback = Some(conduit::i18n::format(
                            "settings.models.catalog_request_succeeded_read_models_generation_has",
                            &[("arg0", format!("{}", count))],
                        ));
                    }
                    Err(error) => editor.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn stop_discovery(&mut self, cx: &mut Context<Self>) {
        if !self.probing {
            return;
        }
        self.probe_task = None;
        self.probing = false;
        self.models.update(cx, |models, cx| {
            models.disabled = false;
            cx.notify();
        });
        self.feedback =
            Some(conduit::i18n::text_static("settings.models.discovery_stopped").into());
        cx.notify();
    }
}

fn provider_field_label(label: &'static str, required: bool) -> impl IntoElement {
    h_flex()
        .gap_1()
        .text_size(ui_text_size(14.))
        .font_medium()
        .child(label)
        .when(required, |row| {
            row.child(div().text_color(rgb(palette().danger_text)).child("*"))
        })
}

impl ProviderEditor {
    fn credentials_field(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let env_auth = self.env_auth;
        let label = if env_auth {
            conduit::i18n::text_static("settings.models.api_key_environment_variable_name")
        } else {
            "API Key"
        };
        v_flex()
            .w_full()
            .debug_selector(|| "provider-editor-field-2".into())
            .gap_2()
            .child(provider_field_label(label, false))
            .child(if env_auth {
                settings_input(&self.fields[2])
                    .disabled(self.probing || self.saving)
                    .aria_label(label)
            } else {
                settings_input(&self.key)
                    .mask_toggle()
                    .disabled(self.probing || self.saving)
                    .aria_label(label)
            })
            .child(
                div()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(palette().muted))
                    .child(if env_auth {
                        conduit::i18n::text_static(
                            "settings.models.only_the_variable_name_is_saved_restart",
                        )
                    } else if self.protected_key.is_some() {
                        conduit::i18n::text_static(
                            "settings.models.credentials_saved_leave_empty_to_keep_them",
                        )
                    } else {
                        conduit::i18n::text_static(
                            "settings.models.credentials_are_encrypted_for_the_current_windows",
                        )
                    }),
            )
            .when(!env_auth && self.protected_key.is_some(), |body| {
                body.child(
                    Button::new("clear-provider-key")
                        .small()
                        .h(ui_text_size(32.))
                        .text_size(ui_text_size(14.))
                        .ghost()
                        .label(conduit::i18n::text_static(
                            "settings.models.remove_saved_credentials",
                        ))
                        .disabled(self.probing || self.saving)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.protected_key = None;
                            this.key.update(cx, |key, cx| key.set_value("", window, cx));
                            cx.notify();
                        })),
                )
            })
    }

    fn advanced_fields(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut engines = h_flex().gap_2().flex_wrap();
        for (i, engine) in [Provider::Codex, Provider::Claude, Provider::Gemini]
            .into_iter()
            .enumerate()
        {
            engines = engines.child(
                Button::new(("custom-provider-engine", i))
                    .outline()
                    .small()
                    .h(ui_text_size(32.))
                    .text_size(ui_text_size(14.))
                    .label(engine.label())
                    .disabled(self.id.is_some() || self.probing || self.saving)
                    .selected(self.engine == engine)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.engine = engine;
                        this.models.update(cx, |models, cx| {
                            models.engine = engine;
                            cx.notify();
                        });
                        this.feedback = None;
                        cx.notify();
                    })),
            );
        }
        let mut authentication = h_flex().gap_2().flex_wrap();
        for (id, label, env_auth) in [
            ("auth-direct", "API Key", false),
            (
                "auth-env",
                conduit::i18n::text_static("settings.models.environment_variable"),
                true,
            ),
        ] {
            authentication = authentication.child(
                Button::new(id)
                    .small()
                    .h(ui_text_size(32.))
                    .text_size(ui_text_size(14.))
                    .outline()
                    .label(label)
                    .selected(self.env_auth == env_auth)
                    .disabled(self.probing || self.saving)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.env_auth = env_auth;
                        this.feedback = None;
                        cx.notify();
                    })),
            );
        }
        let editor = cx.entity();
        settings_accordion(
            "provider-advanced-toggle",
            div()
                .debug_selector(|| "provider-advanced-toggle".into())
                .child(conduit::i18n::text_static(
                    "settings.models.advanced_options",
                )),
            self.advanced_open,
            v_flex()
                .debug_selector(|| "provider-advanced-fields".into())
                .w_full()
                .py_2()
                .gap_3()
                .child(
                    h_flex()
                        .items_start()
                        .flex_wrap()
                        .gap_4()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(180.))
                                .gap_2()
                                .child(provider_field_label(
                                    conduit::i18n::text_static("settings.models.service_engine"),
                                    false,
                                ))
                                .child(engines),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(180.))
                                .gap_2()
                                .child(provider_field_label(
                                    conduit::i18n::text_static("settings.models.authentication"),
                                    false,
                                ))
                                .child(authentication),
                        ),
                )
                .child(
                    v_flex()
                        .debug_selector(|| "provider-editor-field-3".into())
                        .border_t_1()
                        .border_color(rgb(palette().border))
                        .pt_4()
                        .gap_2()
                        .child(self.models.clone()),
                ),
            move |open, _, cx| {
                editor.update(cx, |editor, cx| {
                    editor.advanced_open = open;
                    cx.notify();
                })
            },
        )
    }
}

impl Render for ProviderEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = &self.subscriptions;
        let references = self
            .id
            .as_deref()
            .map(|id| self.app.read(cx).provider_references(id))
            .unwrap_or_default();
        let shared = !references.is_empty();
        let name_label = conduit::i18n::text_static("settings.config_editor.service_name");
        let endpoint_label = conduit::i18n::text_static("settings.models.request_address");
        let initial = self.fields[0]
            .read(cx)
            .value()
            .trim()
            .chars()
            .next()
            .map(|letter| letter.to_uppercase().to_string())
            .unwrap_or_else(|| "+".into());
        let form = v_flex()
            .id("provider-editor-body")
            .debug_selector(|| "provider-editor-body".into())
            .w_full()
            .text_size(ui_text_size(14.))
            .min_h_0()
            .max_h((window.viewport_size().height - px(210.)).max(px(120.)))
            .overflow_y_scroll()
            .gap_3()
            .when(shared, |form| {
                form.child(
                    v_flex()
                        .id("provider-editor-shared-scope")
                        .debug_selector(|| "provider-editor-shared-scope".into())
                        .w_full()
                        .gap_1()
                        .pb_3()
                        .border_b_1()
                        .border_color(rgb(palette().border))
                        .child(div().font_medium().text_size(ui_text_size(14.)).child(
                            conduit::i18n::format(
                                "settings.models.shared_configuration",
                                &[("count", references.len().to_string())],
                            ),
                        ))
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .line_height(relative(1.5))
                                .text_color(rgb(palette().muted))
                                .child(conduit::i18n::text_static(
                                    "settings.models.shared_configuration_scope",
                                )),
                        ),
                )
            })
            .child(
                v_flex()
                    .debug_selector(|| "provider-editor-field-0".into())
                    .gap_2()
                    .child(provider_field_label(name_label, true))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                h_flex()
                                    .size(ui_text_size(24.))
                                    .flex_shrink_0()
                                    .items_center()
                                    .justify_center()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(palette().border))
                                    .bg(rgb(palette().surface_strong))
                                    .text_color(rgb(palette().muted))
                                    .text_size(ui_text_size(14.))
                                    .font_medium()
                                    .child(initial),
                            )
                            .child(
                                div().flex_1().min_w_0().child(
                                    settings_input(&self.fields[0])
                                        .disabled(self.probing || self.saving)
                                        .aria_label(name_label),
                                ),
                            ),
                    ),
            )
            .child(self.credentials_field(cx))
            .child(
                v_flex()
                    .debug_selector(|| "provider-editor-field-1".into())
                    .gap_2()
                    .child(provider_field_label(endpoint_label, true))
                    .child(
                        settings_input(&self.fields[1])
                            .disabled(self.probing || self.saving)
                            .aria_label(endpoint_label),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(conduit::i18n::text_static(
                                "settings.models.endpoint_version_hint",
                            )),
                    ),
            )
            .child(self.advanced_fields(cx))
            .when_some(self.feedback.clone(), |body, message| {
                body.child(div().text_size(ui_text_size(12.)).child(message))
            })
            .when_some(self.error.clone(), |body, error| {
                body.child(
                    div()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(palette().danger_text))
                        .child(error),
                )
            });
        v_flex().w_full().min_h_0().gap_3().child(form).child(
            h_flex()
                .debug_selector(|| "provider-editor-actions".into())
                .w_full()
                .flex_shrink_0()
                .border_t_1()
                .border_color(rgb(palette().border))
                .pt_3()
                .justify_end()
                .flex_wrap()
                .gap_2()
                .child(
                    Button::new("custom-provider-cancel")
                        .ghost()
                        .small()
                        .h(ui_text_size(32.))
                        .text_size(ui_text_size(14.))
                        .label(if self.confirm_discard {
                            conduit::i18n::text_static("settings.config_editor.continue_editing")
                        } else {
                            conduit::i18n::text_static("git_branches.cancel")
                        })
                        .disabled(self.saving)
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.confirm_discard {
                                this.confirm_discard = false;
                                this.fields[0].read(cx).focus_handle(cx).focus(window, cx);
                                cx.notify();
                            } else if this.can_close(cx) {
                                window.close_dialog(cx);
                            }
                        })),
                )
                .when(self.probing, |row| {
                    row.child(
                        Button::new("custom-provider-stop-discovery")
                            .debug_selector(|| "custom-provider-stop-discovery".into())
                            .ghost()
                            .small()
                            .h(ui_text_size(32.))
                            .text_size(ui_text_size(14.))
                            .label(conduit::i18n::text_static("settings.models.stop_waiting"))
                            .on_click(cx.listener(|this, _, _, cx| this.stop_discovery(cx))),
                    )
                })
                .when(self.confirm_discard, |row| {
                    row.child(
                        Button::new("custom-provider-discard")
                            .label(conduit::i18n::text_static(
                                "settings.config_editor.discard_unsaved_changes",
                            ))
                            .small()
                            .h(ui_text_size(32.))
                            .text_size(ui_text_size(14.))
                            .ghost()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                })
                .child(
                    Button::new("custom-provider-save")
                        .primary()
                        .small()
                        .h(ui_text_size(32.))
                        .text_size(ui_text_size(14.))
                        .loading(self.saving)
                        .label(conduit::i18n::text_static(if shared {
                            "settings.models.save_shared_configuration"
                        } else {
                            "settings.models.save_service"
                        }))
                        .disabled(self.probing || self.saving)
                        .on_click(cx.listener(|this, _, w, cx| this.save(w, cx))),
                ),
        )
    }
}

impl ConduitApp {
    pub(in crate::app) fn open_provider_editor(
        &mut self,
        provider: Option<ModelProvider>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing || self.connection_settings.saving {
            return;
        }
        let provider = match provider
            .map(|provider| provider.into_local(&self.ccs.database_path))
            .transpose()
        {
            Ok(provider) => provider,
            Err(error) => {
                window.push_notification(Notification::error(error.to_string()), cx);
                return;
            }
        };
        let title = if provider.is_some() {
            conduit::i18n::text_static("settings.models.edit_model_service")
        } else {
            conduit::i18n::text_static("settings.models.add_model_service")
        };
        let app = cx.entity();
        // The app is already being updated, so the editor must not read it here.
        let engine = self.connection_settings.engine;
        let settings_origin =
            (provider.is_none() && self.settings_ui.open && matches!(self.settings_ui.page, 3 | 8))
                .then_some((
                    self.settings_ui.presentation_id,
                    self.settings_ui.page,
                    engine,
                ));
        let editor = cx.new(|cx| {
            let mut editor = ProviderEditor::new(app, provider, engine, window, cx);
            editor.settings_origin = settings_origin;
            editor
        });
        window.open_dialog(cx, move |dialog, window, cx| {
            let width = (window.viewport_size().width - px(48.))
                .clamp(px(0.), ui_text_size(640.).to_pixels(window.rem_size()));
            let editor = editor.clone();
            let dismiss = editor.clone();
            let saving = editor.read(cx).saving;
            dialog
                .w(width)
                .centered()
                .overlay_closable(false)
                .keyboard(!saving)
                .close_button(!saving)
                .on_cancel(move |_, _, cx| dismiss.update(cx, |editor, cx| editor.can_close(cx)))
                .title(title)
                .content(move |content, _, _| content.child(editor.clone()))
        });
    }

    pub(in crate::app) fn reload_all_models_async(
        &mut self,
        refresh: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing || self.connection_settings.syncing || self.connection_settings.saving {
            return;
        }
        self.ensure_opencode_models(refresh, cx);
        // Opening settings uses the durable import. Only an explicit refresh reads external files.
        if !refresh {
            return;
        }
        self.connection_settings.syncing = true;
        cx.notify();
        // Reading the CLI config files and the cc-switch SQLite database must
        // not block the first frame of the settings dialog (or the UI thread at
        // all); publish the result when the background read finishes.
        cx.spawn_in(window, async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    (
                        models::load(Provider::Claude),
                        models::load(Provider::Codex),
                        ccs::load(),
                    )
                })
                .await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.connection_settings.syncing = false;
                let claude = this.store.cache_model_catalog(Provider::Claude, loaded.0);
                let codex = this.store.cache_model_catalog(Provider::Codex, loaded.1);
                this.catalogs.insert(Provider::Claude, claude);
                this.catalogs.insert(Provider::Codex, codex);
                this.store.refresh_ccs_providers(&loaded.2);
                this.ccs = this
                    .store
                    .ccs_catalog
                    .clone()
                    .unwrap_or_else(|| loaded.2.clone());
                this.ccs.error = loaded.2.error;
                this.ccs.note = loaded.2.note;
                cx.emit(crate::providers::ProviderCatalogChanged);
                if this.writable {
                    this.persist();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn models_source_group(&self, engine: Provider, view: Entity<Self>) -> SettingGroup {
        SettingGroup::new()
            .variant(GroupBoxVariant::Normal)
            .content_style(&settings_group_style().p_0().border_0())
            .items(self.models_source_items(engine, view))
    }

    pub(super) fn models_source_items(
        &self,
        engine: Provider,
        view: Entity<Self>,
    ) -> Vec<SettingItem> {
        let expanded = self.connection_settings.sources_expanded;
        let config_path = self
            .catalogs
            .get(&engine)
            .map(|catalog| display_path(&catalog.config_path))
            .unwrap_or_else(|| "—".into());
        let ccs_model_count: usize = self
            .ccs
            .providers
            .iter()
            .map(|entry| entry.models.len())
            .sum();
        let ccs_summary = conduit::i18n::format(
            "settings.models.ccs_providers_models",
            &[
                ("arg0", format!("{}", self.ccs.providers.len())),
                ("arg1", format!("{}", ccs_model_count)),
            ],
        );
        let mut fields = vec![
            value_item(engine.label(), config_path),
            value_item("cc-switch", display_path(&self.ccs.database_path)),
            value_item(
                conduit::i18n::text_static("settings.models.loaded"),
                ccs_summary,
            ),
        ];
        if self.ccs.error.is_none()
            && let Some(note) = self.ccs.note.clone()
        {
            fields.push(
                SettingItem::new(
                    conduit::i18n::text_static("settings.models.description"),
                    paragraph_field(note),
                )
                .layout(Axis::Vertical),
            );
        }
        let sources = SettingItem::render(move |options, window, cx| {
            let view = view.clone();
            settings_accordion(
                "settings-models-sources",
                conduit::i18n::text_static("settings.models.view_configuration_sources"),
                expanded,
                accordion_fields(&fields, options, window, cx),
                move |open, _, cx| {
                    view.update(cx, |app, cx| {
                        app.connection_settings.sources_expanded = open;
                        cx.notify();
                    })
                },
            )
        })
        .keywords([
            conduit::i18n::text_static("settings.models.configuration_sources"),
            "CCS",
            "cc-switch",
        ]);
        let mut items = vec![sources];
        if let Some(error) = self.ccs.error.clone() {
            items.push(
                SettingItem::new(
                    conduit::i18n::text_static("settings.models.read_failed"),
                    error_field(error),
                )
                .layout(Axis::Vertical)
                .keywords([conduit::i18n::text_static("settings.models.error")]),
            );
        }
        items
    }

    pub(super) fn models_provider_group(
        &self,
        provider: Provider,
        view: Entity<Self>,
    ) -> SettingGroup {
        let (items, note) = self.models_provider_items(provider, view);
        let group = SettingGroup::new()
            .variant(GroupBoxVariant::Normal)
            .content_style(&settings_group_style().p_0().border_0())
            .title(if provider == Provider::OpenCode {
                conduit::i18n::text_static("settings.models.opencode_native_models")
            } else {
                conduit::i18n::text_static("settings.models.cli_defaults")
            })
            .items(items);
        if let Some(note) = note {
            group.footer(move |_, _| note.clone())
        } else {
            group
        }
    }

    pub(super) fn models_provider_items(
        &self,
        provider: Provider,
        view: Entity<Self>,
    ) -> (Vec<SettingItem>, Option<String>) {
        let catalog = self.engine_catalog(provider);
        let current = catalog
            .and_then(|catalog| catalog.current.clone())
            .unwrap_or_else(|| conduit::i18n::text_static("generation.cli_default").into());
        let config_path = catalog
            .map(|catalog| display_path(&catalog.config_path))
            .unwrap_or_else(|| "—".into());
        let model_count = self.managed_native_models(provider, true).len();
        let error = catalog.and_then(|catalog| catalog.error.clone());
        let note = catalog.and_then(|catalog| catalog.note.clone());
        let expanded = self.connection_settings.models_expanded;
        let closing = self.closing;
        let mut fields = vec![value_item(
            conduit::i18n::text_static("settings.general.configuration_file"),
            config_path,
        )];
        if let Some(path) = catalog.and_then(|catalog| catalog.catalog_path.as_deref()) {
            fields.push(value_item(
                conduit::i18n::text_static("settings.models.model_catalog"),
                display_path(path),
            ));
        }
        if let Some(endpoint) = catalog.and_then(|catalog| catalog.endpoint.clone()) {
            fields.push(value_item(
                conduit::i18n::text_static("settings.models.interface"),
                endpoint,
            ));
        }
        if let Some(detail) = catalog.and_then(|catalog| catalog.detail.clone()) {
            fields.push(value_item(
                conduit::i18n::text_static("settings.models.additional_configuration"),
                detail,
            ));
        }
        fields.push(
            SettingItem::new(
                conduit::i18n::text_static("settings.models.model_list"),
                self.managed_models_field(provider, view.clone()),
            )
            .layout(Axis::Vertical),
        );
        let summary = SettingItem::render(move |options, window, cx| {
            let toggle = view.clone();
            let refresh = view.clone();
            let fields = accordion_fields(&fields, options, window, cx);
            settings_accordion(
                "settings-models-expand",
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(conduit::i18n::text_static(
                        "settings.models.manage_model_catalog",
                    ))
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(conduit::i18n::format(
                                "settings.models.model_definitions_generation_not_verified",
                                &[("model_count", model_count.to_string())],
                            )),
                    ),
                expanded,
                v_flex()
                    .gap_2()
                    .when(provider == Provider::OpenCode, |panel| {
                        panel.child(
                            Button::new("settings-opencode-refresh")
                                .ghost()
                                .small()
                                .h(ui_text_size(32.))
                                .text_size(ui_text_size(14.))
                                .label(conduit::i18n::text_static("settings.models.refresh_models"))
                                .disabled(closing)
                                .on_click(move |_, _, cx| {
                                    refresh
                                        .update(cx, |app, cx| app.ensure_opencode_models(true, cx))
                                }),
                        )
                    })
                    .child(fields),
                move |open, _, cx| {
                    toggle.update(cx, |app, cx| {
                        app.connection_settings.models_expanded = open;
                        cx.notify();
                    })
                },
            )
        })
        .keywords([
            conduit::i18n::text_static("settings.models.model_list"),
            conduit::i18n::text_static("chat.default"),
            conduit::i18n::text_static("settings.models.catalog"),
        ]);
        let mut items = vec![
            value_item(
                conduit::i18n::text_static("settings.models.cli_configured_default_model"),
                current,
            ),
            summary,
        ];
        if let Some(error) = error {
            items.push(
                SettingItem::new(
                    conduit::i18n::text_static("settings.models.read_failed"),
                    error_field(error),
                )
                .layout(Axis::Vertical)
                .keywords([conduit::i18n::text_static("settings.models.error")]),
            );
        }
        (items, note)
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{ConduitApp, ProviderEditor, Store};
    use gpui_kit::ParentElement as _;
    use gpui_kit::component::WindowExt as _;

    #[gpui_kit::test]
    fn provider_editor_tracks_fields_and_credentials_without_persisting_drafts(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        cx.update(gpui_kit::init);
        cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                ConduitApp::coding_fixture(window, cx, Ok(Store::default()), false, false)
            });
            let engine = app.read(cx).connection_settings.engine;
            let editor = cx.new(|cx| ProviderEditor::new(app.clone(), None, engine, window, cx));
            let provider_count = app.read(cx).store.providers.len();
            editor.update(cx, |editor, cx| {
                assert!(editor.can_close(cx));
                editor.key.update(cx, |input, cx| {
                    input.set_value("synthetic-unsaved-key", window, cx)
                });
                assert!(!editor.can_close(cx));
                assert!(editor.confirm_discard);
                assert_eq!(app.read(cx).store.providers.len(), provider_count);
                editor
                    .key
                    .update(cx, |input, cx| input.set_value("", window, cx));
                assert!(editor.can_close(cx));
                editor.fields[2].update(cx, |input, cx| input.set_value("MODEL_KEY", window, cx));
                assert!(!editor.can_close(cx));
                editor.fields[2].update(cx, |input, cx| input.set_value("", window, cx));
                editor.env_auth = !editor.initial.2;
                assert!(!editor.can_close(cx));
                editor.env_auth = false;
                editor.fields[0].update(cx, |input, cx| input.set_value("Unsaved", window, cx));
                editor.fields[1].update(cx, |input, cx| {
                    input.set_value("https://example.invalid/v1", window, cx)
                });
                editor.advanced_open = false;
                editor.save(window, cx);
                assert!(editor.error.is_some());
                assert!(
                    editor.advanced_open,
                    "invalid model fields must be revealed"
                );
                assert_eq!(editor.fields[0].read(cx).value().as_str(), "Unsaved");
                assert_eq!(app.read(cx).store.providers.len(), provider_count);
            });
            gpui_kit::component::Root::new(app, window, cx)
        });
    }

    fn settle_editor(
        editor: &gpui_kit::Entity<ProviderEditor>,
        cx: &mut gpui_kit::VisualTestContext,
    ) {
        for _ in 0..200 {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(20));
            cx.run_until_parked();
            if !editor.read_with(cx, |editor, _| editor.saving) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("service editor save did not complete");
    }

    #[gpui_kit::test]
    fn provider_editor_commits_before_revealing_service_and_preserves_context(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        cx.update(gpui_kit::init);
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let output = slot.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let mut store = Store::default();
            let provider = super::ModelProvider {
                id: "durable-editor".into(),
                name: "Original service".into(),
                engine: super::Provider::Codex,
                base_url: "https://example.invalid/v1".into(),
                api_key_env: String::new(),
                protected_api_key: None,
                models: vec!["fixture-model".into()],
                source: Default::default(),
                model_metadata: vec![],
                claude_models: None,
            };
            store.providers.push(provider.clone());
            let app = cx.new(|cx| {
                let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
                app.startup = None;
                app.connection_settings.engine = super::Provider::Codex;
                app.connection_settings.syncing = true;
                app.persistence = crate::persistence::Persistence::with_writer(|_| {
                    Err("synthetic write failure".into())
                });
                app
            });
            let editor = cx.new(|cx| {
                ProviderEditor::new(
                    app.clone(),
                    Some(provider),
                    super::Provider::Codex,
                    window,
                    cx,
                )
            });
            *output.borrow_mut() = Some((app.clone(), editor));
            gpui_kit::component::Root::new(app, window, cx)
        });
        let (app, editor) = slot.borrow().clone().unwrap();
        let defaults = app.read_with(cx, |app, _| {
            serde_json::to_value(&app.store.session_defaults).unwrap()
        });
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.settings_ui.page = 3;
                app.open_settings(window, cx);
            });
            let content = editor.clone();
            window.open_dialog(cx, move |dialog, _, _| {
                let content = content.clone();
                dialog.content(move |container, _, _| container.child(content.clone()))
            });
            editor.update(cx, |editor, cx| {
                editor.fields[0]
                    .update(cx, |input, cx| input.set_value("Draft service", window, cx));
                editor.save(window, cx);
                assert!(editor.saving, "enqueue is not a completed save");
                assert!(!editor.can_close(cx), "save must keep the draft alive");
            })
        });
        settle_editor(&editor, cx);
        cx.update(|window, cx| {
            assert_eq!(app.read(cx).store.providers[0].name, "Original service");
            assert_eq!(app.read(cx).settings_ui.page, 3);
            assert!(app.read(cx).connection_settings.service_selection.is_none());
            assert_eq!(window.active_dialog_count(cx), 2);
            editor.update(cx, |editor, cx| {
                assert!(
                    editor
                        .error
                        .as_ref()
                        .is_some_and(|error| error.contains("synthetic write failure"))
                );
                assert_eq!(editor.fields[0].read(cx).value().as_str(), "Draft service");
            });
            app.update(cx, |app, _| {
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()))
            });
            editor.update(cx, |editor, cx| editor.save(window, cx));
        });
        settle_editor(&editor, cx);
        assert_eq!(
            app.read_with(cx, |app, _| app.store.providers[0].name.clone()),
            "Draft service"
        );
        assert!(editor.read_with(cx, |editor, _| editor.error.is_none()));
        cx.update(|window, cx| {
            assert_eq!(window.active_dialog_count(cx), 1);
            let app = app.read(cx);
            assert_eq!(app.settings_ui.page, 3, "editing keeps the CLI setup page");
            assert!(app.settings_ui.open);
            assert!(app.connection_settings.service_selection.is_none());
            assert!(!app.connection_settings.service_detail_open);
            assert_eq!(
                serde_json::to_value(&app.store.session_defaults).unwrap(),
                defaults
            );
        });
        // New services are revealed only in the exact settings context that opened
        // the editor. Other entry points and navigation during a save remain alone.
        for (source, origin_page, page, engine, reopen) in [
            (true, 3, 3, super::Provider::Codex, false),
            (true, 8, 8, super::Provider::Codex, false),
            (false, 8, 8, super::Provider::Codex, false),
            (true, 8, 10, super::Provider::Codex, false),
            (true, 8, 8, super::Provider::Claude, false),
            (true, 8, 8, super::Provider::Codex, true),
        ] {
            let prior_selection = app.read_with(cx, |app, _| {
                app.connection_settings.service_selection.clone()
            });
            let next_editor = cx.update(|window, cx| {
                app.update(cx, |app, _| {
                    app.settings_ui.page = origin_page;
                    app.connection_settings.engine = super::Provider::Codex;
                });
                let presentation = app.read(cx).settings_ui.presentation_id;
                let provider = app.read(cx).store.providers[0].clone();
                let next_editor = cx.new(|cx| {
                    ProviderEditor::new(
                        app.clone(),
                        Some(provider),
                        super::Provider::Codex,
                        window,
                        cx,
                    )
                });
                let content = next_editor.clone();
                window.open_dialog(cx, move |dialog, _, _| {
                    let content = content.clone();
                    dialog.content(move |container, _, _| container.child(content.clone()))
                });
                next_editor.update(cx, |editor, cx| {
                    editor.id = None;
                    editor.settings_origin =
                        source.then_some((presentation, origin_page, super::Provider::Codex));
                    editor.save(window, cx);
                });
                app.update(cx, |app, _| {
                    app.settings_ui.page = page;
                    app.connection_settings.engine = engine;
                    if reopen {
                        app.settings_ui.presentation_id = presentation.wrapping_add(1);
                    }
                });
                next_editor
            });
            settle_editor(&next_editor, cx);
            app.read_with(cx, |app, _| {
                let provider = app.store.providers.last().unwrap();
                assert_eq!(provider.name, "Draft service");
                assert_ne!(provider.id, "durable-editor");
                if source && page == origin_page && engine == super::Provider::Codex && !reopen {
                    assert_eq!(app.settings_ui.page, 8);
                    assert_eq!(
                        app.connection_settings.service_selection,
                        Some((engine, super::ModelChannel::Provider(provider.id.clone())))
                    );
                } else {
                    assert_eq!(app.settings_ui.page, page);
                    assert_eq!(app.connection_settings.engine, engine);
                    assert_eq!(app.connection_settings.service_selection, prior_selection);
                }
                assert_eq!(
                    serde_json::to_value(&app.store.session_defaults).unwrap(),
                    defaults
                );
            });
        }
    }

    #[gpui_kit::test]
    fn imported_provider_editor_preserves_credentials_and_rolls_back_failed_transfer(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::providers::{ModelProvider, ProviderSource, RuntimeRoute, credentials};
        let _locale = crate::test_support::chinese();
        cx.update(gpui_kit::init);
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let output = slot.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let mut provider: ModelProvider = serde_json::from_value(serde_json::json!({
                "id":"ccs:codex:editor", "name":"Imported", "engine":"Codex",
                "base_url":"https://old.invalid/v1", "api_key_env":"", "models":["fixture-model"]
            }))
            .unwrap();
            let mut route = RuntimeRoute::endpoint(
                super::Provider::Codex,
                "Imported",
                &provider.base_url,
                Some("fixture-key".into()),
            );
            route.config.get_mut("model_providers").unwrap()["conduit"]["http_headers"] =
                serde_json::json!({"x-test":"fixture-header"});
            provider.source = ProviderSource::Ccs {
                id: "editor".into(),
                protected_route: Some(
                    credentials::protect(&serde_json::to_string(&route).unwrap()).unwrap(),
                ),
            };
            let original = serde_json::to_value(&provider).unwrap();
            let draft = provider
                .clone()
                .into_local(std::path::Path::new("missing-editor-ccs.db"))
                .unwrap();
            let app = cx.new(|cx| {
                let mut app = ConduitApp::coding_fixture(
                    window,
                    cx,
                    Ok(Store {
                        providers: vec![provider],
                        ccs_catalog: Some(Default::default()),
                        ..Default::default()
                    }),
                    false,
                    false,
                );
                app.startup = None;
                app.persistence = crate::persistence::Persistence::with_writer(|_| {
                    Err("synthetic transfer failure".into())
                });
                app
            });
            let editor = cx.new(|cx| {
                ProviderEditor::new(app.clone(), Some(draft), super::Provider::Codex, window, cx)
            });
            editor.update(cx, |editor, cx| {
                assert!(editor.can_close(cx));
                assert!(
                    editor.key.read(cx).value().is_empty(),
                    "credentials stay out of the input text"
                );
            });
            assert!(serde_json::to_value(&app.read(cx).store.providers[0]).unwrap() == original);
            *output.borrow_mut() = Some((app.clone(), editor, original));
            gpui_kit::component::Root::new(app, window, cx)
        });
        let (app, editor, original) = slot.borrow().clone().unwrap();
        cx.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.fields[0].update(cx, |input, cx| {
                    input.set_value("Locally managed", window, cx)
                });
                editor.fields[1].update(cx, |input, cx| {
                    input.set_value("https://local.invalid/v1", window, cx)
                });
                editor.save(window, cx);
                assert!(editor.saving);
            })
        });
        settle_editor(&editor, cx);
        app.read_with(cx, |app, _| {
            assert!(serde_json::to_value(&app.store.providers[0]).unwrap() == original)
        });
        assert!(editor.read_with(cx, |editor, _| editor.error.is_some()));
        cx.update(|window, cx| {
            app.update(cx, |app, _| {
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()))
            });
            editor.update(cx, |editor, cx| editor.save(window, cx));
        });
        settle_editor(&editor, cx);
        app.read_with(cx, |app, _| {
            let provider = &app.store.providers[0];
            assert!(provider.source.is_local());
            assert_eq!(provider.id, "ccs:codex:editor");
            assert_eq!(provider.name, "Locally managed");
            let route = provider
                .runtime_route(std::path::Path::new("missing-editor-ccs.db"))
                .unwrap();
            assert!(route.env["CONDUIT_PROVIDER_API_KEY"] == "fixture-key");
            assert!(
                route.config["model_providers"]["conduit"]["http_headers"]["x-test"]
                    == "fixture-header"
            );
            assert_eq!(
                route.config["model_providers"]["conduit"]["base_url"],
                "https://local.invalid/v1"
            );
        });
        assert!(editor.read_with(cx, |editor, _| editor.error.is_none()));
    }

    #[gpui_kit::test]
    fn provider_editor_stops_waiting_without_losing_fields_or_accepting_stale_results(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        cx.update(gpui_kit::init);
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let output = slot.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                ConduitApp::coding_fixture(window, cx, Ok(Store::default()), false, false)
            });
            let editor = cx.new(|cx| {
                ProviderEditor::new(app.clone(), None, super::Provider::Codex, window, cx)
            });
            editor.update(cx, |editor, cx| {
                editor.fields[0].update(cx, |input, cx| {
                    input.set_value("Keep this draft", window, cx)
                });
                editor.probing = true;
                editor.models.update(cx, |models, _| models.disabled = true);
                editor.probe_task = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    let _ = this.update_in(cx, |editor, _, _| {
                        editor.feedback = Some("stale result".into())
                    });
                }));
            });
            *output.borrow_mut() = Some(editor);
            gpui_kit::component::Root::new(app, window, cx)
        });
        let editor = slot.borrow().clone().unwrap();
        cx.update(|_, cx| {
            editor.update(cx, |editor, cx| {
                editor.stop_discovery(cx);
                assert!(!editor.probing);
                assert!(!editor.models.read(cx).disabled);
                assert!(!editor.can_close(cx));
                assert!(
                    editor.confirm_discard,
                    "closing offers the normal dirty-draft choice"
                );
            })
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
        editor.read_with(cx, |editor, cx| {
            assert_eq!(
                editor.fields[0].read(cx).value().as_str(),
                "Keep this draft"
            );
            assert_ne!(editor.feedback.as_deref(), Some("stale result"));
        });
    }
    use gpui_kit::AppContext as _;
}
