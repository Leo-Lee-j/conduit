use super::super::{WorkMode, compact, preview};
use gpui_kit::{Focusable as _, TestAppContext, VisualTestContext, px, size};

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

#[cfg(target_os = "windows")]
#[gpui_kit::test]
fn design_annotation_returns_to_an_editable_draft_without_sending(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-feedback");
    let session = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Feedback".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            app.selected_session.unwrap()
        })
    });
    for width in [1400., 866.] {
        cx.simulate_resize(size(px(width), px(900.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.input.update(cx, |input, cx| {
                    input.set_value("保留原有草稿 🖌️", window, cx);
                    input.set_selected_range(0..6, cx);
                });
                app.select_design_pane(compact::Pane::Artwork, window, cx);
                window.blur(cx);
            });
        });
        draw(cx);
        let expected = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.design_ui.preview = Some(preview::Preview::with_annotation("button#buy: 购买"));
                app.poll_design(window, cx);
                let text = app.input.read(cx).value().to_string();
                assert!(text.starts_with("保留原有草稿 🖌️\n[Design "));
                assert!(text.ends_with(" · button#buy: 购买]\n"));
                assert_eq!(app.input.read(cx).selected_range(), text.len()..text.len());
                assert!(app.input.read(cx).focus_handle(cx).is_focused(window));
                assert_eq!(app.drafts[&session], text);
                text
            })
        });
        draw(cx);
        assert!(cx.debug_bounds("design-chat-panel").is_some());
        assert_eq!(
            cx.debug_bounds("design-artwork-panel").is_some(),
            width >= 960.
        );
        // No click or manual focus call: typing must continue after the annotation.
        cx.simulate_input("把这个按钮改成蓝色");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                assert_eq!(
                    app.input.read(cx).value().as_ref(),
                    format!("{expected}把这个按钮改成蓝色")
                );
                assert_eq!(app.selected_session, Some(session));
                assert!(!app.session_control.runs.contains_key(&session));
                assert_eq!(app.session(session).unwrap().message_count(), 0);
                window.blur(cx);
                app.poll_design(window, cx);
                assert!(!app.input.read(cx).focus_handle(cx).is_focused(window));
                assert_eq!(app.input.read(cx).value().matches("button#buy").count(), 1);
            });
        });
    }
}

#[gpui_kit::test]
fn design_annotation_does_not_write_into_an_unavailable_conversation(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-feedback-unavailable");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Feedback".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let session = app.selected_session;
            for (writable, selected, mode) in [
                (false, session, WorkMode::Design),
                (true, None, WorkMode::Design),
                (true, Some(1), WorkMode::Design),
                (true, session, WorkMode::Coding),
            ] {
                app.writable = writable;
                app.selected_session = selected;
                app.design_ui.mode = mode;
                app.input
                    .update(cx, |input, cx| input.set_value("keep", window, cx));
                assert!(!app.can_annotate_design());
                app.apply_design_annotation("button: ignore", window, cx);
                assert_eq!(app.input.read(cx).value().as_ref(), "keep");
            }
        });
    });
}
