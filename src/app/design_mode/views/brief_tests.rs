use super::Brief;
use crate::{app::ConduitApp, workflow::Criterion};
use gpui_kit::{Modifiers, TestAppContext, VisualTestContext, component::WindowExt as _, px, size};
use std::path::Path;

fn criterion(text: &str, done: bool) -> Criterion {
    Criterion {
        text: text.into(),
        done,
        ..Default::default()
    }
}

fn assert_brief(
    app: &ConduitApp,
    version: Option<usize>,
    title: &str,
    goal: &str,
    criteria: &[(&str, bool)],
) {
    let brief = Brief::for_project(app.design_project().unwrap(), &app.store.workflow).unwrap();
    assert_eq!(brief.version, version);
    assert_eq!(brief.requirements.title, title);
    assert_eq!(brief.requirements.goal, goal);
    let rows: Vec<_> = brief
        .requirements
        .criteria
        .iter()
        .map(|row| (row.text.as_str(), row.done))
        .collect();
    assert_eq!(rows, criteria);
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

#[gpui_kit::test]
fn read_only_brief_panel_shows_selected_requirements_and_preserves_the_editor(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-brief-versions");
    cx.simulate_resize(size(px(1400.), px(900.)));
    let (id, _v1, session) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(
                &root,
                "Checkout".into(),
                "Pay by card".into(),
                vec![criterion("Review", false), criterion("Pay", true)],
                window,
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let project = app.design_project().unwrap();
            let (id, task_id) = (project.id, project.task_id);
            let task = app
                .store
                .workflow
                .tasks
                .iter_mut()
                .find(|t| t.id == task_id)
                .unwrap();
            let source = root.join("artwork");
            std::fs::create_dir_all(&source).unwrap();
            let entry = Path::new("index.html");
            std::fs::write(source.join(entry), "checkout").unwrap();
            let revision =
                crate::design::capture_revision(&source, entry, &root.join("snapshots"), task)
                    .unwrap();
            let v1 = revision.id.clone();
            app.store.design.add_revision(id, revision).unwrap();
            app.store.design.bind_implementation(id, 1, &v1).unwrap();
            app.drafts.insert(1, "Unsent implementation draft".into());
            task.title = "Express checkout".into();
            task.goal.clear();
            task.criteria = vec![criterion("Pay", false), criterion("Review", true)];
            app.input.update(cx, |input, cx| {
                input.set_value("Unsent design draft", window, cx)
            });
            app.writable = false;
            cx.notify();
            (id, v1, app.selected_session.unwrap())
        })
    });

    for version in [Some(1), None] {
        let before = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                if version.is_some() {
                    // The bare fixture selects the working copy; ask for v1's frozen brief.
                    app.store.design.project_mut(id).unwrap().viewed_revision = Some(_v1.clone());
                    assert_brief(
                        app,
                        Some(1),
                        "Checkout",
                        "Pay by card",
                        &[("Review", false), ("Pay", true)],
                    );
                } else {
                    app.store.design.project_mut(id).unwrap().viewed_revision = None;
                    assert_brief(
                        app,
                        None,
                        "Express checkout",
                        "",
                        &[("Pay", false), ("Review", true)],
                    );
                }
                app.design_ui.brief_panel_visible = false;
                assert!(!window.has_active_dialog(cx));
                cx.notify();
                app.store.design.clone()
            })
        });
        draw(cx);
        assert!(cx.debug_bounds("design-brief-panel").is_none());
        let button = cx
            .debug_bounds("design-brief")
            .expect("artwork brief button");
        cx.simulate_click(button.center(), Modifiers::default());
        draw(cx);
        assert!(cx.debug_bounds("design-brief-panel").is_some());
        let close = cx
            .debug_bounds("design-brief-panel-close")
            .expect("brief panel close button");
        cx.simulate_click(close.center(), Modifiers::default());
        draw(cx);
        assert!(cx.debug_bounds("design-brief-panel").is_none());
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx));
            let app = app.read(cx);
            assert_eq!(app.store.design, before);
            assert_eq!(app.selected_session, Some(session));
            assert_eq!(app.drafts[&1], "Unsent implementation draft");
            assert_eq!(app.input.read(cx).value().as_ref(), "Unsent design draft");
            assert!(app.design_ui.preview.is_none());
            assert!(app.design_ui.error.is_none());
        });
    }
}

#[gpui_kit::test]
fn missing_revision_has_no_brief_panel(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-brief-stale");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let mut create = |app: &mut ConduitApp| {
                app.create_design(
                    &root,
                    "Same title".into(),
                    String::new(),
                    vec![],
                    window,
                    cx,
                )
                .unwrap();
                app.persistence.flush();
                app.poll_design(window, cx);
                app.design_project().unwrap().id
            };
            let old = create(app);
            let current = create(app);
            assert_ne!(old, current);
            assert_brief(app, None, "Same title", "", &[]);

            // A saved selection can still name a revision that no longer exists;
            // the panel follows only the selected project and must not fall back.
            let missing = "missing-revision";
            app.store
                .design
                .project_mut(current)
                .unwrap()
                .viewed_revision = Some(missing.into());
            assert!(
                Brief::for_project(app.design_project().unwrap(), &app.store.workflow).is_none()
            );
            app.design_ui.brief_panel_visible = true;
            assert!(app.render_brief_panel(cx).is_none());
            assert!(!window.has_active_dialog(cx));
        })
    });
}
