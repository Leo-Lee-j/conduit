use super::draw;
use crate::app::{
    ConduitApp,
    design_mode::WorkMode,
    queue::tests::{fixture, running},
};
use crate::design::DesignProject;
use gpui_kit::{
    Entity, Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext,
    base::test_support::find, component::WindowExt as _, px, size,
};

// Keep the session, draft and cached timeline identical while changing their host.
fn set_mode(app: &Entity<ConduitApp>, cx: &mut VisualTestContext, mode: WorkMode) {
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.design_ui.mode = mode;
            cx.notify();
        })
    });
    draw(cx);
}

fn project(app: &mut ConduitApp) {
    app.startup = None;
    app.writable = true;
    app.store.ui.full_width_content = true;
    app.store.design.projects.push(DesignProject {
        id: 1,
        title: "Interface".into(),
        workspace: app.store.workspaces[0].path.clone(),
        design_session: Some(1),
        ..Default::default()
    });
    app.store.design.selected_project = Some(1);
}

#[gpui_kit::test]
fn design_reclaims_outline_space_and_coding_restores_it(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "chat-layout-switch");
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            project(app);
            app.session_mut(1).unwrap().messages = vec![
                serde_json::from_value(serde_json::json!({
                    "key": "prompt", "kind": "User", "text": "Draw a card"
                }))
                .unwrap(),
            ];
            app.input
                .update(cx, |input, cx| input.set_value("draft", window, cx));
        })
    });
    for mode in [WorkMode::Coding, WorkMode::Design, WorkMode::Coding] {
        set_mode(&app, cx, mode);
        let coding = mode == WorkMode::Coding;
        assert_eq!(cx.debug_bounds("message-outline-rail-1").is_some(), coding);
        let frame = cx.debug_bounds("chat-transcript").unwrap();
        let viewport = cx.update(|_, cx| app.read(cx).scroll.viewport_bounds());
        let top_gap = viewport.top() - frame.top();
        if coding {
            assert!(top_gap > px(25.));
        } else {
            assert_eq!(top_gap, px(12.));
            let panel = cx.debug_bounds("design-chat-panel").unwrap();
            assert!(f32::from(frame.size.width - panel.size.width).abs() <= 1.);
            let composer = cx.debug_bounds("composer").unwrap();
            assert!(f32::from(composer.left() - panel.left() - px(12.)).abs() <= 1.);
            assert!(f32::from(panel.right() - composer.right() - px(12.)).abs() <= 1.);
        }
        let row = cx.debug_bounds("message-row-0").unwrap();
        let content = cx.debug_bounds("user-message-0").unwrap();
        // The content starts inside a 1px message-card border.
        let inset = content.left() - row.left() - px(1.);
        assert!(f32::from(inset - px(if coding { 24. } else { 12. })).abs() <= 1.);
        let right_inset = row.right() - content.right() - px(1.);
        assert!(f32::from(inset - right_inset).abs() <= 1.);
        if !coding {
            assert!(f32::from(top_gap - inset).abs() <= 1.);
        }
        cx.update(|window, cx| {
            let input = &app.read(cx).input;
            assert_eq!(input.read(cx).value().as_ref(), "draft");
            assert_ne!(
                find(window, &[], &("input", input.entity_id()).into())
                    .unwrap()
                    .disabled(),
                Some(true)
            );
            assert_eq!(
                find(window, &[], &"chat-new-session".into()).is_some(),
                coding
            );
            assert_ne!(
                find(window, &[], &"send".into()).unwrap().disabled(),
                Some(true)
            );
            for id in [
                "attach-file",
                "permission-picker-trigger",
                "composer-model-trigger",
            ] {
                assert!(find(window, &[], &id.into()).is_some(), "{id}");
            }
        });
    }
}

#[gpui_kit::test]
fn design_renders_activity_and_approval_before_the_first_message(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "chat-layout-empty-run");
    cx.simulate_resize(size(px(1200.), px(800.)));
    let sender = cx.update(|_, cx| {
        app.update(cx, |app, _| {
            project(app);
            let sender = running(app, 1);
            let run = app.session_control.runs.get_mut(&1).unwrap();
            run.approvals.push(crate::protocol::Approval {
                id: "review".into(),
                title: "Review".into(),
                detail: String::new(),
                wire_id: serde_json::json!(1),
                input: serde_json::json!({}),
                allow_once: true,
                kind: crate::protocol::ApprovalKind::ClaudeTool,
            });
            sender
        })
    });
    set_mode(&app, cx, WorkMode::Design);
    for id in ["engine-activity", "stop", "chat-approval-1"] {
        assert!(cx.debug_bounds(id).is_some(), "{id}");
    }
    // The same slot must accept interactive questions as the run continues.
    use crate::protocol::{Approval, ApprovalKind, Event};
    sender
        .send(Event::ApprovalCancelled("review".into()))
        .unwrap();
    sender.send(Event::Approval(Approval {
        id: "question".into(), title: "Choose".into(), detail: String::new(),
        wire_id: serde_json::json!(2),
        input: serde_json::json!({"questions": [{"question":"Which layout?", "options":[{"label":"Grid"}]}]}),
        allow_once: false, kind: ApprovalKind::ClaudeUserInput,
    })).unwrap();
    cx.update(|window, cx| app.update(cx, |app, cx| app.poll_streams(window, cx)));
    draw(cx);
    assert!(cx.debug_bounds("cli-user-input").is_some());
    assert!(cx.debug_bounds("cli-question-text-0").is_some());
}

