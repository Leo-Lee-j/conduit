use crate::{
    app::{ConduitApp, design_mode::WorkMode},
    workflow::Criterion,
};
use gpui_kit::{
    Context, Modifiers, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext, Window,
    component::WindowExt as _, point, px, size, test::TestWindowExt as _,
};
use std::path::Path;

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

fn project(
    app: &mut ConduitApp,
    root: &Path,
    window: &mut Window,
    cx: &mut Context<ConduitApp>,
) -> u64 {
    app.create_design(
        root,
        "Checkout".into(),
        "Pay by card".into(),
        vec![],
        window,
        cx,
    )
    .unwrap();
    app.persistence.flush();
    app.poll_design(window, cx);
    app.design_project().unwrap().id
}

fn capture(app: &mut ConduitApp, root: &Path, id: u64, page: &str) -> String {
    let source = root.join("artwork");
    let entry = Path::new("index.html");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join(entry), page).unwrap();
    let task_id = app.store.design.project(id).unwrap().task_id;
    let task = app
        .store
        .workflow
        .tasks
        .iter()
        .find(|t| t.id == task_id)
        .unwrap();
    let revision =
        crate::design::capture_revision(&source, entry, &root.join("snapshots"), task).unwrap();
    let version = revision.id.clone();
    app.store.design.add_revision(id, revision).unwrap();
    version
}

fn sessions(app: &ConduitApp) -> usize {
    app.store.workspaces.iter().map(|w| w.sessions.len()).sum()
}

#[gpui_kit::test]
fn design_handoff_scrolls_frozen_requirements_with_a_reachable_confirm(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-handoff-frozen");
    let viewport = size(px(650.), px(400.));
    cx.simulate_resize(viewport);
    let (id, v1, session_count) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let id = project(app, &root, window, cx);
            let task_id = app.design_project().unwrap().task_id;
            let task = app
                .store
                .workflow
                .tasks
                .iter_mut()
                .find(|t| t.id == task_id)
                .unwrap();
            task.title = "Captured checkout".into();
            task.goal = "Capture this goal. ".repeat(200);
            task.criteria = (1..=50)
                .map(|n| Criterion {
                    text: format!("Criterion {n}"),
                    done: n % 2 == 0,
                    ..Default::default()
                })
                .collect();
            let v1 = capture(app, &root, id, "first");
            let task = app
                .store
                .workflow
                .tasks
                .iter_mut()
                .find(|t| t.id == task_id)
                .unwrap();
            task.title = "Replacement title".into();
            task.goal = "Replacement goal".into();
            task.criteria.clear();
            capture(app, &root, id, "second");
            app.store.design.select_revision(id, &v1).unwrap();
            let count = sessions(app);
            app.design_handoff_dialog(window, cx);
            (id, v1, count)
        })
    });
    draw(cx);
    let surface = cx.debug_bounds("dialog-0").unwrap();
    let confirm = cx.debug_bounds("design-handoff-confirm").unwrap();
    assert!(confirm.bottom() <= viewport.height && surface.contains(&confirm.center()));
    assert!(
        cx.debug_bounds("design-handoff-hint")
            .is_none_or(|hint| !surface.contains(&hint.center()))
    );
    cx.simulate_event(ScrollWheelEvent {
        position: surface.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-16000.))),
        ..Default::default()
    });
    draw(cx);
    let hint = cx.debug_bounds("design-handoff-hint").unwrap();
    assert!(surface.contains(&hint.center()) && hint.bottom() <= confirm.top());
    assert_eq!(cx.debug_bounds("design-handoff-confirm"), Some(confirm));
    cx.update(|window, cx| {
        for (index, checked) in [(48_usize, false), (49, true)] {
            let row = window.find(("design-brief-criterion", index));
            assert_eq!(
                row.label(),
                Some(format!("Criterion {}", index + 1).as_str())
            );
            assert_eq!(row.checked(), Some(checked));
            assert_eq!(row.disabled(), Some(true));
        }
        assert_eq!(sessions(app.read(cx)), session_count);
    });
    cx.simulate_click(confirm.center(), Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(sessions(app), session_count + 1);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            let binding = app
                .store
                .design
                .project(id)
                .unwrap()
                .implementation
                .as_ref()
                .unwrap();
            assert_eq!(binding.revision_id, v1);
            let prompt = app.input.read(cx).value();
            assert!(prompt.contains("Captured checkout") && prompt.contains("Capture this goal."));
            assert!(!prompt.contains("Replacement"));
            assert!(app.session_control.runs.is_empty());
        })
    });
}

#[gpui_kit::test]
fn stale_design_handoff_cannot_confirm_another_project_version_or_mode(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-handoff-stale-review");
    let (other, id, v1, v2, count) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let other = project(app, &root, window, cx);
            let id = project(app, &root, window, cx);
            let v1 = capture(app, &root, id, "one");
            let v2 = capture(app, &root, id, "two");
            (other, id, v1, v2, sessions(app))
        })
    });
    for change in ["project", "version", "home"] {
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                assert!(app.select_design_project(id, window, cx));
                app.store.design.select_revision(id, &v1).unwrap();
                app.design_handoff_dialog(window, cx);
            })
        });
        draw(cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                match change {
                    "project" => assert!(app.select_design_project(other, window, cx)),
                    "version" => app.store.design.select_revision(id, &v2).unwrap(),
                    _ => app.set_work_mode(WorkMode::Home, window, cx),
                }
                cx.notify();
            })
        });
        draw(cx);
        cx.update(|window, _| {
            assert_eq!(window.find("design-handoff-confirm").disabled(), Some(true))
        });
        let button = cx.debug_bounds("design-handoff-confirm").unwrap();
        cx.simulate_click(button.center(), Modifiers::default());
        draw(cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert_eq!(sessions(app), count);
            assert!(!app.design_ui.busy && !app.design_save_pending());
            assert!(
                app.store
                    .design
                    .projects
                    .iter()
                    .all(|p| p.implementation.is_none())
            );
            window.close_dialog(cx);
        });
    }
    // Verification completes on a later UI turn. Keep the old project's viewed
    // revision unchanged so comparing only that project's bookmark would pass.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(app.select_design_project(id, window, cx));
            app.store.design.select_revision(id, &v1).unwrap();
            let reviewed = app.design_project().unwrap().clone();
            let revision = reviewed.viewed().unwrap().clone();
            app.prepare_design_handoff(reviewed, revision, window, cx);
            assert!(app.design_ui.busy);
            app.store.design.select_project(other).unwrap();
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(sessions(app), count);
        assert!(
            app.store
                .design
                .projects
                .iter()
                .all(|p| p.implementation.is_none())
        );
        assert!(!app.design_ui.busy && !app.design_save_pending());
    });
}
