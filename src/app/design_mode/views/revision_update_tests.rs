use super::UpdateTarget;
use crate::app::design_mode::WorkMode;
use gpui_kit::{TestAppContext, component::WindowExt as _};
use std::path::Path;

#[gpui_kit::test]
fn coding_update_reviews_a_pinned_pair_and_hands_off_only_on_confirmation(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-revision-update");
    let (id, original, latest, _sender) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let source = root.join("artwork");
            std::fs::create_dir_all(&source).unwrap();
            app.create_design(&root, "Checkout".into(), "Pay".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let project = app.design_project().unwrap();
            let id = project.id;
            let task = app
                .store
                .workflow
                .tasks
                .iter()
                .find(|task| task.id == project.task_id)
                .unwrap()
                .clone();
            let capture = |name: &str| {
                std::fs::write(source.join("index.html"), name).unwrap();
                crate::design::capture_revision(
                    &source,
                    Path::new("index.html"),
                    &root.join("snapshots"),
                    &task,
                )
                .unwrap()
            };
            let before = capture("old");
            let after = capture("new");
            app.store.design.add_revision(id, before.clone()).unwrap();
            app.store
                .design
                .bind_implementation(id, 1, &before.id)
                .unwrap();
            app.store.design.add_revision(id, after.clone()).unwrap();
            app.store.design.select_revision(id, &before.id).unwrap();
            app.store.design.selected_project = None;
            assert!(app.enter_coding_target(&root, Some(1), window, cx));
            let sender = crate::app::queue::tests::running(app, 1);
            app.input.update(cx, |input, cx| {
                input.set_value("edited old draft", window, cx)
            });

            let target = UpdateTarget::new(1, id, &before, &after);
            app.review_coding_update(&target, window, cx);
            assert!(window.has_active_dialog(cx));
            window.close_dialog(cx);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.store.design.selected_project, None);
            assert_eq!(
                app.store
                    .design
                    .project(id)
                    .unwrap()
                    .viewed_revision
                    .as_ref(),
                Some(&before.id)
            );
            assert_eq!(app.input.read(cx).value().as_ref(), "edited old draft");

            let latest = capture("newest");
            app.store.design.add_revision(id, latest.clone()).unwrap();
            app.store.design.select_revision(id, &before.id).unwrap();
            app.prepare_coding_update(&target, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            assert_eq!(app.store.design.selected_project, None);
            assert!(!app.design_ui.busy && !app.design_save_pending());

            app.prepare_coding_update(&UpdateTarget::new(1, id, &before, &latest), window, cx);
            (id, before.id, latest.id, sender)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            let new_session = app.selected_session.unwrap();
            assert_ne!(new_session, 1);
            let project = app.store.design.project(id).unwrap();
            let old = project.coding_baseline(1).unwrap();
            assert_eq!(old.revision.id, original);
            assert_eq!(old.update.unwrap().id, latest);
            let new = project.coding_baseline(new_session).unwrap();
            assert_eq!(new.revision.id, latest);
            assert!(new.update.is_none());
            assert!(app.input.read(cx).value().contains(&latest));
            assert_eq!(app.drafts[&1], "edited old draft");
            assert_eq!(app.session_control.runs.len(), 1);
            assert!(!app.session_control.runs[&1].runtime.is_cancelled());
            assert_eq!(app.session(new_session).unwrap().message_count(), 0);
        })
    });
}

#[gpui_kit::test]
fn working_copy_comparison_opens_only_in_the_requesting_design(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-source-diff");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Checkout".into(), "Pay".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let project = app.design_project().unwrap();
            let (id, task_id) = (project.id, project.task_id);
            let task = app
                .store
                .workflow
                .tasks
                .iter()
                .find(|task| task.id == task_id)
                .unwrap();
            let source = root.join("prototype");
            std::fs::create_dir_all(&source).unwrap();
            std::fs::write(source.join("index.html"), "old").unwrap();
            let revision = crate::design::capture_revision(
                &source,
                Path::new("index.html"),
                &root.join("snapshots"),
                task,
            )
            .unwrap();
            app.store.design.add_revision(id, revision).unwrap();
            let project = app.store.design.project_mut(id).unwrap();
            project.source_root = Some(source.clone());
            project.entry = Some("index.html".into());
            std::fs::write(source.join("index.html"), "new").unwrap();
            app.check_design_changes(window, cx);
            app.set_work_mode(WorkMode::Home, window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(!window.has_active_dialog(cx));
            assert!(!app.design_ui.busy);
            app.set_work_mode(WorkMode::Design, window, cx);
            app.check_design_changes(window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(window.has_active_dialog(cx));
            window.close_dialog(cx);
            assert_eq!(app.design_project().unwrap().revisions.len(), 1);
            assert!(app.design_ui.preview.is_none());
            assert!(app.session_control.runs.is_empty());
        })
    });
}

#[path = "working_copy_comparison_tests.rs"]
mod working_copy_comparison;
