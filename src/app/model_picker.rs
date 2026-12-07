//! Provider, permission, and model selection controls.

use super::generation::GenerationKind;
use super::settings::settings_choice;
use super::*;
use gpui_kit::component::tag::Tag;

#[cfg(all(test, feature = "ui-tests"))]
mod reasoning_tests;

// Keep notifications local. Observing the parent ConduitApp here creates a
// parent/child invalidation cycle while the popover is open.
struct SessionModelPicker {
    app: Entity<ConduitApp>,
    session_id: u64,
    binding: composer::ComposerBinding,
    search: Entity<InputState>,
    refresh_revision: u64,
    refresh_glyph: glyph_swap::GlyphSwap<(u64, bool)>,
    _subscriptions: Vec<Subscription>,
}

impl SessionModelPicker {
    fn update_app<R>(
        &self,
        cx: &mut App,
        action: impl FnOnce(&mut ConduitApp, &mut Context<ConduitApp>) -> R,
    ) -> Option<R> {
        self.app.update(cx, |app, cx| {
            app.with_composer(self.binding.clone(), cx, action)
        })
    }

    fn new(
        app: Entity<ConduitApp>,
        session_id: u64,
        binding: composer::ComposerBinding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(conduit::i18n::text_static(
                "model_picker.search_model_names_or_ids",
            ))
        });
        let subscriptions = vec![
            cx.subscribe(
                &app,
                |_, _, _: &crate::providers::ProviderCatalogChanged, cx| cx.notify(),
            ),
            cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        Self {
            app,
            session_id,
            binding,
            search,
            refresh_revision: 0,
            refresh_glyph: Default::default(),
            _subscriptions: subscriptions,
        }
    }
}

