use crate::{
    app::{ConduitApp, design_mode::label, queue::tests::fixture},
    design::{self, DesignState},
    workflow::{Criterion, WorkItem},
};
use gpui_kit::{
    Entity, Modifiers, TestAppContext, VisualTestContext, component::WindowExt as _, px, size,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

const GOAL: &str = "Pay by card";
const ENTRY: &str = "index.html";
const OTHER_ENTRY: &str = "receipt.html";

fn setup<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (Entity<ConduitApp>, &'a mut VisualTestContext, PathBuf) {
    let (app, cx, root) = fixture(cx, name);
    cx.simulate_resize(size(px(1400.), px(900.)));
    let source = root.join("prototype");
    fs::create_dir_all(&source).unwrap();
    // Capture stores a canonical root; TEMP may contain Windows 8.3 aliases.
    let source = source.canonicalize().unwrap();
    // Both entries already exist in the snapshot. Choosing either one changes no file bytes.
    fs::write(source.join(ENTRY), "checkout").unwrap();
    fs::write(source.join(OTHER_ENTRY), "receipt").unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(
                &root,
                "Checkout".into(),
                GOAL.into(),
                vec![Criterion {
                    text: "Show total".into(),
                    done: false,
                    ..Default::default()
                }],
                window,
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let id = app.design_project().unwrap().id;
            let revision = design::capture_revision(
                &source,
                Path::new(ENTRY),
                &root.join("snapshots"),
                task_mut(app),
            )
            .unwrap();
            let frozen_id = revision.id.clone();
            app.store.design.add_revision(id, revision).unwrap();
            app.store
                .design
                .bind_implementation(id, 1, &frozen_id)
                .unwrap();
            let project = app.store.design.project_mut(id).unwrap();
            project.source_root = Some(source.clone());
            project.entry = Some(ENTRY.into());
            cx.notify();
        })
    });
    (app, cx, source)
}

fn task_mut(app: &mut ConduitApp) -> &mut WorkItem {
    let id = app.design_project().unwrap().task_id;
    app.store
        .workflow
        .tasks
        .iter_mut()
        .find(|task| task.id == id)
        .unwrap()
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    draw(cx);
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(bounds.center(), Modifiers::default());
    draw(cx);
}

fn close_diff(cx: &mut VisualTestContext) {
    assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
    click(cx, "design-source-close");
    assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
}

#[gpui_kit::test]
fn read_only_check_distinguishes_a_changed_goal_or_checkbox_from_an_identical_copy(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, source) = setup(cx, "design-compare-requirements");
    let (design_before, session) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            // The newest freeze has a different goal. Only the selected first version matches.
            let project = app.design_project().unwrap();
            let (id, first) = (project.id, project.viewed().unwrap().id.clone());
            let destination = project.workspace.join("snapshots");
            let mut later_task = task_mut(app).clone();
            later_task.goal = "A later frozen goal".into();
            let later =
                design::capture_revision(&source, Path::new(ENTRY), &destination, &later_task)
                    .unwrap();
            app.store.design.add_revision(id, later).unwrap();
            app.store.design.select_revision(id, &first).unwrap();
            app.input.update(cx, |input, cx| {
                input.set_value("Unsent design draft", window, cx)
            });
            app.drafts.insert(1, "Unsent coding draft".into());
            app.writable = false;
            cx.notify();
            (app.store.design.clone(), app.selected_session.unwrap())
        })
    });
    // First exercise the exact same button with no differences at all.
    click(cx, "design-check-source");
    cx.update(|window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert_eq!(
            app.read(cx).design_ui.notice.as_deref(),
            Some(label("design.no_changes"))
        );
    });
    for (goal, checked, section, absent) in [
        (
            "Pay by transfer",
            false,
            "design-diff-goal",
            "design-diff-criteria",
        ),
        (GOAL, true, "design-diff-criteria", "design-diff-goal"),
    ] {
        let workflow_before = cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                let task = task_mut(app);
                task.goal = goal.into();
                task.criteria[0].done = checked;
                cx.notify();
                serde_json::to_value(&app.store.workflow).unwrap()
            })
        });
        click(cx, "design-check-source");
        assert!(cx.debug_bounds(section).is_some(), "missing {section}");
        assert!(cx.debug_bounds(absent).is_none(), "unexpected {absent}");
        close_diff(cx);
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.store.design, design_before);
            assert_eq!(
                serde_json::to_value(&app.store.workflow).unwrap(),
                workflow_before
            );
            assert_eq!(app.selected_session, Some(session));
            assert_eq!(app.input.read(cx).value().as_ref(), "Unsent design draft");
            assert_eq!(app.drafts[&1], "Unsent coding draft");
            assert_eq!(app.session(session).unwrap().message_count(), 0);
            assert!(app.session_control.runs.is_empty());
            assert!(app.design_ui.preview.is_none());
            assert!(app.design_ui.error.is_none());
            assert!(app.design_ui.notice.is_none());
        });
    }
    assert_eq!(fs::read_to_string(source.join(ENTRY)).unwrap(), "checkout");
    assert_eq!(
        fs::read_to_string(source.join(OTHER_ENTRY)).unwrap(),
        "receipt"
    );
    design::verify_revision(design_before.projects[0].viewed().unwrap()).unwrap();
}

