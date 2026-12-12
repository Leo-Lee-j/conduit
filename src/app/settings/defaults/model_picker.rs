use super::*;
use gpui_kit::component::searchable_list::SearchableListDelegate;

#[derive(Clone, PartialEq)]
pub(super) struct ModelChoice {
    pub id: Option<String>,
    pub label: String,
}

impl SearchableListItem for ModelChoice {
    type Value = Option<String>;

    fn title(&self) -> SharedString {
        self.label.clone().into()
    }

    fn value(&self) -> &Self::Value {
        &self.id
    }

    fn matches(&self, query: &str) -> bool {
        let text =
            format!("{} {}", self.label, self.id.as_deref().unwrap_or_default()).to_lowercase();
        query
            .split_whitespace()
            .all(|word| text.contains(&word.to_lowercase()))
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        v_flex()
            .debug_selector({
                let id = self.id.clone();
                move || format!("default-model-option-{id:?}")
            })
            .min_w_0()
            // The default row and models with an ID share one virtual row height.
            .h(ui_text_size(36.))
            .justify_center()
            .line_height(relative(1.25))
            .child(div().truncate().child(self.label.clone()))
            .when_some(
                self.id.as_ref().filter(|id| **id != self.label),
                |row, id| {
                    row.child(
                        div()
                            .truncate()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(id.clone()),
                    )
                },
            )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{Combobox, ComboboxState, ModelChoice, SearchableVec, SettingsControl};
    use gpui_kit::component::IndexPath;
    use gpui_kit::{
        AppContext as _, Context, Entity, InteractiveElement, IntoElement, Modifiers, MouseButton,
        ParentElement, Render, Styled, TestAppContext, Window, div, px,
    };

    struct Harness {
        state: Entity<ComboboxState<SearchableVec<ModelChoice>>>,
    }

    impl Render for Harness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().p_4().child(
                div()
                    .debug_selector(|| "default-model-trigger".into())
                    .w(px(240.))
                    .child(
                        Combobox::new(&self.state)
                            .settings_control()
                            .w(px(240.))
                            .menu_width(px(300.)),
                    ),
            )
        }
    }

    #[gpui_kit::test]
    fn default_model_rows_keep_ids_inside_their_virtual_rows(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (_, cx) = cx.add_window_view(|window, cx| {
            let host = cx.new(|cx| Harness {
                state: cx.new(|cx| {
                    ComboboxState::new(
                        SearchableVec::new(vec![
                            ModelChoice {
                                id: None,
                                label: "Provider default".into(),
                            },
                            ModelChoice {
                                id: Some("model-id".into()),
                                label: "Model name".into(),
                            },
                            ModelChoice {
                                id: Some("same".into()),
                                label: "same".into(),
                            },
                        ]),
                        vec![IndexPath::new(0)],
                        window,
                        cx,
                    )
                    .searchable(true)
                }),
            });
            gpui_kit::component::Root::new(host, window, cx)
        });
        for font_size in [14., 20.] {
            cx.update(|window, cx| {
                gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(font_size));
                window.set_rem_size(px(font_size));
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            let trigger = cx.debug_bounds("default-model-trigger").unwrap().center();
            cx.simulate_mouse_down(trigger, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(trigger, MouseButton::Left, Modifiers::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            let default = cx.debug_bounds("default-model-option-None").unwrap();
            let model = cx
                .debug_bounds("default-model-option-Some(\"model-id\")")
                .unwrap();
            let same = cx
                .debug_bounds("default-model-option-Some(\"same\")")
                .unwrap();
            assert_eq!(default.size.height, model.size.height);
            assert_eq!(model.size.height, same.size.height);
            assert!(default.bottom() <= model.top());
            assert!(model.bottom() <= same.top());
            cx.simulate_keystrokes("escape");
            cx.run_until_parked();
        }
    }
}

struct PickerState {
    select: Entity<ComboboxState<SearchableVec<ModelChoice>>>,
    choices: Vec<ModelChoice>,
    _subscription: Subscription,
}

impl PickerState {
    fn new(picker: &DefaultModelPicker, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let items = SearchableVec::new(picker.choices.clone());
        let index = items.position(&picker.selected);
        let select = cx.new(|cx| {
            ComboboxState::new(items, index.into_iter().collect(), window, cx).searchable(true)
        });
        let app = picker.app.downgrade();
        let engine = picker.engine;
        let channel = picker.channel.clone();
        let subscription = cx.subscribe_in(&select, window, move |_, _, event, window, cx| {
            let ComboboxEvent::Change(values) = event else {
                return;
            };
            let Some(model) = values.first() else {
                return;
            };
            let _ = app.update(cx, |app, cx| {
                cx.notify();
                if app.connection_settings.engine != engine
                    || app.default_selection(engine).channel != channel
                    || !app.writable
                    || app.closing
                    || app.connection_settings.saving
                {
                    return;
                }
                let channel = default_channel_for_display(engine, &channel, &app.store.providers);
                app.set_service_default(engine, channel, model.clone(), window, cx);
            });
        });
        Self {
            select,
            choices: picker.choices.clone(),
            _subscription: subscription,
        }
    }
}

#[derive(IntoElement)]
pub(super) struct DefaultModelPicker {
    pub app: Entity<ConduitApp>,
    pub engine: Provider,
    pub channel: ModelChannel,
    pub choices: Vec<ModelChoice>,
    pub selected: Option<String>,
    pub disabled: bool,
    pub full_width: bool,
}

impl RenderOnce for DefaultModelPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let key: SharedString = format!(
            "settings-default-model-{:?}-{:?}-{:?}",
            self.app.entity_id(),
            self.engine,
            self.channel
        )
        .into();
        let state =
            window.use_keyed_state(key, cx, |window, cx| PickerState::new(&self, window, cx));
        let select = state.update(cx, |state, cx| {
            if state.choices != self.choices
                || state.select.read(cx).selected_value() != Some(self.selected.clone())
            {
                state.select.update(cx, |select, cx| {
                    if state.choices != self.choices {
                        select.set_items(SearchableVec::new(self.choices.clone()), window, cx);
                    }
                    select.set_selected_values(std::slice::from_ref(&self.selected), window, cx);
                });
                state.choices = self.choices;
            }
            state.select.clone()
        });
        let engine = self.engine as usize;
        div()
            .debug_selector(move || format!("default-model-{engine}"))
            .w(rems(14.))
            .when(self.full_width, |picker| picker.w_full())
            .max_w_full()
            .child(
                Combobox::new(&select)
                    .id(("default-model", engine))
                    .settings_control()
                    .w_full()
                    .disabled(self.disabled)
                    .accessibility_label(conduit::i18n::text_static(
                        "settings.sessions.default_model",
                    ))
                    .search_placeholder(conduit::i18n::text_static(
                        "model_picker.search_model_names_or_ids",
                    ))
                    .menu_max_h(px(280.))
                    .empty(|_, _| {
                        div()
                            .p_3()
                            .text_size(ui_text_size(12.))
                            .child(conduit::i18n::text_static(
                                "model_picker.no_matching_models",
                            ))
                    }),
            )
    }
}
