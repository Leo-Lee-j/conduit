use super::{Layout, Pane, SPLIT_MIN_WIDTH};
use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};

#[test]
fn preview_poll_requires_the_current_artwork_layout_even_before_the_first_resize_frame() {
    let mut layout = Layout::default();
    let wide = px(SPLIT_MIN_WIDTH);
    let narrow = px(SPLIT_MIN_WIDTH - 1.);
    assert_eq!(layout.sync_width(wide), None);
    assert!(layout.preview_can_show(wide));
    assert!(!layout.preview_can_show(narrow));
    assert_eq!(layout.sync_width(narrow), Some(Pane::Chat));

    layout.preferred = Pane::Artwork;
    assert!(!layout.preview_can_show(narrow));
    assert_eq!(layout.sync_width(narrow), Some(Pane::Artwork));
    assert!(layout.preview_can_show(narrow));
    assert!(!layout.preview_can_show(wide));
    assert_eq!(layout.sync_width(wide), None);
    // E.g. resize in Home, then re-enter Design before its first narrow frame.
    assert!(!layout.preview_can_show(narrow));
    assert_eq!(layout.sync_width(narrow), Some(Pane::Artwork));

    layout.preferred = Pane::Chat;
    assert!(!layout.preview_can_show(narrow));
    assert_eq!(layout.sync_width(narrow), Some(Pane::Chat));
    assert!(!layout.preview_can_show(narrow));
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let point = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    draw(cx);
}

fn assert_panels(cx: &mut VisualTestContext, chat: bool, artwork: bool) {
    assert_eq!(cx.debug_bounds("design-chat-panel").is_some(), chat);
    assert_eq!(cx.debug_bounds("design-artwork-panel").is_some(), artwork);
    assert_eq!(
        cx.debug_bounds("design-pane-chat").is_some(),
        chat != artwork
    );
}

#[gpui_kit::test]
fn compact_tabs_mount_one_panel_and_preserve_the_design_conversation(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-compact");
    cx.simulate_resize(size(px(1400.), px(900.)));
    let (session, project, _sender) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Compact".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let session = app.selected_session.unwrap();
            let project = app.design_project().unwrap().id;
            app.input
                .update(cx, |input, cx| input.set_value("in progress", window, cx));
            let sender = crate::app::queue::tests::running(app, session);
            (session, project, sender)
        })
    });
    draw(cx);
    assert_panels(cx, true, true);
    cx.simulate_resize(size(px(866.), px(700.)));
    draw(cx);
    assert_panels(cx, true, false);
    click(cx, "design-pane-artwork");
    assert_panels(cx, false, true);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(!app.design_ui.chat_pane_visible());
            assert!(app.design_preview_visible(window, cx));
            assert!(app.design_ui.preview.is_none());
        });
    });
    cx.simulate_resize(size(px(1400.), px(900.)));
    draw(cx);
    assert_panels(cx, true, true);
    cx.simulate_resize(size(px(866.), px(700.)));
    draw(cx);
    assert_panels(cx, false, true);
    click(cx, "design-pane-chat");
    assert_panels(cx, true, false);

    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.poll_design(window, cx);
            assert!(!app.design_preview_visible(window, cx));
            assert!(app.design_ui.chat_pane_visible());
            assert_eq!(app.input.read(cx).value().as_ref(), "in progress");
            assert_eq!(app.selected_session, Some(session));
            assert_eq!(app.store.design.selected_project, Some(project));
            assert!(app.session_control.runs.contains_key(&session));
            assert!(app.design_ui.preview.is_none());
        });
    });

    // Re-enter through an activity while Design still remembers its wide split.
    click(cx, "design-pane-artwork");
    cx.simulate_resize(size(px(1400.), px(900.)));
    draw(cx);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(super::WorkMode::Home, window, cx);
        });
    });
    cx.simulate_resize(size(px(866.), px(700.)));
    draw(cx);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(app.open_activity_session(session, window, cx));
            assert!(app.design_ui.chat_pane_visible());
            assert!(!app.design_preview_visible(window, cx));
        });
    });
    draw(cx);
    assert_panels(cx, true, false);
}
