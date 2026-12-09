//! Compact appearance properties. Filters are transient; values remain in UiSettings.
use super::*;
use crate::store::UiSettings;
use gpui_kit::component::setting::RenderOptions;

mod fields;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum AppearanceGroup {
    Theme,
    Interface,
    Chat,
    Code,
    Background,
}

impl AppearanceGroup {
    const ALL: [Self; 5] = [
        Self::Theme,
        Self::Interface,
        Self::Chat,
        Self::Code,
        Self::Background,
    ];

    fn label(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::Theme => "settings.appearance.theme",
            Self::Interface => "settings.appearance.interface_typography",
            Self::Chat => "settings.appearance.chat_text",
            Self::Code => "settings.appearance.code_blocks",
            Self::Background => "wallpaper.title",
        })
    }

    // Keep the existing global-search/direct-entry identities.
    fn legacy_group(self) -> usize {
        match self {
            Self::Theme => 0,
            Self::Interface | Self::Chat | Self::Code => 1,
            Self::Background => 2,
        }
    }

    fn scope(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::Interface => "settings.appearance.interface_group_scope",
            Self::Chat => "settings.appearance.chat_typography_scope",
            Self::Code => "settings.appearance.code_typography_scope",
            _ => "settings.appearance.application_scope",
        })
    }
}

struct Property {
    id: &'static str,
    title: &'static str,
    group: AppearanceGroup,
    changed: bool,
    item: SettingItem,
}

impl Property {
    fn matches(
        &self,
        query: &str,
        modified_only: bool,
        group: Option<AppearanceGroup>,
        legacy: Option<usize>,
    ) -> bool {
        (!modified_only || self.changed)
            && group.is_none_or(|group| group == self.group)
            && legacy.is_none_or(|group| group == self.group.legacy_group())
            && navigation::matches_search(
                &format!(
                    "{} {} {}",
                    self.id.replace('_', " "),
                    self.title,
                    self.group.label()
                ),
                &query.replace('_', " "),
            )
    }

    fn exact_match(&self, query: &str) -> bool {
        !query.trim().is_empty()
            && (self.title.eq_ignore_ascii_case(query.trim())
                || self.id.eq_ignore_ascii_case(query.trim()))
    }
}

#[derive(IntoElement)]
struct PropertyList {
    properties: Vec<Property>,
    changed_groups: [bool; 5],
    view: Entity<ConduitApp>,
    available_width: f32,
    previews: bool,
}