impl Render for SessionModelPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = self.app.read(cx);
        let selection = app.composer_selection_for(&self.binding);
        let capabilities = app.reasoning_capabilities(&selection);
        let engine = selection.engine;
        let channel = selection.channel;
        let selected = selection.model;
        let effort = capabilities.constrain(selection.effort);
        let native_models = if matches!(
            engine,
            Provider::OpenCode | Provider::Qoder | Provider::Gemini
        ) {
            let catalog_models = app
                .composer_channel_models(&self.binding, engine, &ModelChannel::Cli)
                .1;
            if !catalog_models.is_empty() {
                catalog_models
            } else {
                app.native_model_preferences(engine)
                    .merge(&selection.opencode.models(), false)
            }
        } else {
            vec![]
        };
        let mut models = if matches!(
            engine,
            Provider::OpenCode | Provider::Qoder | Provider::Gemini
        ) && channel == ModelChannel::Cli
        {
            native_models.clone()
        } else {
            app.composer_channel_models(&self.binding, engine, &channel)
                .1
        };
        let variants = selection.opencode.variants();
        let variant = selection.opencode.variant.clone();
        // Native OpenCode providers are encoded in provider/model IDs. Keep
        // the CLI route and filter within its actual catalog, never inventing
        // an API endpoint or copying credentials into a custom provider.
        let native_provider = (engine == Provider::OpenCode && channel == ModelChannel::Cli)
            .then(|| {
                selected
                    .as_deref()
                    .filter(|id| native_models.iter().any(|model| model.id == *id))?
                    .split_once('/')
                    .map(|(p, _)| p.to_string())
            })
            .flatten();
        let native_providers: BTreeMap<String, String> = if engine == Provider::OpenCode {
            let mut providers = BTreeMap::new();
            for model in &native_models {
                if let Some((provider, _)) = model.id.split_once('/') {
                    providers
                        .entry(provider.to_string())
                        .or_insert_with(|| model.id.clone());
                }
            }
            providers
        } else {
            BTreeMap::new()
        };
        let channel_label = native_provider
            .clone()
            .unwrap_or_else(|| app.channel_label(engine, &channel));
        let refreshing = app.connection_settings.syncing
            || (engine == Provider::OpenCode
                && self.binding.target.as_ref().is_some_and(|target| {
                    app.opencode_model_probes.contains_key(&target.workspace)
                }));
        let disabled = !app.writable
            || app.closing
            || app
                .composer_session_for(&self.binding)
                .is_some_and(|id| app.session_busy(id));
        let mut channels = vec![(
            ModelChannel::Cli,
            None,
            if engine == Provider::OpenCode {
                conduit::i18n::text_static("model_picker.opencode_native")
            } else {
                conduit::i18n::text_static("generation.cli_default")
            }
            .to_string(),
        )];
        channels.extend(
            native_providers
                .into_iter()
                .map(|(name, model)| (ModelChannel::Cli, Some(model), name)),
        );
        if engine.descriptor().capabilities.model_services {
            channels.extend(
                app.store
                    .providers
                    .iter()
                    .filter(|p| p.engine == engine)
                    .map(|p| (ModelChannel::Provider(p.id.clone()), None, p.name.clone())),
            );
        }
        if let Some(id) = &selected
            && !models.iter().any(|m| m.id == *id)
        {
            models::push_model(
                &mut models,
                id,
                id,
                conduit::i18n::text_static("model_picker.current_session_model"),
            );
        }
        if let Some(provider) = &native_provider {
            models.retain(|model| model.id.split_once('/').is_some_and(|(p, _)| p == provider));
        }
        let query = self.search.read(cx).value().trim().to_lowercase();
        models.retain(|m| {
            query.is_empty()
                || m.id.to_lowercase().contains(&query)
                || m.label.to_lowercase().contains(&query)
        });
        let count = models.len();
        let show_default = native_provider.is_none();
        let picker = cx.entity();
        let channel_picker = ChoicePicker::new("session-channel-picker")
            .debug_selector(|| "session-channel-control".into())
            .w_full()
            .h(px(32.))
            .label(channel_label.clone())
            .disabled(disabled)
            .tooltip(conduit::i18n::text_static("model_picker.select_provider"))
            .accessibility_label(conduit::i18n::text_static("model_picker.select_provider"))
            .menu_width(px(300.))
            .render_trigger(move |_, _| {
                h_flex()
                    .min_w_0()
                    .items_center()
                    .gap_2()
                    .child(Icon::new(FullIconName::Network).small().flex_shrink_0())
                    .child(div().min_w_0().truncate().child(channel_label.clone()))
                    .into_any_element()
            })
            .choices(move |mut list, _, _| {
                for (index, (option, native_model, label)) in channels.into_iter().enumerate() {
                    let active = option == channel
                        && match &native_model {
                            Some(model) => {
                                native_provider.as_deref() == model.split_once('/').map(|(p, _)| p)
                            }
                            None => native_provider.is_none(),
                        };
                    let picker = picker.clone();
                    list = list.item(
                        ChoiceItem::new(label)
                            .value(format!("{option:?}:{native_model:?}"))
                            .checked(active)
                            .selector(format!("session-provider-option-{index}"))
                            .on_select(move |window, cx| {
                                picker.update(cx, |this, cx| {
                                    this.update_app(cx, |app, cx| {
                                        app.update_composer_selection(this.session_id, cx, |s| {
                                            if active {
                                                return;
                                            }
                                            if s.channel != option {
                                                s.opencode = Default::default();
                                            }
                                            s.channel = option.clone();
                                            s.set_model(native_model.clone());
                                            s.effort = ReasoningEffort::for_provider(s.engine);
                                        });
                                    });
                                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                                    cx.notify();
                                });
                            }),
                    );
                }
                list
            });
        let mut list = v_flex()
            .id("session-model-options")
            .debug_selector(|| "session-model-list".into())
            // Reserve space for the compact controls and composer at 850x500.
            .max_h((window.viewport_size().height - px(350.)).clamp(px(34.), px(250.)))
            .overflow_y_scroll()
            .p_1()
            .gap(px(2.));
        let options = std::iter::once((
            None,
            conduit::i18n::text_static("model_picker.default_model").to_string(),
        ))
        .filter(|_| show_default)
        .chain(
            models
                .into_iter()
                .map(|m| (Some(m.id.clone()), m.label.clone())),
        );
        for (index, (model, label)) in options.enumerate() {
            let active = selected == model;
            let mark = model_mark(engine, model.as_deref());
            list = list.child(
                Button::new(("session-model-option", index))
                    .ghost()
                    .w_full()
                    .h(px(34.))
                    .px_2()
                    .rounded(px(7.))
                    .disabled(disabled)
                    .cursor_pointer()
                    .accessibility_label(conduit::i18n::format(
                        "model_picker.model",
                        &[("label", label.to_string())],
                    ))
                    // Selection is carried by the accent check and label weight;
                    // the hover fill stays reserved for pointer feedback.
                    .child(
                        h_flex()
                            .debug_selector(move || format!("session-model-option-{index}"))
                            .w_full()
                            .items_center()
                            .gap_2()
                            .child(mark)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(ui_text_size(12.))
                                    .text_color(rgb(palette().text))
                                    .when(active, |label| label.font_medium())
                                    .child(label),
                            )
                            .when(active, |r| {
                                r.child(
                                    Icon::new(IconName::Check)
                                        .small()
                                        .text_color(rgb(palette().focus)),
                                )
                            }),
                    )
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.update_app(cx, |app, cx| {
                            app.update_composer_selection(this.session_id, cx, |s| {
                                s.set_model(model.clone())
                            });
                        });
                        cx.notify();
                    })),
            );
        }
        let body = v_flex()
            .id("session-model-body")
            .min_h_0()
            .overflow_y_scroll()
            .gap_2()
            .child(
                h_flex()
                    .pl_1()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_size(ui_text_size(13.))
                            .font_semibold()
                            .text_color(rgb(palette().text))
                            .child(conduit::i18n::text_static(
                                "model_picker.model_configuration",
                            )),
                    )
                    .child(
                        Button::new("session-model-refresh")
                            .debug_selector(|| "session-model-refresh".into())
                            .ghost()
                            .small()
                            .size(px(28.))
                            .tooltip(conduit::i18n::text_static(if refreshing {
                                "catalog.loading"
                            } else {
                                "model_picker.refresh"
                            }))
                            .accessibility_label(conduit::i18n::text_static(if refreshing {
                                "catalog.loading"
                            } else {
                                "model_picker.refresh"
                            }))
                            .child(self.refresh_glyph.render(
                                "session-model-refresh-glyph",
                                (self.refresh_revision, refreshing),
                                16.,
                                cx,
                                |(_, refreshing), scale, offset, opacity| {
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
                                            Icon::new(if refreshing {
                                                FullIconName::Hourglass
                                            } else {
                                                FullIconName::RefreshCw
                                            })
                                            .size(px(14. * scale)),
                                        )
                                        .into_any_element()
                                },
                            ))
                            .cursor_pointer()
                            .disabled(disabled || refreshing)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.refresh_revision = this.refresh_revision.wrapping_add(1);
                                this.update_app(cx, |app, cx| {
                                    if app.composer_provider() == Provider::OpenCode {
                                        app.ensure_composer_opencode_models(true, cx);
                                    } else {
                                        app.reload_all_models_async(true, window, cx);
                                    }
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .debug_selector(|| "session-model-route".into())
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(self.engine_picker(cx)))
                    .child(div().flex_1().min_w_0().child(channel_picker)),
            )
            .child(
                v_flex()
                    .debug_selector(|| "session-model-catalog".into())
                    .min_h_0()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded(px(9.))
                    .overflow_hidden()
                    .bg(rgb(palette().surface))
                    .child(
                        div()
                            .p_1()
                            .border_b_1()
                            .border_color(rgb(palette().border))
                            .debug_selector(|| "session-model-search".into())
                            .child(Input::new(&self.search).h(px(30.))),
                    )
                    .child(list)
                    .when(count == 0, |c| {
                        c.child(
                            div()
                                .px_2()
                                .py_2()
                                .text_size(ui_text_size(12.))
                                .text_color(rgb(palette().faint))
                                .child(conduit::i18n::text_static(
                                    "model_picker.no_matching_models",
                                )),
                        )
                    }),
            )
            .when(
                matches!(engine, Provider::OpenCode | Provider::Qoder),
                |panel| {
                    let picker = cx.entity();
                    let options: Vec<_> = std::iter::once((
                        None,
                        conduit::i18n::text_static("model_picker.follow_default").to_string(),
                    ))
                    .chain(
                        variants
                            .into_iter()
                            .map(|(value, label)| (Some(value), label)),
                    )
                    .collect();
                    let selected_index = options
                        .iter()
                        .position(|(value, _)| *value == variant)
                        .unwrap_or(0);
                    panel.child(
                        h_flex().items_center().gap_2().child(effort_icon()).child(
                            TabBar::new("opencode-effort-options")
                                .segmented()
                                .small()
                                .flex_1()
                                .min_w_0()
                                .selected_index(selected_index)
                                .menu(options.len() > 4)
                                .children(options.into_iter().enumerate().map(
                                    move |(index, (value, label))| {
                                        let picker = picker.clone();
                                        Tab::new()
                                            .flex_grow(1.)
                                            .label(label)
                                            .debug_selector(move || {
                                                format!("opencode-effort-{index}")
                                            })
                                            .disabled(disabled)
                                            .on_click(move |_, _, cx| {
                                                picker.update(cx, |this, cx| {
                                                    this.update_app(cx, |app, cx| {
                                                        app.update_composer_selection(
                                                            this.session_id,
                                                            cx,
                                                            |s| {
                                                                s.opencode.variant = value.clone();
                                                                s.effort = ReasoningEffort::Default;
                                                            },
                                                        );
                                                    });
                                                    cx.notify();
                                                });
                                            })
                                    },
                                )),
                        ),
                    )
                },
            )
            .when(
                !matches!(
                    engine,
                    Provider::OpenCode | Provider::Qoder | Provider::Gemini
                ),
                |panel| {
                    let levels = capabilities.choices();
                    let selected_index = levels
                        .iter()
                        .position(|level| *level == effort)
                        .unwrap_or(0);
                    panel.child(
                        h_flex()
                            .debug_selector(|| "session-effort-control".into())
                            .items_center()
                            .gap_2()
                            .child(effort_icon())
                            .child(
                                TabBar::new("session-effort-options")
                                    .segmented()
                                    .small()
                                    .flex_1()
                                    .min_w_0()
                                    .selected_index(selected_index)
                                    .children(levels.into_iter().map(|level| {
                                        let picker = cx.entity();
                                        let name = level.wire().unwrap_or("default");
                                        Tab::new()
                                            .flex_grow(1.)
                                            .label(level.label())
                                            .debug_selector(move || {
                                                format!("session-effort-{name}")
                                            })
                                            .disabled(disabled)
                                            .on_click(move |_, _, cx| {
                                                picker.update(cx, |this, cx| {
                                                    this.update_app(cx, |app, cx| {
                                                        app.update_composer_selection(
                                                            this.session_id,
                                                            cx,
                                                            |s| s.effort = level,
                                                        );
                                                    });
                                                    cx.notify();
                                                });
                                            })
                                    })),
                            ),
                    )
                },
            );
        v_flex()
            .debug_selector(|| "session-model-panel".into())
            .w(px(340.))
            .max_h((window.viewport_size().height - px(200.)).max(px(180.)))
            .child(body)
    }
}

