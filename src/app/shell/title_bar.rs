//! Stable window chrome shared by Home, Design and Coding.
use super::*;

impl ConduitApp {
    pub(in crate::app) fn render_workbench_title_bar(&self, cx: &mut Context<Self>) -> TitleBar {
        TitleBar::new()
            .bg(chrome_background(palette().canvas))
            .border_color(rgb(palette().border))
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .h_full()
                    .items_center()
                    .gap(px(12.))
                    .text_size(ui_text_size(13.))
                    .text_color(rgb(palette().text))
                    .child(
                        h_flex()
                            .id("title-bar-brand")
                            .debug_selector(|| "title-bar-brand".into())
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(8.))
                            .child(app_icon(20.))
                            .child(div().font_semibold().child("Conduit")),
                    )
                    .child(self.mode_navigation(cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .children(self.design_project_picker_entry(cx))
                            .children(self.coding_design_badge(cx)),
                    )
                    .child(self.render_title_actions(cx)),
            )
    }

    fn render_title_actions(&self, cx: &mut Context<Self>) -> AnyElement {
        let dark_mode = gpui_kit::component::Theme::global(cx).is_dark();
        let theme_toggle_label = conduit::i18n::text_static(if dark_mode {
            "shell.switch_to_light_theme"
        } else {
            "shell.switch_to_dark_theme"
        });
        h_flex()
            .id("title-bar-actions")
            .debug_selector(|| "title-bar-actions".into())
            .items_center()
            .gap(px(4.))
            .mr(px(4.))
            .flex_shrink_0()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.update_indicator(cx))
            .child(
                Button::new("title-theme-toggle")
                    .debug_selector(|| "title-theme-toggle".into())
                    .accessibility_label(theme_toggle_label)
                    .ghost()
                    .small()
                    .compact()
                    .w(px(36.))
                    .h(px(28.))
                    .flex_shrink_0()
                    .icon(if dark_mode {
                        FullIconName::Sun
                    } else {
                        FullIconName::Moon
                    })
                    .tooltip(theme_toggle_label)
                    .disabled(!self.writable || self.closing)
                    .when(self.writable && !self.closing, |button| {
                        button.cursor_pointer()
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.writable || this.closing {
                            return;
                        }
                        this.store.ui.appearance =
                            if gpui_kit::component::Theme::global(cx).is_dark() {
                                AppearanceMode::Light
                            } else {
                                AppearanceMode::Dark
                            };
                        this.persist();
                        this.apply_appearance(window, cx);
                    })),
            )
            .child(
                Button::new("title-settings")
                    .debug_selector(|| "title-settings".into())
                    .accessibility_label(conduit::i18n::text_static("files.settings"))
                    .ghost()
                    .small()
                    .compact()
                    .w(px(36.))
                    .h(px(28.))
                    .flex_shrink_0()
                    .icon(IconName::Settings)
                    .tooltip(conduit::i18n::format(
                        "shell.settings",
                        &[(
                            "arg0",
                            shortcuts::display("open_settings", &self.store.ui.shortcuts)
                                .to_string(),
                        )],
                    ))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.hide_design_preview_for_dialog();
                        this.open_settings(window, cx);
                    })),
            )
            .child(
                Button::new("title-about")
                    .debug_selector(|| "title-about".into())
                    .accessibility_label(conduit::i18n::text_static("settings.about"))
                    .ghost()
                    .small()
                    .compact()
                    .w(px(36.))
                    .h(px(28.))
                    .flex_shrink_0()
                    .icon(IconName::Info)
                    .tooltip(conduit::i18n::text_static("shell.about_conduit"))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.hide_design_preview_for_dialog();
                        this.open_about_dialog(window, cx);
                    })),
            )
            .into_any_element()
    }
}