impl RenderOnce for PropertyList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let disabled = !self.view.read(cx).writable || self.view.read(cx).closing;
        let query = self
            .view
            .read(cx)
            .settings_ui
            .appearance_filter
            .read(cx)
            .value();
        let mut groups = AppearanceGroup::ALL;
        groups.sort_by_key(|group| {
            !self
                .properties
                .iter()
                .any(|p| p.group == *group && p.exact_match(&query))
        });
        let mut list = v_flex().w_full().min_w_0().gap_6();
        for group in groups {
            let mut fields: Vec<_> = self
                .properties
                .iter()
                .filter(|p| p.group == group)
                .collect();
            if fields.is_empty() {
                continue;
            }
            fields.sort_by_key(|property| !property.exact_match(&query));
            let scale = (self.view.read(cx).store.ui.ui_font_size / DEFAULT_UI_FONT_SIZE).max(1.);
            let preview = if self.previews {
                self.view.read(cx).appearance_group_preview(group)
            } else {
                None
            };
            // Only reserve a second column for a real preview, after allowing
            // for page/card insets, a readable form, and the preview itself.
            let side_by_side = preview.is_some() && self.available_width >= 940. * scale;
            let property_width =
                self.available_width - (56. + if side_by_side { 284. } else { 0. }) * scale;
            let changed = self.changed_groups[group as usize];
            let reset = self.view.clone();
            let heading = v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .child(
                    h_flex()
                        .min_h(ui_text_size(32.))
                        .gap_2()
                        .flex_wrap()
                        .child(
                            div()
                                .text_size(ui_text_size(14.))
                                .font_semibold()
                                .child(group.label()),
                        )
                        .child(div().flex_1())
                        .when(changed, |header| {
                            header.child(
                                Button::new(("appearance-reset-group", group as usize))
                                    .debug_selector(move || {
                                        format!("appearance-reset-group-{}", group as usize)
                                    })
                                    .settings_control()
                                    .ghost()
                                    .text_color(rgb(palette().muted))
                                    .label(conduit::i18n::text_static(
                                        "settings.appearance.reset_group",
                                    ))
                                    .accessibility_label(format!(
                                        "{}: {}",
                                        conduit::i18n::text_static(
                                            "settings.appearance.reset_group"
                                        ),
                                        group.label()
                                    ))
                                    .disabled(disabled || !changed)
                                    .on_click(move |_, window, cx| {
                                        reset.update(cx, |app, cx| {
                                            app.reset_appearance_group(group, window, cx);
                                            if app.settings_ui.appearance_modified_only {
                                                app.settings_ui
                                                    .search
                                                    .read(cx)
                                                    .focus_handle(cx)
                                                    .focus(window, cx);
                                            } else {
                                                // The reset action disappears once this group
                                                // matches its defaults. Keep keyboard focus in
                                                // the settings workspace after removing it.
                                                app.settings_ui.focus.focus(window, cx);
                                            }
                                        })
                                    }),
                            )
                        }),
                )
                .child(
                    div()
                        .text_size(ui_text_size(12.))
                        .line_height(relative(1.5))
                        .text_color(rgb(palette().muted))
                        .child(group.scope()),
                );
            let mut controls = v_flex().w_full().min_w_0();
            for (field_index, property) in fields.into_iter().enumerate() {
                let options = RenderOptions::new()
                    .with_item_ix(property_index(property.id))
                    .with_size(Size::Small)
                    .with_disabled(disabled)
                    .with_layout(if property_width < 420. * scale {
                        Axis::Vertical
                    } else {
                        Axis::Horizontal
                    });
                controls = controls.child(
                    h_flex()
                        .id(property.id)
                        .debug_selector(move || format!("appearance-property-{}", property.id))
                        .w_full()
                        .min_w_0()
                        .min_h(ui_text_size(42.))
                        .py_2()
                        .gap_2()
                        .when(field_index > 0, |row| {
                            row.border_t_1().border_color(settings_group_border())
                        })
                        .child(
                            div()
                                .w(px(4.))
                                .flex_shrink_0()
                                .when(property.changed, |mark| {
                                    mark.h(px(4.)).rounded_full().bg(rgb(palette().focus))
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(property.item.clone().render_item(&options, window, cx)),
                        ),
                );
            }
            let fields = if let Some(preview) = preview {
                if side_by_side {
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .items_start()
                        .gap_6()
                        .child(div().flex_1().min_w_0().child(controls))
                        .child(div().w(ui_text_size(260.)).flex_shrink_0().child(preview))
                        .into_any_element()
                } else {
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .child(controls)
                        .child(preview)
                        .into_any_element()
                }
            } else {
                controls.into_any_element()
            };
            list = list.child(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(settings_group_border())
                    .p_3()
                    .gap_0()
                    .child(
                        heading
                            .pb_3()
                            .border_b_1()
                            .border_color(settings_group_border()),
                    )
                    .child(v_flex().w_full().min_w_0().pt_3().child(fields)),
            );
        }
        list
    }
}

// Stable item identities prevent filtering from reusing another field's local state.
fn property_index(id: &str) -> usize {
    id.bytes().fold(0usize, |value, byte| {
        value.wrapping_mul(31).wrapping_add(byte as usize)
    })
}

