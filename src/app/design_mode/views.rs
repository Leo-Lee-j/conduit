use super::*;

mod artwork;
pub(super) mod brief;
mod chat_artwork;
mod home;
mod project_picker;
pub(super) mod revision_update;

impl ConduitApp {
    pub(in crate::app) fn hide_design_preview_for_dialog(&self) {
        if let Some(preview) = &self.design_ui.preview {
            preview.visible(false);
        }
    }

    pub(in crate::app) fn coding_design_badge(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.design_ui.mode != WorkMode::Coding {
            return None;
        }
        let session = self.selected_session?;
        let (project, baseline) = self.store.design.projects.iter().find_map(|project| {
            project
                .coding_baseline(session)
                .map(|baseline| (project, baseline))
        })?;
        let id = project.id;
        let revision = baseline.revision.id.clone();
        let mut row = h_flex()
            .items_center()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                Button::new("coding-design-baseline")
                    .small()
                    .ghost()
                    .label(format!("Design v{}", baseline.version))
                    .tooltip(format!("{} · {}", project.title, revision))
                    .disabled(!self.can_enter_mode(WorkMode::Design))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.open_coding_revision(session, id, &revision, window, cx);
                    })),
            );
        if let Some(latest) = baseline.update
            && !self.design_save_pending()
        {
            let update = revision_update::UpdateTarget::new(session, id, baseline.revision, latest);
            row = row.child(
                Button::new("coding-design-update")
                    .debug_selector(|| "coding-design-update".into())
                    .small()
                    .outline()
                    .label(conduit::i18n::format(
                        "design.revision_available",
                        &[("version", format!("v{}", project.revisions.len()))],
                    ))
                    .tooltip(label("design.compare_revisions"))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.review_coding_update(&update, window, cx);
                    })),
            );
        }
        Some(row.into_any_element())
    }

    pub(in crate::app) fn mode_navigation(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut row = h_flex()
            .items_center()
            .flex_shrink_0()
            .gap(px(4.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (mode, id, title, icon) in [
            (
                WorkMode::Home,
                "mode-home",
                label("design.home"),
                FullIconName::House,
            ),
            (
                WorkMode::Design,
                "mode-design",
                "Design",
                FullIconName::PanelsTopLeft,
            ),
            (
                WorkMode::Coding,
                "mode-coding",
                "Coding",
                FullIconName::SquareTerminal,
            ),
        ] {
            row = row.child(
                Button::new(id)
                    .debug_selector(move || id.into())
                    .icon(icon)
                    .accessibility_label(title)
                    .tooltip(title)
                    .small()
                    .compact()
                    .ghost()
                    .w(px(36.))
                    .h(px(28.))
                    .flex_shrink_0()
                    .selected(self.design_ui.mode == mode)
                    .disabled(
                        self.closing
                            || self.design_save_pending()
                            || (mode == WorkMode::Design && self.design_ui.busy),
                    )
                    .on_click(
                        cx.listener(move |app, _, window, cx| app.set_work_mode(mode, window, cx)),
                    ),
            );
        }
        row.into_any_element()
    }

    pub(in crate::app) fn render_lifecycle(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let focus = self
            .design_ui
            .lifecycle_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let title = self.render_workbench_title_bar(cx);
        let content = if self.design_ui.mode == WorkMode::Home {
            self.render_mode_home(window, cx)
        } else {
            self.render_design_workspace(window, cx)
        };
        v_flex()
            .id("lifecycle-root")
            .debug_selector(|| "lifecycle-root".into())
            .track_focus(&focus)
            .capture_any_mouse_down(|_, window, _| preview::focus_host_window(window))
            .size_full()
            .bg(rgb(palette().canvas))
            .text_color(rgb(palette().text))
            .text_size(ui_text_size(13.))
            .child(title)
            .child(content)
            .child(self.notification_banner(cx))
            .on_action(cx.listener(|app, _: &OpenSettingsShortcut, window, cx| {
                app.open_settings(window, cx)
            }))
            .into_any_element()
    }

    fn render_design_workspace(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = window.viewport_size().width;
        let pane = self.design_ui.compact.sync_width(width);
        let Some(project) = self.design_project() else {
            return self.render_design_start(cx);
        };
        // Retain the user's divider position while the split is off screen.
        let split = window.use_keyed_state("design-split", cx, |_, _| ResizableState::default());
        if let Some(pane) = pane {
            let panel = match pane {
                compact::Pane::Chat => {
                    if let Some(preview) = &self.design_ui.preview {
                        preview.visible(false);
                    }
                    self.render_design_chat(window, cx)
                }
                compact::Pane::Artwork => self.render_design_artwork(project, window, cx),
            };
            return self.render_compact_workspace(pane, panel, cx);
        }

        let artwork = self.render_design_artwork(project, window, cx);
        let brief_panel = self.render_brief_panel(cx);
        let artwork_pane = match brief_panel {
            None => artwork,
            Some(panel) => h_flex()
                .size_full()
                .min_w_0()
                .min_h_0()
                .child(div().flex_1().min_w_0().min_h_0().child(artwork))
                .child(
                    div()
                        .w(px(280.))
                        .h_full()
                        .flex_shrink_0()
                        .border_l_1()
                        .border_color(rgb(palette().border))
                        .child(panel),
                )
                .into_any_element(),
        };
        let chat = self.render_design_chat(window, cx);
        let chat_width = (f32::from(width) * 0.25).clamp(285., 480.);
        div()
            .flex_1()
            .min_h_0()
            .child(
                h_resizable("design-workspace")
                    .with_state(&split)
                    .child(
                        resizable_panel()
                            .size(px(chat_width))
                            .size_range(px(280.)..px(560.))
                            .child(chat),
                    )
                    .child(resizable_panel().child(artwork_pane)),
            )
            .into_any_element()
    }

    fn render_design_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.ensure_selected_transcript(cx);
        self.sync_chat_rows();
        let messages = self.render_chat_messages(chat::ChatLayout::Design, cx);
        let mut chat = v_flex()
            .id("design-chat-panel")
            .debug_selector(|| "design-chat-panel".into())
            .w_full()
            .h_full()
            .min_h_0()
            .bg(rgb(palette().canvas))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .px_3()
                    .py_2()
                    .items_center()
                    .gap_2()
                    .border_b_1()
                    .border_color(rgb(palette().border))
                    .child(self.design_new_project_button(cx))
                    .child(div().flex_1())
                    .child(self.design_conversations_button(cx)),
            )
            .when(self.selected_session.is_some(), |chat| chat.child(messages))
            .children(self.design_chat_artwork(cx));
        if self.selected_session.is_none() {
            return chat
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .p_4()
                        .gap_3()
                        .child(
                            div()
                                .text_sm()
                                .text_color(rgb(palette().muted))
                                .child(label("design.start_conversation_hint")),
                        )
                        .child(
                            Button::new("design-chat-start")
                                .debug_selector(|| "design-chat-start".into())
                                .small()
                                .primary()
                                .icon(IconName::Plus)
                                .label(label("design.new_conversation"))
                                .disabled(
                                    !self.writable
                                        || !self.can_enter_mode(WorkMode::Design)
                                        || self.composer_save_pending(),
                                )
                                .on_click(cx.listener(|app, _, window, cx| {
                                    if let Some(index) = app.selected_workspace {
                                        app.new_design_conversation(index, window, cx);
                                    }
                                })),
                        ),
                )
                .into_any_element();
        }
        if let Some(id) = self.selected_session {
            chat = chat.children(self.media_summary(id, cx));
            chat = chat.children(self.render_chat_approval(id, window, cx));
        }
        chat.child(self.render_composer(chat::ChatLayout::Design, window, cx))
            .into_any_element()
    }
}
