use super::draw;
use crate::app::{
    ConduitApp,
    design_mode::WorkMode,
    queue::tests::{fixture, running},
};
use crate::design::DesignProject;
use gpui_kit::{Entity, TestAppContext, VisualTestContext, base::test_support::find, px, size};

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