impl ConduitApp {
    pub(in crate::app) fn reset_appearance_group(
        &mut self,
        group: AppearanceGroup,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing {
            return;
        }
        let defaults = UiSettings::default();
        match group {
            AppearanceGroup::Interface => {
                self.store.ui.icon_size = defaults.icon_size;
                super::super::super::theme::apply_icon_size(defaults.icon_size, cx);
                self.reset_ui_typography(window, cx);
            }
            AppearanceGroup::Chat => self.reset_chat_typography(window, cx),
            AppearanceGroup::Code => self.reset_code_typography(window, cx),
            AppearanceGroup::Theme => {
                self.store.ui.appearance = defaults.appearance;
                self.store.ui.light_theme = defaults.light_theme;
                self.store.ui.dark_theme = defaults.dark_theme;
                for (select, name) in [
                    (&self.light_theme_select, &self.store.ui.light_theme),
                    (&self.dark_theme_select, &self.store.ui.dark_theme),
                ] {
                    select.update(cx, |state, cx| {
                        state.set_selected_values(&[SharedString::from(name.clone())], window, cx)
                    });
                }
                self.apply_appearance(window, cx);
                self.persist();
            }
            AppearanceGroup::Background => self.reset_background_preferences(window, cx),
        }
        cx.notify();
    }

    pub(in crate::app::settings) fn settings_appearance_content(
        &self,
        available_width: f32,
        view: Entity<Self>,
        cx: &App,
    ) -> SettingsContent {
        let query = self.settings_ui.appearance_filter.read(cx).value();
        let all_properties = self.appearance_properties(view.clone());
        let changed_groups = AppearanceGroup::ALL.map(|group| {
            all_properties
                .iter()
                .any(|property| property.group == group && property.changed)
        });
        let properties: Vec<_> = all_properties
            .into_iter()
            .filter(|property| {
                property.matches(
                    &query,
                    self.settings_ui.appearance_modified_only,
                    self.settings_ui.appearance_group,
                    self.settings_ui.group,
                )
            })
            .collect();
        let empty = properties.is_empty();
        let mut list = settings_scroll_area("appearance-properties-scroll").gap_3();
        if empty {
            let clear = view.clone();
            list = list.child(
                v_flex()
                    .py_6()
                    .gap_3()
                    .items_start()
                    .child(conduit::i18n::text_static("settings.appearance.no_matches"))
                    .child(
                        Button::new("appearance-clear-filters")
                            .settings_control()
                            .outline()
                            .label(conduit::i18n::text_static(
                                "settings.appearance.clear_filters",
                            ))
                            .on_click(move |_, window, cx| {
                                clear.update(cx, |app, cx| app.clear_appearance_filters(window, cx))
                            }),
                    ),
            );
        } else {
            list = list.child(PropertyList {
                properties,
                changed_groups,
                view: view.clone(),
                available_width,
                previews: self.settings_ui.appearance_preview_open,
            });
        }
        let body = h_flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .items_start()
            .child(div().flex_1().min_w_0().h_full().child(list));
        SettingsContent::new(body).with_toolbar(self.appearance_toolbar(!query.is_empty(), view))
    }