impl SessionModelPicker {
    fn engine_picker(&self, cx: &Context<Self>) -> AnyElement {
        let app = self.app.read(cx);
        let provider = app.composer_provider_for(&self.binding);
        let disabled = !app.writable || app.closing;
        let view = cx.entity();
        ChoicePicker::new("engine-picker-trigger")
            .debug_selector(|| "session-engine-control".into())
            .w_full()
            .h(px(32.))
            .label(provider.label())
            .disabled(disabled)
            .searchable(false)
            .menu_width(px(300.))
            .tooltip(conduit::i18n::text_static("model_picker.select_cli_engine"))
            .accessibility_label(conduit::i18n::text_static("model_picker.select_cli_engine"))
            .render_trigger(move |_, _| {
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(provider_icon(provider))
                    .child(div().min_w_0().truncate().child(provider.label()))
                    .into_any_element()
            })
            .choices(move |mut list, _, cx| {
                for (index, option) in Provider::ALL.into_iter().enumerate() {
                    let enabled = view.read(cx).app.read(cx).store.cli.enabled(option);
                    let picker = view.clone();
                    list = list.item(
                        ChoiceItem::new(option.label())
                            .checked(option == provider)
                            .disabled(!enabled)
                            .selector(format!("session-engine-option-{index}"))
                            .render(move |_, _| {
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(provider_icon(option))
                                    .child(if enabled {
                                        option.label().to_owned()
                                    } else {
                                        conduit::i18n::format(
                                            "model_picker.disabled",
                                            &[("arg0", option.label().to_string())],
                                        )
                                    })
                                    .into_any_element()
                            })
                            .on_select(move |window, cx| {
                                picker.update(cx, |this, cx| {
                                    this.update_app(cx, |app, cx| {
                                        app.select_composer_engine(option, cx)
                                    });
                                    this.search.update(cx, |s, cx| s.set_value("", window, cx));
                                    cx.notify();
                                });
                            }),
                    );
                }
                list
            })
            .into_any_element()
    }
}

fn effort_icon() -> impl IntoElement {
    div()
        .id("session-effort-label")
        .role(Role::Group)
        .aria_label(conduit::i18n::text_static("model_picker.reasoning_effort"))
        .flex_shrink_0()
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(rgb(palette().muted))
        .tooltip(|window, cx| {
            gpui_kit::component::tooltip::Tooltip::new(conduit::i18n::text_static(
                "model_picker.reasoning_effort",
            ))
            .build(window, cx)
        })
        .child(Icon::new(FullIconName::Brain).small())
}