#[gpui_kit::test]
fn settings_dialog_preserves_design_and_home_workspaces(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "settings-preserve-work-mode");
    cx.update(|window, cx| {
        cx.set_reduce_motion(true);
        cx.bind_keys([gpui_kit::KeyBinding::new(
            "ctrl-,",
            crate::app::OpenSettingsShortcut,
            None,
        )]);
        app.update(cx, |app, cx| {
            project(app);
            app.input.update(cx, |input, cx| {
                input.set_value("retained design draft", window, cx);
                input.set_selected_range(2..8, cx);
            });
        });
    });
    for (mode, workspace, widths) in [
        (WorkMode::Design, "design-chat-panel", [1200., 1000.]),
        (WorkMode::Home, "mode-home-page", [1200., 1000.]),
        (WorkMode::Design, "design-artwork-panel", [850., 700.]),
    ] {
        cx.simulate_resize(size(px(widths[0]), px(800.)));
        set_mode(&app, cx, mode);
        if workspace == "design-artwork-panel" {
            let artwork = cx.debug_bounds("design-pane-artwork").unwrap().center();
            cx.simulate_mouse_down(artwork, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(artwork, MouseButton::Left, Modifiers::default());
            draw(cx);
        }
        // A mouse click does not give the title-bar button focus. Exercise
        // closing without any prior focus target for Root to restore.
        cx.update(|window, cx| window.blur(cx));
        let before = app.read_with(cx, |app, _| {
            (
                app.selected_workspace,
                app.selected_session,
                app.store.design.selected_project,
                app.store.ui.last_work_mode,
            )
        });
        assert!(cx.debug_bounds(workspace).is_some());
        let settings = cx.debug_bounds("title-settings").unwrap().center();
        cx.simulate_mouse_down(settings, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(settings, MouseButton::Left, Modifiers::default());
        for (width, height) in [(widths[0], 800.), (widths[1], 720.)] {
            cx.simulate_resize(size(px(width), px(height)));
            draw(cx);
            assert!(cx.debug_bounds("settings-workspace").is_some());
            assert!(cx.debug_bounds("lifecycle-root").is_some());
            assert!(cx.debug_bounds(workspace).is_some());
            assert!(cx.debug_bounds("message-outline-rail-1").is_none());
            cx.update(|window, cx| {
                let app = app.read(cx);
                assert_eq!(app.design_ui.mode, mode);
                assert!(
                    app.settings_ui
                        .search
                        .read(cx)
                        .focus_handle(cx)
                        .is_focused(window)
                );
                assert_eq!(window.active_dialog_count(cx), 1);
            });
        }
        let close = cx.debug_bounds("settings-close").unwrap().center();
        cx.simulate_mouse_down(close, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(close, MouseButton::Left, Modifiers::default());
        draw(cx);
        assert!(cx.debug_bounds("settings-workspace").is_none());
        assert!(cx.debug_bounds(workspace).is_some());
        app.read_with(cx, |app, cx| {
            assert_eq!(app.design_ui.mode, mode);
            assert_eq!(
                (
                    app.selected_workspace,
                    app.selected_session,
                    app.store.design.selected_project,
                    app.store.ui.last_work_mode,
                ),
                before
            );
            assert_eq!(app.input.read(cx).value(), "retained design draft");
            assert_eq!(app.input.read(cx).selected_range(), 2..8);
        });
        cx.update(|window, cx| {
            assert!(
                app.read(cx)
                    .design_ui
                    .lifecycle_focus
                    .as_ref()
                    .unwrap()
                    .contains_focused(window, cx)
            );
        });
        cx.simulate_keystrokes("ctrl-,");
        draw(cx);
        assert!(cx.debug_bounds("settings-workspace").is_some());
        assert!(cx.debug_bounds(workspace).is_some());
        cx.simulate_keystrokes("escape");
        draw(cx);
        assert!(cx.debug_bounds("settings-workspace").is_none());
    }
}