    pub(in crate::app) fn clear_appearance_filters(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_ui.appearance_modified_only = false;
        self.settings_ui.appearance_group = None;
        self.settings_ui.group = None;
        self.settings_ui
            .appearance_filter
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn appearance_toolbar(&self, filtered: bool, view: Entity<Self>) -> AnyElement {
        let modified = view.clone();
        let groups = view.clone();
        let preview = view.clone();
        let clear = view;
        h_flex()
            .debug_selector(|| "appearance-filter-bar".into())
            .w_full()
            .min_w_0()
            .flex_wrap()
            .px(settings_content_inset())
            .py_2()
            .gap_2()
            .child(
                settings_choice("appearance-group-filter")
                    .ghost()
                    .label(self.settings_ui.appearance_group.map_or(
                        conduit::i18n::text_static("settings.appearance.all_groups"),
                        AppearanceGroup::label,
                    ))
                    .choices(move |mut menu, _, _| {
                        for group in
                            std::iter::once(None).chain(AppearanceGroup::ALL.into_iter().map(Some))
                        {
                            let view = groups.clone();
                            menu = menu.item(
                                ChoiceItem::new(group.map_or(
                                    conduit::i18n::text_static("settings.appearance.all_groups"),
                                    AppearanceGroup::label,
                                ))
                                .on_select(move |_, cx| {
                                    view.update(cx, |app, cx| {
                                        app.settings_ui.appearance_group = group;
                                        app.settings_ui.group = None;
                                        cx.notify();
                                    })
                                }),
                            );
                        }
                        menu
                    }),
            )
            .child(
                Button::new("appearance-modified-only")
                    .debug_selector(|| "appearance-modified-only".into())
                    .settings_control()
                    .ghost()
                    .text_color(rgb(palette().muted))
                    .selected(self.settings_ui.appearance_modified_only)
                    .label(conduit::i18n::text_static(
                        "settings.appearance.modified_only",
                    ))
                    .tooltip(conduit::i18n::text_static(
                        "settings.appearance.modified_hint",
                    ))
                    .on_click(move |_, _, cx| {
                        modified.update(cx, |app, cx| {
                            app.settings_ui.appearance_modified_only =
                                !app.settings_ui.appearance_modified_only;
                            cx.notify();
                        })
                    }),
            )
            .when(self.settings_ui.group.is_some() || filtered, |bar| {
                bar.child(
                    Button::new("settings-show-full-page")
                        .debug_selector(|| "settings-show-full-page".into())
                        .settings_control()
                        .ghost()
                        .label(conduit::i18n::text_static(
                            "settings.connections.view_full_page",
                        ))
                        .on_click(move |_, window, cx| {
                            clear.update(cx, |app, cx| app.clear_appearance_filters(window, cx))
                        }),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("appearance-toggle-preview")
                    .debug_selector(|| "appearance-toggle-preview".into())
                    .settings_control()
                    .ghost()
                    .selected(self.settings_ui.appearance_preview_open)
                    .label(conduit::i18n::text_static(
                        "settings.appearance.typography_preview",
                    ))
                    .on_click(move |_, _, cx| {
                        preview.update(cx, |app, cx| {
                            app.settings_ui.appearance_preview_open =
                                !app.settings_ui.appearance_preview_open;
                            cx.notify();
                        })
                    }),
            )
            .into_any_element()
    }

    fn appearance_group_preview(&self, group: AppearanceGroup) -> Option<AnyElement> {
        match group {
            AppearanceGroup::Chat => Some(typography_preview(&self.chat_typography(), false)),
            AppearanceGroup::Code => Some(typography_preview(&self.chat_typography(), true)),
            AppearanceGroup::Interface => {
                let ui = &self.store.ui;
                Some(
                    v_flex()
                        .debug_selector(|| "appearance-interface-preview-panel".into())
                        .w_full()
                        .min_w_0()
                        .gap_3()
                        .p_3()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .bg(rgb(palette().surface))
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .text_color(rgb(palette().muted))
                                .child(conduit::i18n::text_static(
                                    "settings.appearance.application_interface",
                                )),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .text_size(ui_text_size(14.))
                                .child(Icon::new(FullIconName::Folder).small())
                                .child("Conduit"),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .line_height(relative(1.5))
                                .text_color(rgb(palette().muted))
                                .child(format!(
                                    "{} · {:.0} px",
                                    ui.ui_font_family.as_deref().unwrap_or(
                                        conduit::i18n::text_static(
                                            "settings.appearance.default_interface_preview",
                                        ),
                                    ),
                                    ui.ui_font_size,
                                )),
                        )
                        .into_any_element(),
                )
            }
            AppearanceGroup::Theme | AppearanceGroup::Background => None,
        }
    }
}