fn model_tag(label: impl Into<SharedString>, max_width: Pixels) -> Tag {
    Tag::secondary()
        .small()
        .rounded_full()
        .min_w_0()
        .max_w(max_width)
        .overflow_hidden()
        .text_size(ui_text_size(11.))
        .child(div().min_w_0().truncate().child(label.into()))
}

impl ConduitApp {
    pub(super) fn reasoning_capabilities(
        &self,
        selection: &ComposerSelection,
    ) -> models::reasoning::Capabilities {
        use crate::providers::claude::{Role, split_one_m};
        let engine = selection.engine;
        let catalog = (selection.channel == ModelChannel::Cli)
            .then(|| self.catalogs.get(&engine))
            .flatten();
        let provider_id = match &selection.channel {
            ModelChannel::Cli => None,
            ModelChannel::Provider(id) => Some(id.clone()),
            ModelChannel::Ccs(id) => Some(ModelProvider::ccs_id(engine, id)),
        };
        let provider = provider_id.as_ref().and_then(|id| {
            self.store
                .providers
                .iter()
                .find(|p| p.engine == engine && p.id == *id)
        });
        let mapping = provider.and_then(|p| p.claude_models.as_ref());
        let model = selection
            .model
            .as_deref()
            .or_else(|| catalog.and_then(|c| c.current.as_deref()))
            .or_else(|| {
                mapping
                    .map(|m| m.default_model.as_str())
                    .filter(|id| !id.is_empty())
            })
            .or_else(|| provider.and_then(|p| p.models.first().map(String::as_str)))
            .or_else(|| {
                mapping.and_then(|m| {
                    Role::ALL
                        .into_iter()
                        .filter(|role| *role != Role::Subagent)
                        .map(|role| m.effective_model(role))
                        .find(|id| !id.is_empty())
                })
            });
        // Resolve explicit service aliases without reading credentials or guessing
        // which version a provider's moving alias currently points to.
        let model = model.map(|id| {
            catalog
                .and_then(|c| c.aliases.get(split_one_m(id).0).map(String::as_str))
                .or_else(|| {
                    mapping.and_then(|m| {
                        Role::ALL
                            .into_iter()
                            .find(|role| role.alias() == split_one_m(id).0)
                            .map(|role| m.effective_model(role))
                            .filter(|id| !id.is_empty())
                    })
                })
                .unwrap_or(id)
        });
        let published = model.and_then(|id| catalog.and_then(|c| c.reasoning.get(id)));
        models::reasoning::resolve(engine, model, published)
    }

    pub(super) fn composer_channel_models(
        &self,
        binding: &composer::ComposerBinding,
        engine: Provider,
        channel: &ModelChannel,
    ) -> (Option<String>, Vec<models::ModelOption>) {
        if engine != Provider::OpenCode {
            return self.channel_models(engine, channel);
        }
        let catalog = binding
            .target
            .as_ref()
            .and_then(|target| self.opencode_catalogs.get(&target.workspace));
        let native = catalog
            .map(|catalog| catalog.models.as_slice())
            .unwrap_or_default();
        let preferences = self.native_model_preferences(engine);
        let mut models = preferences.merge(native, false);
        if let Some(defaults) = self.store.session_defaults.get(&engine)
            && defaults.channel == ModelChannel::Cli
            && let Some(id) = &defaults.model
            && !models.iter().any(|model| model.id == *id)
        {
            let model = preferences
                .merge(native, true)
                .into_iter()
                .find(|model| model.id == *id)
                .unwrap_or_else(|| models::ModelOption {
                    id: id.clone(),
                    label: id.clone(),
                    context_window: None,
                    note: conduit::i18n::text(
                        "settings.model_management.new_session_default_not_found_in_catalog",
                    ),
                });
            models.push(model);
        }
        let note = catalog
            .map(|catalog| catalog.error.clone().or_else(|| catalog.note.clone()))
            .unwrap_or_else(|| {
                Some(conduit::i18n::text(
                    "model_picker.loading_the_native_model_catalog_from_opencode",
                ))
            });
        (note, models)
    }

    pub(in crate::app) fn ensure_composer_opencode_models(
        &mut self,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        if self.closing || self.cli_installing() {
            return;
        }
        let Some(target) = self.composer_target() else {
            return;
        };
        let cwd = target.workspace;
        if self.opencode_model_probes.contains_key(&cwd)
            || (!refresh
                && self.opencode_catalogs.get(&cwd).is_some_and(|catalog| {
                    catalog.error.is_some()
                        || catalog.fetched_at.is_some_and(|time| {
                            time.elapsed()
                                .is_ok_and(|age| age < models::OPENCODE_CACHE_TTL)
                        })
                }))
        {
            return;
        }
        self.opencode_model_probes.insert(
            cwd.clone(),
            models::OpenCodeModelsProbe::start(self.store.cli.clone(), cwd, refresh),
        );
        cx.emit(crate::providers::ProviderCatalogChanged);
        cx.notify();
    }

    /// Resolve the same destination used by sending: a selected conversation
    /// for this engine, or the configuration for the next new conversation.
    pub(super) fn model_picker_session_id(&self, session_id: u64) -> Option<u64> {
        self.composer_session()
            .filter(|id| *id == session_id)
            .filter(|id| {
                self.session(*id)
                    .is_some_and(|s| s.provider == self.composer_provider())
            })
    }

    pub(super) fn composer_selection(&self, session_id: u64) -> ComposerSelection {
        if let Some(session) = self
            .model_picker_session_id(session_id)
            .and_then(|id| self.session(id))
        {
            return ComposerSelection::from_session(session);
        }
        self.composer_pending_selection()
            .filter(|s| s.engine == self.composer_provider())
            .cloned()
            .unwrap_or_else(|| {
                self.composer_workspace().map_or_else(
                    || self.default_selection(self.composer_provider()),
                    |index| self.workspace_default_selection(index, self.composer_provider()),
                )
            })
    }

