//! A retained settings destination. Forms may open dialogs above it.
use super::*;

impl ConduitApp {
    pub(super) fn open_settings_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        let presentation_id = self.settings_ui.presentation_id;
        let initial_focus = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            let Some(view) = view.upgrade() else {
                return dialog;
            };
            let viewport = window.viewport_size();
            let margin = if viewport.width < px(700.) { 12. } else { 24. };
            let app = view.read(cx);
            let scale = (app.store.ui.ui_font_size / DEFAULT_UI_FONT_SIZE).max(1.);
            let (max_width, max_height) = if app.settings_ui.expanded {
                (1360., 900.)
            } else {
                (1000., 680.)
            };
            let width = (f32::from(viewport.width) - margin * 2.).clamp(0., max_width * scale);
            let height = (f32::from(viewport.height) - margin * 2.).clamp(0., max_height * scale);
            if initial_focus.replace(false) {
                let view = view.downgrade();
                // Wait until this instance has a focus tree. A closing dialog
                // can still own the retained editors during the first layout.
                window.on_next_frame(move |window, cx| {
                    let _ = view.update(cx, |app, cx| {
                        if app.settings_ui.open
                            && app.settings_ui.presentation_id == presentation_id
                            && !app.has_settings_child_dialog(window, cx)
                            && !app.settings_ui.focus.contains_focused(window, cx)
                        {
                            app.settings_ui
                                .search
                                .read(cx)
                                .focus_handle(cx)
                                .focus(window, cx);
                        }
                    });
                });
            }
            let close = view.downgrade();
            let body = view.downgrade();
            dialog
                .w(px(width))
                .h(px(height))
                .centered()
                .p_0()
                .overflow_hidden()
                .close_button(false)
                .entrance(gpui_kit::component::dialog::DialogEntrance::Fade)
                // Enter activates settings controls; it must not confirm the whole dialog.
                .on_ok(|_, _, _| false)
                .on_close(move |_, window, cx| {
                    let _ = close.update(cx, |app, cx| {
                        if app.settings_ui.presentation_id == presentation_id {
                            app.finish_close_settings(window, cx);
                        }
                    });
                })
                .content(move |content, window, cx| {
                    let workspace = body.update(cx, |app, cx| {
                        // A previous instance may still be fading out after reopening.
                        // Never mount the same live editors in both dialog instances.
                        if app.settings_ui.presentation_id != presentation_id {
                            return div().into_any_element();
                        }
                        app.render_settings_workspace(window, width - 2., cx)
                    });
                    content.size_full().min_h_0().p_0().children(workspace.ok())
                })
        });
    }

    pub(super) fn toggle_settings_expanded(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_ui.expanded = !self.settings_ui.expanded;
        // Refresh the retained dialog's bounds; keep its focus tree and drafts.
        cx.notify();
        window.refresh();
    }

    pub(in crate::app) fn render_settings_workspace(
        &self,
        window: &mut Window,
        available_width: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let navigation_width =
            navigation::settings_navigation_width(available_width, self.store.ui.ui_font_size);
        let narrow = navigation_width == 0.;
        let previous_layout = self.settings_ui.layout_compact.replace(Some(narrow));
        if previous_layout.is_some_and(|previous| previous != narrow)
            && self.has_settings_child_dialog(window, cx)
        {
            self.settings_ui.restore_navigation_focus.set(true);
        }
        if self.settings_ui.restore_navigation_focus.get()
            && !self.has_settings_child_dialog(window, cx)
            && window.focused(cx).is_some()
        {
            self.settings_ui.restore_navigation_focus.set(false);
        }
        if self.settings_ui.restore_navigation_focus.get()
            && self.settings_ui.open
            && !self.has_settings_child_dialog(window, cx)
            && window.focused(cx).is_none()
        {
            self.settings_ui.restore_navigation_focus.set(false);
            let view = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if this.settings_ui.open
                        && !this.has_settings_child_dialog(window, cx)
                        && window.focused(cx).is_none()
                    {
                        this.settings_ui
                            .search
                            .read(cx)
                            .focus_handle(cx)
                            .focus(window, cx);
                    }
                });
            });
        }
        if (previous_layout.is_some_and(|previous| previous != narrow)
            || (self.settings_ui.page == 1 && self.settings_ui.appearance_modified_only))
            && !self.has_settings_child_dialog(window, cx)
            && self.settings_ui.focus.contains_focused(window, cx)
            && let Some(previous_focus) = window.focused(cx)
        {
            // A navigation button disappears when the rail becomes a category
            // control (and vice versa). Repair only that orphaned focus after
            // layout. Retained text editors and focus outside settings are untouched.
            let view = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |this, cx| {
                    if this.settings_ui.open
                        && !this.has_settings_child_dialog(window, cx)
                        && previous_focus.is_focused(window)
                        && !this.settings_ui.focus.contains_focused(window, cx)
                    {
                        this.settings_ui
                            .search
                            .read(cx)
                            .focus_handle(cx)
                            .focus(window, cx);
                    }
                });
            });
        }
        v_flex()
            .id("settings-workspace")
            .key_context("ConduitSettings")
            .test_support()
            .debug_selector(|| "settings-workspace".into())
            .track_focus(&self.settings_ui.focus)
            .flex_1()
            .min_h_0()
            .w_full()
            .min_w_0()
            // Overflow clips rectangularly; let the modal paint its rounded background.
            .text_color(rgb(palette().text))
            .child(
                h_flex()
                    .id("settings-search-bar")
                    .debug_selector(|| "settings-search-bar".into())
                    .w_full()
                    .min_w_0()
                    .flex_shrink_0()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .border_b_1()
                    .border_color(rgb(palette().border))
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .gap_2()
                            .when(!narrow, |title| title.w(px(navigation_width - 12.)))
                            .font_semibold()
                            .text_size(ui_text_size(16.))
                            .child(
                                Icon::new(FullIconName::Settings)
                                    .size(ui_text_size(18.))
                                    .text_color(rgb(palette().muted)),
                            )
                            .child(conduit::i18n::text_static("files.settings")),
                    )
                    .child(
                        div().flex_1().min_w_0().child(
                            settings_input(&self.settings_ui.search)
                                .max_w(ui_text_size(460.))
                                .prefix(FullIconName::Search)
                                .aria_label(conduit::i18n::text_static(
                                    "settings.workspace.search_all_settings",
                                ))
                                .cleanable(true),
                        ),
                    )
                    .child(
                        Button::new("settings-toggle-expanded")
                            .debug_selector(|| "settings-toggle-expanded".into())
                            .settings_control()
                            .ghost()
                            .flex_shrink_0()
                            .selected(self.settings_ui.expanded)
                            .label(conduit::i18n::text_static(if self.settings_ui.expanded {
                                "settings.workspace.restore_size"
                            } else {
                                "settings.workspace.expand"
                            }))
                            .accessibility_label(conduit::i18n::text_static(
                                if self.settings_ui.expanded {
                                    "settings.workspace.restore_size"
                                } else {
                                    "settings.workspace.expand"
                                },
                            ))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_settings_expanded(window, cx);
                            })),
                    )
                    .child(
                        Button::new("settings-close")
                            .debug_selector(|| "settings-close".into())
                            .small()
                            .ghost()
                            .size(ui_text_size(32.))
                            .icon(FullIconName::X)
                            .accessibility_label(conduit::i18n::text_static("search.key_close"))
                            .tooltip(conduit::i18n::text_static("chat.turn_diff.close_esc"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_settings(window, cx)),
                            ),
                    ),
            )
            .child(self.settings_body(window, navigation_width, available_width, cx.entity(), cx))
            .child(self.settings_save_status(cx))
            .on_action(cx.listener(|this, _: &OpenSettingsShortcut, window, cx| {
                this.open_settings(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusSettingsSearch, window, cx| {
                if this.settings_ui.open && !this.has_settings_child_dialog(window, cx) {
                    this.settings_ui
                        .search
                        .read(cx)
                        .focus_handle(cx)
                        .focus(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &LeaveSettings, window, cx| {
                if !this.has_settings_child_dialog(window, cx) {
                    this.settings_escape(window, cx);
                }
            }))
            .focus_trap("settings-focus-trap", &self.settings_ui.focus)
            .into_any_element()
    }

    pub(super) fn settings_content_pane(
        &self,
        compact: bool,
        searching: bool,
        content: SettingsContent,
        view: Entity<Self>,
    ) -> impl IntoElement {
        let route =
            SettingsRoute::from_index(self.settings_ui.page).unwrap_or(SettingsRoute::General);
        let (_, title, _) = navigation::PAGES[route.navigation_index()];
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .when(compact, |pane| {
                pane.child(
                    div()
                        .id("settings-category-bar")
                        .debug_selector(|| "settings-category-bar".into())
                        .px_4()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(palette().border))
                        .flex_shrink_0()
                        .child(self.settings_category_selector(view)),
                )
            })
            .when(!compact || searching, |pane| {
                pane.child(
                    v_flex()
                        .id("settings-page-heading")
                        .debug_selector(|| "settings-page-heading".into())
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .px_4()
                        .pt_4()
                        .pb_3()
                        .gap_1()
                        .child(
                            div()
                                .text_size(ui_text_size(20.))
                                .line_height(relative(1.3))
                                .font_semibold()
                                .child(if searching {
                                    conduit::i18n::text_static("settings.workspace.search_results")
                                } else {
                                    conduit::i18n::source(title)
                                }),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .line_height(relative(1.5))
                                .text_color(rgb(palette().muted))
                                .child(if searching {
                                    conduit::i18n::text_static(
                                        "settings.workspace.search_description",
                                    )
                                } else {
                                    route.description()
                                }),
                        ),
                )
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .max_w(px(SETTINGS_CONTENT_MAX_WIDTH))
                    .child(content.into_element()),
            )
    }

    fn settings_escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_ui.open {
            return;
        }
        if self.settings_ui.search.read(cx).value().is_empty() {
            if self.settings_ui.page == 1
                && (!self
                    .settings_ui
                    .appearance_filter
                    .read(cx)
                    .value()
                    .is_empty()
                    || self.settings_ui.appearance_modified_only
                    || self.settings_ui.appearance_group.is_some()
                    || self.settings_ui.group.is_some())
            {
                self.clear_appearance_filters(window, cx);
                return;
            }
            if self.settings_ui.page == 8 && self.connection_settings.service_detail_open {
                self.connection_settings.service_detail_open = false;
                self.settings_ui.focus.focus(window, cx);
                cx.notify();
            } else {
                self.close_settings(window, cx);
            }
        } else {
            self.settings_ui
                .search
                .update(cx, |input, cx| input.set_value("", window, cx));
            cx.notify();
        }
    }

    fn settings_save_status(&self, cx: &App) -> AnyElement {
        let disabled = !self.writable || self.closing;
        let (icon, color, message) = if let Some(error) = &self.persistence.error {
            (
                FullIconName::TriangleAlert,
                palette().danger_text,
                conduit::i18n::format("notifications.save_failed", &[("error", error.to_string())]),
            )
        } else if disabled {
            (
                FullIconName::Lock,
                palette().muted,
                conduit::i18n::text_static(
                    "settings.workspace.read_only_mode_settings_cannot_be_changed",
                )
                .into(),
            )
        } else if self.persistence.busy() {
            (
                FullIconName::Clock,
                palette().muted,
                conduit::i18n::text_static("settings.workspace.saving_changes").into(),
            )
        } else {
            (
                FullIconName::Check,
                palette().muted,
                conduit::i18n::text_static("settings.workspace.preferences_save_automatically")
                    .into(),
            )
        };
        h_flex()
            .id("settings-workspace-footer")
            .debug_selector(|| "settings-workspace-footer".into())
            .flex_shrink_0()
            .min_h(px(32.))
            .px_4()
            .py_1()
            .gap_2()
            .flex_wrap()
            .border_t_1()
            .border_color(rgb(palette().border))
            // Match the inner edge of the modal's one-pixel border.
            .rounded_b((cx.theme().radius_lg - px(1.)).max(px(0.)))
            .bg(chrome_background(palette().canvas))
            .text_size(ui_text_size(12.))
            .child(Icon::new(icon).small().text_color(rgb(color)))
            .child(div().text_color(rgb(color)).child(message))
            .into_any_element()
    }
}
