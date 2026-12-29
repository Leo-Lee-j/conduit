//! Shared layout for CLI, model, Skill and MCP management.
use super::*;

/// Installed/discovery navigation shares its size and selected treatment.
pub(super) fn management_mode_tabs(id: &'static str, discover: bool) -> TabBar {
    TabBar::new(id)
        .small()
        .segmented()
        .selected_index(usize::from(discover))
        .flex_shrink_0()
}

/// Consistent spacing and typography below management page toolbars.
pub(super) fn management_body(id: &'static str) -> Stateful<Div> {
    settings_scroll_area(id)
        .pt_3()
        .gap_3()
        .text_size(ui_text_size(14.))
}

pub(super) fn management_badge(label: impl Into<SharedString>, active: bool) -> Div {
    div()
        .flex_shrink_0()
        .px_2()
        .py(px(2.))
        .rounded_md()
        .bg(if active {
            gpui_kit::rgba((palette().activity_running << 8) | 0x18)
        } else {
            rgb(palette().surface_strong)
        })
        .text_size(ui_text_size(12.))
        .text_color(rgb(if active {
            palette().activity_running
        } else {
            palette().muted
        }))
        .child(label.into())
}

pub(super) fn engine_tabs(
    engine: Provider,
    extensions: bool,
    view: Entity<ConduitApp>,
) -> AnyElement {
    let mut tabs = TabBar::new("management-engines")
        .small()
        .underline()
        .flex_shrink_0()
        .min_w_0()
        .selected_index(
            Provider::ALL
                .iter()
                .position(|candidate| *candidate == engine)
                .unwrap_or_default(),
        );
    for (index, candidate) in Provider::ALL.into_iter().enumerate() {
        let view = view.clone();
        tabs = tabs.child(
            Tab::new()
                .debug_selector(move || {
                    format!(
                        "{}-engine-{index}",
                        if extensions { "extensions" } else { "settings" }
                    )
                })
                .label(candidate.label())
                .prefix(provider_icon(candidate))
                .flex_shrink_0()
                .text_size(ui_text_size(14.))
                .on_click(move |_, window, cx| {
                    view.update(cx, |app, cx| {
                        app.select_settings_engine(candidate, window, cx);
                    })
                }),
        );
    }
    h_flex()
        .debug_selector(|| "management-engines".into())
        .flex_1()
        .min_w_0()
        .child(tabs)
        .into_any_element()
}

#[derive(IntoElement)]
struct ManagementToolbar {
    available_width: f32,
    engine: Provider,
    extensions: bool,
    mode_tabs: Option<AnyElement>,
    actions: Option<AnyElement>,
    view: Entity<ConduitApp>,
}

impl RenderOnce for ManagementToolbar {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let font_size = self.view.read(cx).store.ui.ui_font_size;
        let compact = self.available_width < 780. * (font_size / DEFAULT_UI_FONT_SIZE);
        let engine = self.engine;
        let extensions = self.extensions;
        let tabs = if compact {
            let view = self.view;
            div()
                .flex_1()
                .min_w_0()
                .child(
                    settings_choice("management-engine-picker")
                        .debug_selector(|| "management-engine-picker".into())
                        .w(ui_text_size(192.))
                        .max_w_full()
                        .label(engine.label())
                        .choices(move |mut menu, _, _| {
                            for (index, candidate) in Provider::ALL.into_iter().enumerate() {
                                let view = view.clone();
                                menu = menu.item(
                                    ChoiceItem::new(candidate.label())
                                        .render(move |_, _| {
                                            h_flex()
                                                .gap_2()
                                                .debug_selector(move || {
                                                    format!(
                                                        "{}-engine-{index}",
                                                        if extensions {
                                                            "extensions"
                                                        } else {
                                                            "settings"
                                                        }
                                                    )
                                                })
                                                .child(provider_icon(candidate))
                                                .child(candidate.label())
                                                .into_any_element()
                                        })
                                        .checked(candidate == engine)
                                        .on_select(move |window, cx| {
                                            view.update(cx, |app, cx| {
                                                app.select_settings_engine(candidate, window, cx)
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                )
                .into_any_element()
        } else {
            engine_tabs(engine, extensions, self.view)
        };
        let primary = h_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .flex_wrap()
            .child(tabs)
            .when_some(self.actions, |bar, actions| bar.child(actions));
        v_flex()
            .debug_selector(|| "management-engine-bar".into())
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap_2()
            .px(settings_content_inset())
            .py_2()
            .child(primary)
            .when_some(self.mode_tabs, |bar, modes| {
                bar.child(h_flex().w_full().min_w_0().child(modes))
            })
    }
}

/// Compact windows keep the engine context on one row with page actions.
pub(super) fn management_toolbar(
    available_width: f32,
    engine: Provider,
    extensions: bool,
    mode_tabs: Option<AnyElement>,
    actions: Option<AnyElement>,
    view: Entity<ConduitApp>,
) -> AnyElement {
    ManagementToolbar {
        available_width,
        engine,
        extensions,
        mode_tabs,
        actions,
        view,
    }
    .into_any_element()
}

impl ConduitApp {
    /// Browsing is shared across settings pages and never changes session defaults.
    pub(super) fn select_settings_engine(
        &mut self,
        engine: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.connection_settings.engine == engine && self.extensions_ui.engine == engine {
            return;
        }
        if self.connection_settings.engine != engine {
            self.connection_settings
                .engine_scroll
                .set_offset(point(px(0.), px(0.)));
            self.connection_settings.service_selection = None;
            self.connection_settings.service_detail_open = false;
            self.connection_settings
                .service_scroll
                .set_offset(point(px(0.), px(0.)));
            self.connection_settings.models_expanded = false;
            self.connection_settings.advanced = false;
            self.connection_settings.sources_expanded = false;
            self.connection_settings.model_limit = 50;
            self.connection_settings
                .model_search
                .update(cx, |input, cx| {
                    input.set_value("", window, cx);
                });
        }
        self.connection_settings.engine = engine;
        self.extensions_ui.engine = engine;
        self.extensions_ui.feedback = None;
        self.settings_ui.group = None;
        if matches!(self.settings_ui.page, 4 | 9) {
            self.ensure_extensions(window, cx, false);
        }
        cx.notify();
    }
}
