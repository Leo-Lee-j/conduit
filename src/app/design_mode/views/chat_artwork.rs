use super::*;

impl ConduitApp {
    pub(super) fn design_chat_artwork(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let project = self.design_project()?;
        let count = project.artboard_count();
        let id = project.id;
        let epoch = self.design_ui.view_epoch;
        if count == 0 || !self.design_board_view_matches(id, epoch) {
            return None;
        }
        let artwork = format!("{} × {count}", label("design.pane_artwork"));
        let description = format!(
            "{} · {} · {artwork}",
            label("design.open_preview"),
            project.title
        );
        let card = Button::new("design-chat-artwork")
            .debug_selector(|| "design-chat-artwork".into())
            .small()
            .outline()
            .w_full()
            .icon(FullIconName::PanelsTopLeft)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_semibold()
                    .child(project.title.clone()),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .text_color(rgb(palette().muted))
                    .child(artwork),
            )
            .child(Icon::new(IconName::ChevronRight).xsmall())
            .accessibility_label(description.clone())
            .tooltip(description)
            .disabled(self.design_ui.busy || self.design_save_pending())
            .on_click(cx.listener(move |app, _, window, cx| {
                app.open_chat_artwork(id, epoch, window, cx);
            }));
        Some(
            div()
                .flex_shrink_0()
                .min_w_0()
                .px_3()
                .py_1()
                .child(card)
                .into_any_element(),
        )
    }

    fn open_chat_artwork(
        &mut self,
        id: u64,
        epoch: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.design_ui.busy
            || self.design_save_pending()
            || window.has_active_dialog(cx)
            || !self.design_board_view_matches(id, epoch)
        {
            return;
        }
        let Some(project) = self
            .store
            .design
            .project_mut(id)
            .filter(|p| p.artboard_count() > 0)
        else {
            return;
        };
        let leaving_snapshot = project.viewed_revision.take().is_some();
        if leaving_snapshot && self.writable {
            self.persist();
        }
        self.select_design_pane(compact::Pane::Artwork, window, cx);
        if leaving_snapshot || self.design_ui.preview.is_none() {
            self.open_design_preview(window, cx);
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::WorkMode;
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    #[gpui_kit::test]
    fn chat_artwork_card_reveals_the_working_copy_in_the_same_conversation(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, root) = crate::app::queue::tests::fixture(cx, "chat-artwork");
        cx.simulate_resize(size(px(866.), px(700.)));
        let (id, session) = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.create_design(&root, "Checkout".into(), "Goal".into(), vec![], window, cx)
                    .unwrap();
                app.persistence.flush();
                app.poll_design(window, cx);
                (app.design_project().unwrap().id, app.selected_session)
            })
        });
        draw(cx);
        assert!(cx.debug_bounds("design-chat-panel").is_some());
        assert!(cx.debug_bounds("design-chat-artwork").is_none());

        let paths = [root.join("one.html"), root.join("two.html")];
        for path in &paths {
            std::fs::write(path, "<title>Checkout</title>").unwrap();
        }
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let project = app.store.design.project_mut(id).unwrap();
                project.replace_artboard(&paths[0]).unwrap();
                assert_eq!(project.artboard_count(), 1); // Legacy single-file association.
                project.append_artboards(&paths).unwrap();
                assert_eq!(project.artboard_count(), 2);
                app.capture_design(window, cx);
                app.input
                    .update(cx, |input, cx| input.set_value("unfinished", window, cx));
            })
        });
        draw(cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.poll_design(window, cx);
                assert!(app.design_project().unwrap().viewed().is_some());
                assert!(!app.design_save_pending());
            })
        });
        draw(cx);
        let point = cx.debug_bounds("design-chat-artwork").unwrap().center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        draw(cx);
        assert!(cx.debug_bounds("design-artwork-panel").is_some());
        assert!(cx.debug_bounds("design-chat-panel").is_none());
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                assert!(app.design_project().unwrap().viewed_revision.is_none());
                assert_eq!(app.selected_session, session);
                assert_eq!(app.input.read(cx).value().as_ref(), "unfinished");
                app.set_work_mode(WorkMode::Coding, window, cx);
            })
        });
        draw(cx);
        assert!(cx.debug_bounds("design-chat-artwork").is_none());
    }
}