#[gpui_kit::test]
fn checking_reselected_html_uses_the_current_entry_and_root_even_when_the_old_root_is_gone(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, source) = setup(cx, "design-compare-reselected-html");
    let (id, revision) = cx.update(|_, cx| {
        let project = app.read(cx).design_project().unwrap();
        (project.id, project.viewed().unwrap().id.clone())
    });
    let moved = source.with_file_name(format!("moved-{revision}"));
    for (root, entry) in [(&source, OTHER_ENTRY), (&moved, ENTRY)] {
        if root == &moved {
            fs::rename(&source, &moved).unwrap();
            assert!(!source.exists());
        }
        cx.update(|window, cx| app.update(cx, |app, cx| app.choose_design_file(window, cx)));
        cx.simulate_path_prompt_response(|_| Some(vec![root.join(entry)]));
        cx.run_until_parked();
        let before = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.poll_design(window, cx);
                let project = app.design_project().unwrap();
                let imported = project.source_root.as_ref().unwrap();
                assert_ne!(imported, root);
                assert!(
                    imported.starts_with(
                        design::storage::execution_directory(
                            project,
                            crate::store::Store::path().parent().unwrap()
                        )
                        .unwrap()
                    )
                );
                assert_eq!(
                    fs::read(imported.join(entry)).unwrap(),
                    fs::read(root.join(entry)).unwrap()
                );
                assert_eq!(project.entry.as_deref(), Some(Path::new(entry)));
                assert!(project.viewed_revision.is_none());
                app.store.design.select_revision(id, &revision).unwrap();
                cx.notify();
                app.store.design.clone()
            })
        });
        click(cx, "design-check-source");
        assert!(cx.debug_bounds("design-diff-root").is_some());
        assert_eq!(
            cx.debug_bounds("design-diff-entry").is_some(),
            entry != ENTRY
        );
        close_diff(cx);
        cx.update(|_, cx| assert_eq!(app.read(cx).store.design, before));
    }
}

#[gpui_kit::test]
fn incomplete_working_copy_selection_reports_unavailable_even_with_a_readable_old_root(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, source) = setup(cx, "design-compare-unconfigured");
    fs::write(source.join(ENTRY), "old root would show a diff").unwrap();
    for (root, entry) in [
        (None, None),
        (Some(source.clone()), None),
        (None, Some(PathBuf::from(ENTRY))),
    ] {
        let before = cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                let id = app.design_project().unwrap().id;
                let project = app.store.design.project_mut(id).unwrap();
                project.source_root = root;
                project.entry = entry;
                app.design_ui.error = None;
                cx.notify();
                app.store.design.clone()
            })
        });
        click(cx, "design-check-source");
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx));
            let app = app.read(cx);
            assert_eq!(
                app.design_ui.error.as_deref(),
                Some(label("design.source_unavailable"))
            );
            assert!(app.design_ui.notice.is_none());
            assert_eq!(app.store.design, before);
        });
    }
}

fn assert_discarded(app: &Entity<ConduitApp>, cx: &mut VisualTestContext, expected: &DesignState) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert!(!window.has_active_dialog(cx));
        let app = app.read(cx);
        assert!(!app.design_ui.busy);
        assert!(app.design_ui.notice.is_none());
        assert!(app.design_ui.error.is_none());
        assert_eq!(&app.store.design, expected);
    });
}

#[gpui_kit::test]
fn edits_to_live_requirements_discard_the_in_flight_result_for_the_same_revision(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = setup(cx, "design-compare-stale-requirements");
    let before = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            task_mut(app).goal = "Changed goal".into();
            app.check_design_changes(window, cx);
            assert!(app.design_ui.busy);
            // Both versions of the live task differ from the freeze; only a new request may show either.
            task_mut(app).criteria[0].done = true;
            app.store.design.clone()
        })
    });
    assert_discarded(&app, cx, &before);
    click(cx, "design-check-source");
    close_diff(cx);
}

#[gpui_kit::test]
fn switching_to_another_design_task_discards_the_in_flight_result(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, source) = setup(cx, "design-compare-stale-task");
    let before = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let project = app.design_project().unwrap();
            let (id, workspace) = (project.id, project.workspace.clone());
            app.create_design(
                &workspace,
                "Another task".into(),
                GOAL.into(),
                vec![],
                window,
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let other = app.design_project().unwrap().id;
            assert_ne!(other, id);
            assert!(app.select_design_project(id, window, cx));
            fs::write(source.join(ENTRY), "unreviewed edit").unwrap();
            app.check_design_changes(window, cx);
            assert!(app.design_ui.busy);
            // Replace the selection before GPUI can deliver the completion, staying in Design mode.
            app.store.design.select_project(other).unwrap();
            app.store.design.clone()
        })
    });
    assert_discarded(&app, cx, &before);
}