    pub(super) fn update_composer_selection(
        &mut self,
        session_id: u64,
        cx: &mut Context<Self>,
        update: impl FnOnce(&mut ComposerSelection),
    ) {
        let target = self.model_picker_session_id(session_id);
        if !self.writable || self.closing || target.is_some_and(|id| self.session_busy(id)) {
            return;
        }
        let mut selection = self.composer_selection(session_id);
        update(&mut selection);
        if matches!(selection.engine, Provider::Claude | Provider::Codex) {
            selection.effort = self
                .reasoning_capabilities(&selection)
                .constrain(selection.effort);
        }
        if let Some(session) = target.and_then(|id| self.session_mut(id)) {
            selection.apply(session);
            self.persist();
        } else {
            self.set_composer_pending_selection(Some(selection));
        }
        cx.notify();
    }

    /// Session permission selector in the composer. FullAccess is
    /// visually flagged (warning colors + alert icon) because it removes the
    /// CLI's own safety gates for this session.
    pub(super) fn permission_picker(&self, view: Entity<Self>) -> AnyElement {
        let binding = self.composer_binding();
        let provider = self.composer_selection_for(&binding).engine;
        // Design conversations always run confined to their managed directory.
        let design = self
            .send_target(true)
            .is_some_and(|id| self.store.design.conversation_owner(id).is_some());
        let permission = if design {
            PermissionLevel::WorkspaceWrite
        } else {
            self.send_target(true)
                .and_then(|id| self.session(id))
                .map(|session| session.permission)
                .unwrap_or(self.composer_permission())
        };
        let run = self
            .send_target(true)
            .and_then(|id| self.session_control.runs.get(&id));
        let warning = permission == PermissionLevel::FullAccess
            || run.is_some_and(|run| {
                run.launch_permission == PermissionLevel::FullAccess || run.full_access_requested
            });
        let label = if run.is_some() {
            conduit::i18n::format(
                "model_picker.next_permission",
                &[("permission", permission.label().into())],
            )
        } else {
            permission.label().to_owned()
        };
        let tooltip = if design {
            conduit::i18n::text("design.permission_confined")
        } else if run.is_some() {
            format!(
                "{}\n{}",
                permission.description_for(provider),
                conduit::i18n::text("model_picker.permission_timing")
            )
        } else {
            permission.description_for(provider).into()
        };
        ChoicePicker::new("permission-picker-trigger")
            .ghost()
            .w(ui_text_size(150.))
            .h(px(28.))
            .label(label.clone())
            .searchable(false)
            .menu_width(px(320.))
            .disabled(!self.writable || self.closing || design)
            .tooltip(tooltip)
            .render_trigger(move |_, _| {
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        Icon::new(if warning {
                            FullIconName::TriangleAlert
                        } else {
                            FullIconName::Shield
                        })
                        .small()
                        .text_color(rgb(if warning {
                            palette().warning_text
                        } else {
                            palette().faint
                        })),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(if warning {
                                palette().warning_text
                            } else {
                                palette().muted
                            }))
                            .child(label.clone()),
                    )
                    .into_any_element()
            })
            .choices(move |mut list, _, _| {
                for option in [
                    PermissionLevel::ReadOnly,
                    PermissionLevel::WorkspaceWrite,
                    PermissionLevel::FullAccess,
                ] {
                    let app = view.clone();
                    let binding = binding.clone();
                    list = list.item(
                        ChoiceItem::new(option.label())
                            .checked(option == permission)
                            .description(option.description_for(provider))
                            .render(move |_, _| {
                                Self::permission_option_with_description(
                                    option,
                                    false,
                                    option.description_for(provider),
                                )
                                .into_any_element()
                            })
                            .on_select(move |window, cx| {
                                app.update(cx, |this, cx| {
                                    this.with_composer(binding.clone(), cx, |this, cx| {
                                        this.set_session_permission(option, window, cx)
                                    });
                                });
                            }),
                    );
                }
                list
            })
            .into_any_element()
    }

    pub(super) fn permission_option_content(option: PermissionLevel, active: bool) -> Div {
        Self::permission_option_with_description(option, active, option.description())
    }

    pub(super) fn permission_turn_notice(&self) -> Option<String> {
        let id = self.send_target(true)?;
        let run = self.session_control.runs.get(&id)?;
        let next = self.session(id)?.permission;
        if next == run.launch_permission && !run.full_access_requested {
            return None;
        }
        let mut notice = conduit::i18n::format(
            "model_picker.permission_turn_notice",
            &[
                ("current", run.launch_permission.label().into()),
                ("next", next.label().into()),
            ],
        );
        if run.full_access_requested {
            notice.push(' ');
            notice.push_str(&conduit::i18n::text(
                "model_picker.permission_approval_requested",
            ));
        }
        Some(notice)
    }

    fn permission_option_with_description(
        option: PermissionLevel,
        active: bool,
        description: &'static str,
    ) -> Div {
        let (icon, color) = match option {
            PermissionLevel::ReadOnly => (FullIconName::Eye, palette().muted),
            PermissionLevel::WorkspaceWrite => (FullIconName::SquarePen, palette().muted),
            PermissionLevel::FullAccess => (FullIconName::TriangleAlert, palette().warning_text),
        };
        h_flex()
            .w_full()
            .items_center()
            .gap(px(5.))
            .child(Icon::new(icon).small().text_color(rgb(color)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .text_left()
                    .line_height(relative(1.2))
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .font_semibold()
                            .text_color(rgb(if option == PermissionLevel::FullAccess {
                                color
                            } else {
                                palette().text
                            }))
                            .child(option.label()),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(palette().muted))
                            .child(description),
                    ),
            )
            .when(active, |row| row.child(Icon::new(IconName::Check).small()))
    }

    pub(super) fn set_session_permission(
        &mut self,
        permission: PermissionLevel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing {
            return;
        }
        let target = self.send_target(true);
        if target.is_some_and(|id| self.store.design.conversation_owner(id).is_some()) {
            // Fixed by the design sandbox; never change or escalate it here.
            return;
        }
        if let Some(id) = target
            && let Some(session) = self.session_mut(id)
            && session.permission != permission
        {
            session.permission = permission;
            self.persist();
        } else if target.is_none() {
            self.set_composer_permission(permission);
        }
        if permission == PermissionLevel::FullAccess
            && let Some(run) = target.and_then(|id| self.session_control.runs.get_mut(&id))
        {
            run.runtime.enable_full_access();
            run.full_access_requested = true;
        }
        // Sandbox changes apply to the next turn. Explicit full access also
        // resolves the active turn's approval gates, without restarting it.
        if self
            .composer_session()
            .is_none_or(|id| !self.session_control.runs.contains_key(&id))
        {
            self.composer_input()
                .read(cx)
                .focus_handle(cx)
                .focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn composer_model_picker(
        &self,
        view: Entity<Self>,
        session_id: u64,
        disabled: bool,
    ) -> AnyElement {
        let binding = self.composer_binding();
        let selection = self.composer_selection(session_id);
        let selected_effort = self
            .reasoning_capabilities(&selection)
            .constrain(selection.effort);
        let provider = selection.engine;
        let selected_model = selection.model;
        let (_, mut models) = self.composer_channel_models(&binding, provider, &selection.channel);
        if matches!(
            provider,
            Provider::OpenCode | Provider::Qoder | Provider::Gemini
        ) && selection.channel == ModelChannel::Cli
            && models.is_empty()
        {
            models = self
                .native_model_preferences(provider)
                .merge(&selection.opencode.models(), false);
        }
        let label = selected_model
            .as_ref()
            .map(|id| {
                models
                    .iter()
                    .find(|m| m.id == *id)
                    .map(|m| m.label.clone())
                    .unwrap_or_else(|| id.clone())
            })
            .unwrap_or_else(|| conduit::i18n::text_static("model_picker.default_model").into());
        let channel = if provider == Provider::OpenCode && selection.channel == ModelChannel::Cli {
            selected_model
                .as_deref()
                .and_then(|id| id.split_once('/'))
                .map(|(provider, _)| provider.to_owned())
                .unwrap_or_else(|| self.channel_label(provider, &selection.channel))
        } else {
            self.channel_label(provider, &selection.channel)
        };
        let effort = if matches!(
            provider,
            Provider::OpenCode | Provider::Qoder | Provider::Gemini
        ) {
            selection
                .opencode
                .effective_variant()
                .map(str::to_owned)
                .unwrap_or_else(|| conduit::i18n::text_static("chat.default").into())
        } else {
            selected_effort.label().to_owned()
        };
        let mut model_details = format!("{channel} · {label}");
        let show_effort = if matches!(
            provider,
            Provider::OpenCode | Provider::Qoder | Provider::Gemini
        ) {
            selection.opencode.effective_variant().is_some()
        } else {
            selected_effort != ReasoningEffort::Default
        };
        if show_effort {
            model_details.push_str(&format!(" · {effort}"));
        }
        let trigger = Button::new("composer-model-trigger")
            .ghost()
            .small()
            .min_w_0()
            .max_w_full()
            .h(px(26.))
            .px_2()
            .rounded(px(7.))
            .disabled(disabled)
            .when(!disabled, |b| b.cursor_pointer())
            .accessibility_label(conduit::i18n::text_static(
                "model_picker.select_engine_provider_model_and_reasoning_effort",
            ))
            .tooltip(conduit::i18n::format(
                "model_picker.reasoning_effort_5315ac",
                &[
                    ("arg0", provider.label().to_string()),
                    ("channel", channel.to_string()),
                    ("effort", effort.to_string()),
                ],
            ))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                h_flex()
                    .debug_selector(|| "composer-model-control".into())
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .child(
                        Tag::secondary()
                            .small()
                            .rounded_full()
                            .outline()
                            .flex_shrink_0()
                            .gap_1()
                            .text_size(ui_text_size(11.))
                            .child(provider_icon(provider))
                            .child(provider.label()),
                    )
                    .child(model_tag(model_details, px(340.)).flex_shrink_1())
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .small()
                            .text_color(rgb(palette().faint)),
                    ),
            );
        Popover::new("composer-model-popover")
            .trigger_style(StyleRefinement::default().min_w_0().max_w_full())
            .anchor(Anchor::BottomRight)
            .offset(px(8.))
            .trigger(trigger)
            .content(move |_, window, cx| {
                view.update(cx, |app, cx| {
                    app.with_composer(binding.clone(), cx, |app, cx| {
                        if app.composer_provider() == Provider::OpenCode {
                            app.ensure_composer_opencode_models(false, cx);
                        }
                    });
                });
                let picker = window.use_keyed_state(
                    (
                        if binding.pane == files::Pane::Main {
                            "session-model-picker"
                        } else {
                            "reference-session-model-picker"
                        },
                        session_id,
                    ),
                    cx,
                    |window, cx| {
                        SessionModelPicker::new(
                            view.clone(),
                            session_id,
                            binding.clone(),
                            window,
                            cx,
                        )
                    },
                );
                picker.update(cx, |picker, _| picker.binding = binding.clone());
                div().child(picker)
            })
            .into_any_element()
    }

    pub(super) fn channel_label(&self, engine: Provider, channel: &ModelChannel) -> String {
        match channel {
            ModelChannel::Cli => if engine == Provider::OpenCode {
                conduit::i18n::text_static("model_picker.opencode_native")
            } else {
                conduit::i18n::text_static("generation.cli_default")
            }
            .into(),
            ModelChannel::Ccs(id) => self.channel_label(
                engine,
                &ModelChannel::Provider(ModelProvider::ccs_id(engine, id)),
            ),
            ModelChannel::Provider(id) => self
                .store
                .providers
                .iter()
                .find(|p| p.id == *id && p.engine == engine)
                .map(|p| p.name.clone())
                .unwrap_or_else(|| {
                    conduit::i18n::text_static("model_picker.provider_unavailable").into()
                }),
        }
    }

    pub(super) fn channel_models(
        &self,
        engine: Provider,
        channel: &ModelChannel,
    ) -> (Option<String>, Vec<models::ModelOption>) {
        if engine == Provider::OpenCode {
            return self
                .engine_catalog(engine)
                .map(|catalog| {
                    (
                        catalog.error.clone().or_else(|| catalog.note.clone()),
                        self.managed_native_models(engine, false),
                    )
                })
                .unwrap_or_else(|| {
                    (
                        Some(
                            conduit::i18n::text_static(
                                "model_picker.loading_the_native_model_catalog_from_opencode",
                            )
                            .into(),
                        ),
                        self.managed_native_models(engine, false),
                    )
                });
        }
        match channel {
            ModelChannel::Cli => self
                .catalogs
                .get(&engine)
                .map(|c| {
                    (
                        c.error.clone().or_else(|| c.note.clone()),
                        self.managed_native_models(engine, false),
                    )
                })
                .unwrap_or_else(|| (None, self.managed_native_models(engine, false))),
            ModelChannel::Ccs(id) => self.channel_models(
                engine,
                &ModelChannel::Provider(ModelProvider::ccs_id(engine, id)),
            ),
            ModelChannel::Provider(id) => {
                let models = vec![];
                if let Some(p) = self
                    .store
                    .providers
                    .iter()
                    .find(|p| p.id == *id && p.engine == engine)
                {
                    (None, p.catalog())
                } else {
                    (
                        Some(
                            conduit::i18n::text_static(
                                "model_picker.provider_removed_select_another_provider",
                            )
                            .into(),
                        ),
                        models,
                    )
                }
            }
        }
    }

    pub(super) fn session_route(&self, id: u64) -> anyhow::Result<RuntimeRoute> {
        let s = self.session(id).ok_or_else(|| {
            anyhow::anyhow!(conduit::i18n::text("model_picker.session_does_not_exist"))
        })?;
        let mut route = self.channel_route(s.provider, &s.channel)?;
        if s.channel == ModelChannel::Cli {
            route.acp_variant = s.opencode.variant.clone();
        }
        Ok(route)
    }

    pub(super) fn channel_route(
        &self,
        engine: Provider,
        channel: &ModelChannel,
    ) -> anyhow::Result<RuntimeRoute> {
        anyhow::ensure!(
            engine.descriptor().capabilities.model_services || *channel == ModelChannel::Cli,
            conduit::i18n::text(if engine == Provider::Qoder {
                "qoder.native_route"
            } else if engine == Provider::Gemini {
                "gemini.native_route"
            } else {
                "providers.opencode_uses_its_native_provider_configuration_configure"
            })
        );
        match channel {
            ModelChannel::Cli => Ok(RuntimeRoute::default()),
            ModelChannel::Ccs(id) => self
                .store
                .providers
                .iter()
                .find(|p| p.id == ModelProvider::ccs_id(engine, id) && p.engine == engine)
                .ok_or_else(|| {
                    anyhow::anyhow!(conduit::i18n::text(
                        "model_picker.provider_not_synced_refresh_model_configuration"
                    ))
                })?
                .runtime_route(&self.ccs.database_path),
            ModelChannel::Provider(id) => self
                .store
                .providers
                .iter()
                .find(|p| p.id == *id && p.engine == engine)
                .ok_or_else(|| {
                    anyhow::anyhow!(conduit::i18n::text(
                        "model_picker.provider_removed_select_another_provider"
                    ))
                })?
                .runtime_route(&self.ccs.database_path),
        }
    }

    /// Model catalog merged with cc-switch synced models, for the Git
    /// generation model picker.
    pub(super) fn git_generation_catalog(&self, provider: Provider) -> ModelCatalog {
        if provider == Provider::OpenCode {
            return self.engine_catalog(provider).cloned().unwrap_or_default();
        }
        let catalog = self.catalogs.get(&provider);
        let synced = self
            .store
            .ccs_catalog
            .as_ref()
            .unwrap_or(&self.ccs)
            .current(provider);
        match (catalog, synced) {
            (Some(catalog), Some(synced)) if !synced.models.is_empty() => {
                catalog.with_synced(&format!("CCS · {}", synced.name), &synced.models)
            }
            (Some(catalog), _) => catalog.clone(),
            (None, Some(synced)) if !synced.models.is_empty() => ModelCatalog::default()
                .with_synced(&format!("CCS · {}", synced.name), &synced.models),
            (None, _) => ModelCatalog::default(),
        }
    }

    /// Picker for the CLI engine used to auto-name sessions.
    pub(super) fn naming_provider_picker(&self, view: Entity<Self>, disabled: bool) -> AnyElement {
        self.generation_engine_picker(GenerationKind::Naming, view, disabled)
    }

    pub(super) fn git_provider_picker(&self, view: Entity<Self>, disabled: bool) -> AnyElement {
        self.generation_engine_picker(GenerationKind::Git, view, disabled)
    }

    fn generation_engine_picker(
        &self,
        kind: GenerationKind,
        view: Entity<Self>,
        disabled: bool,
    ) -> AnyElement {
        let current = self.generation_settings(kind).0;
        let scope = match kind {
            GenerationKind::Naming => "naming-provider",
            GenerationKind::Git => "git-provider",
        };
        settings_choice(SharedString::from(format!("{scope}-trigger")))
            .w(ui_text_size(192.))
            .label(
                current
                    .map(Provider::label)
                    .unwrap_or(conduit::i18n::text_static(
                        "generation.follow_current_session",
                    )),
            )
            .disabled(disabled)
            .searchable(false)
            .menu_width(px(240.))
            .accessibility_label(conduit::i18n::text_static(match kind {
                GenerationKind::Naming => "model_picker.select_naming_engine",
                GenerationKind::Git => "model_picker.select_generation_cli",
            }))
            .choices(move |mut list, _, _| {
                for option in std::iter::once(None).chain(Provider::ALL.into_iter().map(Some)) {
                    let view = view.clone();
                    let name = option
                        .map(Provider::label)
                        .unwrap_or(conduit::i18n::text_static(
                            "generation.follow_current_session",
                        ));
                    list = list.item(
                        ChoiceItem::new(name)
                            .value(format!("{option:?}"))
                            .checked(option == current)
                            .render(move |_, _| {
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .when_some(option, |row, engine| {
                                        row.child(provider_icon(engine))
                                    })
                                    .child(name)
                                    .into_any_element()
                            })
                            .on_select(move |_, cx| {
                                view.update(cx, |app, cx| {
                                    if !app.writable || app.closing {
                                        return;
                                    }
                                    match kind {
                                        GenerationKind::Naming => {
                                            app.store.ui.naming_provider = option;
                                            app.store.ui.naming_channel = None;
                                            app.store.ui.naming_model = None;
                                        }
                                        GenerationKind::Git => {
                                            app.store.git.generation_provider = option;
                                            app.store.git.generation_channel = None;
                                            app.store.git.generation_model = None;
                                        }
                                    }
                                    app.persist();
                                    cx.notify();
                                });
                            }),
                    );
                }
                list
            })
            .into_any_element()
    }

    pub(super) fn naming_mode_picker(&self, view: Entity<Self>, disabled: bool) -> AnyElement {
        let current = self.store.ui.naming_mode;
        settings_choice("naming-mode-trigger")
            .w(ui_text_size(192.))
            .label(naming_mode_label(current))
            .disabled(disabled)
            .searchable(false)
            .menu_width(px(300.))
            .accessibility_label(conduit::i18n::text_static(
                "model_picker.select_automatic_renaming_mode",
            ))
            .choices(move |mut list, _, _| {
                for (mode, title, detail) in [
                    (
                        NamingMode::Latest,
                        "model_picker.rename_from_the_latest_content",
                        "model_picker.update_the_title_after_each_turn_using",
                    ),
                    (
                        NamingMode::FirstMessage,
                        "model_picker.rename_from_the_first_message",
                        "model_picker.generate_a_title_once_after_the_first",
                    ),
                ] {
                    let view = view.clone();
                    list = list.item(
                        ChoiceItem::new(conduit::i18n::text_static(title))
                            .checked(mode == current)
                            .description(conduit::i18n::text_static(detail))
                            .on_select(move |_, cx| {
                                view.update(cx, |app, cx| {
                                    if !app.writable || app.closing {
                                        return;
                                    }
                                    app.store.ui.naming_mode = mode;
                                    app.persist();
                                    cx.notify();
                                });
                            }),
                    );
                }
                list
            })
            .into_any_element()
    }

    pub(super) fn naming_model_picker(&self, view: Entity<Self>, disabled: bool) -> AnyElement {
        self.generation_model_picker(GenerationKind::Naming, view, disabled)
    }

    pub(super) fn git_model_picker(&self, view: Entity<Self>, disabled: bool) -> AnyElement {
        self.generation_model_picker(GenerationKind::Git, view, disabled)
    }

    fn generation_model_picker(
        &self,
        kind: GenerationKind,
        view: Entity<Self>,
        disabled: bool,
    ) -> AnyElement {
        let (default_label, allow_default) = self.generation_model_defaults(kind);
        let (provider, _, _) = self.generation_selection(kind, self.selected_session);
        let selected = self.generation_settings(kind).2;
        let catalog = self.generation_catalog(kind);
        let label = selected
            .as_deref()
            .map(|id| catalog.label(id))
            .unwrap_or_else(|| default_label.to_string());
        let scope = match kind {
            GenerationKind::Naming => "naming-model",
            GenerationKind::Git => "git-model",
        };
        settings_choice(SharedString::from(format!("{scope}-trigger")))
            .w(ui_text_size(192.))
            .tooltip(label.clone())
            .label(label)
            .disabled(disabled)
            .menu_width(px(320.))
            .search_placeholder(conduit::i18n::text_static(
                "model_picker.search_model_names_or_ids",
            ))
            .accessibility_label(conduit::i18n::text_static(match kind {
                GenerationKind::Naming => "model_picker.select_naming_model",
                GenerationKind::Git => "model_picker.select_generation_model",
            }))
            .choices(move |mut list, _, _| {
                let options = allow_default
                    .then(|| (None, default_label.to_string(), String::new()))
                    .into_iter()
                    .chain(
                        catalog
                            .models
                            .into_iter()
                            .map(|model| (Some(model.id), model.label, model.note)),
                    );
                for (id, title, note) in options {
                    let view = view.clone();
                    let mark_id = id.clone();
                    let row_title = title.clone();
                    let row_note = note.clone();
                    list = list.item(
                        ChoiceItem::new(title)
                            .value(format!("{id:?}"))
                            .checked(selected == id)
                            .description(note)
                            .render(move |_, _| {
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .min_w_0()
                                    .child(model_mark(provider, mark_id.as_deref()))
                                    .child(
                                        v_flex()
                                            .min_w_0()
                                            .child(div().truncate().child(row_title.clone()))
                                            .when(!row_note.is_empty(), |row| {
                                                row.child(
                                                    div()
                                                        .truncate()
                                                        .text_size(ui_text_size(11.))
                                                        .text_color(rgb(palette().muted))
                                                        .child(row_note.clone()),
                                                )
                                            }),
                                    )
                                    .into_any_element()
                            })
                            .on_select(move |_, cx| {
                                view.update(cx, |app, cx| {
                                    if !app.writable || app.closing {
                                        return;
                                    }
                                    app.set_generation_model(kind, id.clone());
                                    app.persist();
                                    cx.notify();
                                });
                            }),
                    );
                }
                list
            })
            .into_any_element()
    }
}
