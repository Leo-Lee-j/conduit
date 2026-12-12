use super::{ConduitApp, WorkMode};
use gpui_kit::{AppContext as _, TestAppContext};

#[::core::prelude::v1::test]
fn legacy_preferences_start_at_home() {
    let old: crate::store::UiSettings = serde_json::from_str("{}").unwrap();
    assert!(!old.remember_work_mode);
    assert_eq!(old.last_work_mode, WorkMode::Home);
}

#[gpui_kit::test]
fn modes_preserve_drafts_and_running_coding_without_starting_design(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-modes");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let sender = crate::app::queue::tests::running(app, 1);
            app.input
                .update(cx, |input, cx| input.set_value("coding draft", window, cx));
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(
                &root,
                "Sample".into(),
                "A small interface".into(),
                vec![],
                window,
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let design_session = app.selected_session.unwrap();
            assert_ne!(design_session, 1);
            assert_eq!(app.drafts[&1], "coding draft");
            assert!(!app.session_control.runs.contains_key(&design_session));
            assert!(app.design_ui.preview.is_none());
            app.input
                .update(cx, |input, cx| input.set_value("design draft", window, cx));
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "coding draft");
            assert!(!app.session_control.runs[&1].runtime.is_cancelled());
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.selected_session, Some(design_session));
            assert_eq!(app.input.read(cx).value().as_ref(), "design draft");
            app.input
                .update(cx, |input, cx| input.set_selected_range(1..5, cx));
            app.set_work_mode(WorkMode::Home, window, cx);
            assert!(app.design_ui.preview.is_none());
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.selected_session, Some(design_session));
            assert_eq!(app.input.read(cx).selected_range(), 1..5);
            app.set_work_mode(WorkMode::Home, window, cx);
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.selected_workspace_path().as_ref(), Some(&root));
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "coding draft");
            app.show_chat_beside(design_session, window, cx);
            assert!(app.reference_chat_view(design_session).is_none());
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "coding draft");
            assert_eq!(app.drafts[&design_session], "design draft");
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.selected_session, Some(design_session));
            assert_eq!(app.input.read(cx).value().as_ref(), "design draft");
            // A different session opened through existing navigation must not be
            // mislabeled as the current project's design conversation.
            app.switch(0, Some(1), window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            drop(sender);
            app.session_control.runs.clear();
            app.persistence.flush();
        })
    });
}

#[gpui_kit::test]
fn failed_design_save_rolls_back_binding_and_never_switches_or_runs(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-save-failure");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Sample".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let previous = app.store.design.clone();
            app.persistence =
                crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
            app.store.design.projects[0].title = "unsaved".into();
            app.save_design(
                previous.clone(),
                Some(super::NavigationTarget {
                    workspace: root.clone(),
                    session: Some(1),
                }),
                None,
                window,
                cx,
            );
            assert!(app.composer_save_pending());
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(app.store.design, previous);
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert!(app.session_control.runs.is_empty());
            assert_eq!(app.design_ui.error.as_deref(), Some("disk full"));
            assert!(!app.composer_save_pending());
        })
    });
}

#[gpui_kit::test]
fn busy_design_reentry_preserves_coding_context_and_both_drafts(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-busy-reentry");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.input
                .update(cx, |input, cx| input.set_value("coding draft", window, cx));
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Sample".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let design_session = app.selected_session.unwrap();
            app.input
                .update(cx, |input, cx| input.set_value("design draft", window, cx));

            // Hold the worker state without depending on background I/O timing.
            app.design_ui.busy = true;
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            assert_eq!(app.selected_session, Some(1));
            app.input.update(cx, |input, cx| {
                input.set_value("coding edited while busy", window, cx)
            });
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            assert_eq!(app.store.ui.last_work_mode, WorkMode::Coding);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.selected_workspace_path(), Some(root.clone()));
            assert_eq!(
                app.input.read(cx).value().as_ref(),
                "coding edited while busy"
            );
            assert_eq!(app.drafts[&design_session], "design draft");

            app.design_ui.busy = false;
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.selected_session, Some(design_session));
            assert_eq!(app.input.read(cx).value().as_ref(), "design draft");
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(
                app.input.read(cx).value().as_ref(),
                "coding edited while busy"
            );
            assert!(app.design_ui.preview.is_none());
            assert!(app.session_control.runs.is_empty());
            app.persistence.flush();
        })
    });
}

#[gpui_kit::test]
fn removing_an_earlier_workspace_restores_modes_by_path(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-workspace-shift");
    let coding_root = root.join("other");
    let design_root = root.join("design");
    std::fs::create_dir_all(&coding_root).unwrap();
    std::fs::create_dir_all(&design_root).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            // After removing index zero, the old Coding index remains valid but
            // points at Design's directory. An index-only restoration is unsafe.
            let mut workspace = app.store.workspaces[0].clone();
            workspace.path = design_root.clone();
            workspace.sessions.clear();
            app.store.workspaces.push(workspace);
            app.switch(1, Some(2), window, cx);
            app.input.update(cx, |input, cx| {
                input.set_value("other coding draft", window, cx)
            });
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(
                &design_root,
                "Sample".into(),
                "Goal".into(),
                vec![],
                window,
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let design_session = app.selected_session.unwrap();
            app.input
                .update(cx, |input, cx| input.set_value("design draft", window, cx));

            app.remove_workspace(0, cx);
            assert_eq!(app.store.workspaces.len(), 2);
            assert_eq!(app.store.workspaces[1].path, design_root);
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            assert_eq!(app.selected_session, Some(2));
            assert_eq!(app.selected_workspace_path(), Some(coding_root.clone()));
            assert_eq!(app.input.read(cx).value().as_ref(), "other coding draft");
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.selected_session, Some(design_session));
            assert_eq!(app.selected_workspace_path(), Some(design_root.clone()));
            assert_eq!(app.input.read(cx).value().as_ref(), "design draft");
            assert!(app.session_control.runs.is_empty());
            app.persistence.flush();
        })
    });
}

#[gpui_kit::test]
fn failed_design_creation_preserves_edited_draft_as_unbound_coding(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-create-edited-failure");
    let other_root = root.join("other");
    std::fs::create_dir_all(&other_root).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.input
                .update(cx, |input, cx| input.set_value("coding draft", window, cx));
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Original".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let original_session = app.selected_session.unwrap();
            let previous = app.store.design.clone();
            app.input.update(cx, |input, cx| {
                input.set_value("original design draft", window, cx)
            });
            let original_project_count = previous.projects.len();
            app.persistence = crate::persistence::Persistence::with_writer(move |store| {
                if store.design.projects.len() > original_project_count {
                    Err("disk full".into())
                } else {
                    Ok(())
                }
            });
            app.create_design(
                &other_root,
                "Unconfirmed".into(),
                "New goal".into(),
                vec![],
                window,
                cx,
            )
            .unwrap();
            let created_session = app.selected_session.unwrap();
            let created_task = app.design_project().unwrap().task_id;
            assert_ne!(created_session, original_session);
            assert!(app.composer_save_pending());
            // Edit before the UI consumes the failed receipt, even if the
            // persistence thread has already finished writing.
            app.input.update(cx, |input, cx| {
                input.set_value("new design edited before failure", window, cx)
            });
            app.persistence.flush();
            app.poll_design(window, cx);

            assert_eq!(app.store.design, previous);
            assert_eq!(app.design_ui.error.as_deref(), Some("disk full"));
            assert!(!app.composer_save_pending());
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            assert_eq!(app.selected_session, Some(created_session));
            assert_eq!(app.selected_workspace_path(), Some(other_root.clone()));
            assert!(app.session(created_session).is_some());
            assert_eq!(
                app.input.read(cx).value().as_ref(),
                "new design edited before failure"
            );
            assert_eq!(
                app.drafts[&created_session],
                "new design edited before failure"
            );
            assert_eq!(app.drafts[&original_session], "original design draft");
            assert_eq!(app.drafts[&1], "coding draft");
            assert!(app.store.workflow.tasks.iter().any(|task| {
                task.id == created_task
                    && task.workspace == other_root
                    && task.sessions.contains(&created_session)
            }));
            assert!(app.store.design.projects.iter().all(|project| {
                project.design_session != Some(created_session)
                    && project.binding_for_session(created_session).is_none()
            }));

            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.selected_session, Some(original_session));
            assert_eq!(app.selected_workspace_path(), Some(root.clone()));
            assert_eq!(app.input.read(cx).value().as_ref(), "original design draft");
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.selected_session, Some(created_session));
            assert_eq!(app.selected_workspace_path(), Some(other_root.clone()));
            assert_eq!(
                app.input.read(cx).value().as_ref(),
                "new design edited before failure"
            );
            assert!(app.session_control.runs.is_empty());
            app.persistence.flush();
        })
    });
}

#[gpui_kit::test]
fn failed_untouched_design_creation_restores_original_context(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-create-untouched-failure");
    let other_root = root.join("other");
    std::fs::create_dir_all(&other_root).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.input
                .update(cx, |input, cx| input.set_value("coding draft", window, cx));
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Original".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let original_session = app.selected_session.unwrap();
            let previous = app.store.design.clone();
            let previous_tasks = serde_json::to_value(&app.store.workflow.tasks).unwrap();
            app.input.update(cx, |input, cx| {
                input.set_value("original design draft", window, cx)
            });
            let original_project_count = previous.projects.len();
            app.persistence = crate::persistence::Persistence::with_writer(move |store| {
                if store.design.projects.len() > original_project_count {
                    Err("disk full".into())
                } else {
                    Ok(())
                }
            });
            app.create_design(
                &other_root,
                "Unconfirmed".into(),
                "New goal".into(),
                vec![],
                window,
                cx,
            )
            .unwrap();
            let created_session = app.selected_session.unwrap();
            assert!(app.composer_save_pending());
            app.persistence.flush();
            app.poll_design(window, cx);

            assert_eq!(app.store.design, previous);
            assert_eq!(
                serde_json::to_value(&app.store.workflow.tasks).unwrap(),
                previous_tasks
            );
            assert_eq!(app.design_ui.error.as_deref(), Some("disk full"));
            assert!(!app.composer_save_pending());
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.selected_session, Some(original_session));
            assert_eq!(app.selected_workspace_path(), Some(root.clone()));
            assert_eq!(app.input.read(cx).value().as_ref(), "original design draft");
            assert!(app.session(created_session).is_none());
            assert!(!app.drafts.contains_key(&created_session));
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "coding draft");
            assert!(app.session_control.runs.is_empty());
            app.persistence.flush();
        })
    });
}

#[gpui_kit::test]
fn verified_handoff_creates_a_durable_separate_draft_and_restores_it(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-handoff");
    let (project_id, revision_id, design_session) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(
                &root,
                "Checkout".into(),
                "A keyboard usable checkout".into(),
                vec![],
                window,
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let project = app.design_project().unwrap().clone();
            let source = root.join("artwork");
            std::fs::create_dir_all(&source).unwrap();
            std::fs::write(source.join("index.html"), "<button>Pay</button>").unwrap();
            let task = app
                .store
                .workflow
                .tasks
                .iter()
                .find(|t| t.id == project.task_id)
                .unwrap();
            let revision = crate::design::capture_revision(
                &source,
                std::path::Path::new("index.html"),
                &root.join("snapshots"),
                task,
            )
            .unwrap();
            app.store
                .design
                .add_revision(project.id, revision.clone())
                .unwrap();
            let project = app.design_project().unwrap().clone();
            app.prepare_design_handoff(project.clone(), revision.clone(), window, cx);
            (project.id, revision.id, project.design_session.unwrap())
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            let coding_session = app.selected_session.unwrap();
            assert_ne!(coding_session, design_session);
            assert_eq!(
                app.store
                    .design
                    .project(project_id)
                    .unwrap()
                    .binding_for_session(coding_session)
                    .unwrap()
                    .revision_id,
                revision_id
            );
            assert!(app.input.read(cx).value().contains(&revision_id));
            assert_eq!(app.selected_workspace_path().as_ref(), Some(&root));
            let first_char = app
                .input
                .read(cx)
                .value()
                .chars()
                .next()
                .unwrap()
                .len_utf8();
            app.input
                .update(cx, |input, cx| input.set_selected_range(0..first_char, cx));
            app.set_work_mode(WorkMode::Home, window, cx);
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.selected_session, Some(coding_session));
            assert_eq!(app.input.read(cx).selected_range(), 0..first_char);
            assert!(app.input.read(cx).value().contains(&revision_id));
            assert!(app.session_control.runs.is_empty());
            app.drafts.remove(&coding_session);
            app.restore_design_drafts(window, cx);
            assert!(app.drafts[&coding_session].contains(&revision_id));
            // Edited/recovered empty drafts are intentional and must not be replaced.
            app.drafts.insert(coding_session, String::new());
            app.restore_design_drafts(window, cx);
            assert!(app.drafts[&coding_session].is_empty());
        })
    });
}

// Exercise the production entry point with a schema-1 recovery file. In particular,
// the recovery reader must pass the original ID through even when it no longer exists.
#[gpui_kit::test]
fn coding_startup_uses_the_snapshot_target_or_leaves_the_home_unbound(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "mode-startup-coding");
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    // Match Store::load even when Windows TEMP uses an 8.3 short path.
    let other = other.canonicalize().unwrap();
    let snapshot = crate::store::Store::path().with_file_name("draft-recovery.json");
    std::fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
    cx.update(|window, cx| {
        let mut store = app.read(cx).store.clone();
        store.ui.remember_work_mode = true;
        store.ui.last_work_mode = WorkMode::Coding;
        store.ui.last_coding_target = None;
        store.ui.recent_sessions.clear();
        let missing = root.join("unregistered");
        for (path, session, reason) in [
            (None, None, Some("design.startup_target_missing")),
            (Some(&missing), Some(1), Some("design.workspace_missing")),
            (Some(&other), Some(1), Some("design.session_unavailable")),
            (Some(&other), Some(99), Some("design.session_unavailable")),
            (Some(&other), Some(2), None),
            (Some(&other), None, None),
        ] {
            if let Some(path) = path {
                let data = serde_json::json!({
                    "schema": 1, "workspace": path, "session": session,
                    "drafts": {"2": "saved session draft"},
                    "workspace_drafts": [[path, "saved workspace draft"]],
                    "attachments": [], "commits": []
                });
                std::fs::write(&snapshot, data.to_string()).unwrap();
            }
            // Store::load normalizes workspace paths, unlike the queue fixture.
            let mut loaded = store.clone();
            for w in &mut loaded.workspaces {
                w.path = w.path.canonicalize().unwrap();
            }
            let restored =
                cx.new(|cx| ConduitApp::with_store(window, cx, Ok(loaded), false, false));
            let restored = restored.read(cx);
            assert_eq!(restored.design_ui.home_reason, reason);
            assert!(restored.design_ui.preview.is_none());
            assert!(restored.session_control.runs.is_empty());
            assert_eq!(restored.store.workspaces.len(), 2);
            if reason.is_some() {
                assert_eq!(restored.design_ui.mode, WorkMode::Home);
                assert_eq!(
                    (restored.selected_workspace, restored.selected_session),
                    (None, None)
                );
            } else {
                assert_eq!(restored.design_ui.mode, WorkMode::Coding);
                assert_eq!(restored.selected_workspace, Some(1));
                assert_eq!(restored.selected_session, session);
                assert_eq!(
                    restored.input.read(cx).value().as_ref(),
                    if session.is_some() {
                        "saved session draft"
                    } else {
                        "saved workspace draft"
                    }
                );
            }
        }
    });
}

#[gpui_kit::test]
fn design_startup_and_explicit_entry_validate_before_switching(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "mode-startup-design");
    cx.update(|window, cx| {
        let (mut store, id, session) = app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Design".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            (
                app.store.clone(),
                app.design_project().unwrap().id,
                app.selected_session.unwrap(),
            )
        });
        store.ui.remember_work_mode = true;
        store.ui.last_work_mode = WorkMode::Design;
        let restored =
            cx.new(|cx| ConduitApp::with_store(window, cx, Ok(store.clone()), false, false));
        restored.update(cx, |app, cx| {
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.selected_session, Some(session));
            assert!(app.design_ui.preview.is_none());
            // A directory present in the manifest was replaced with a file.
            let path = root.join("offline.cmd");
            assert!(path.is_file());
            app.store.workspaces[1].path = path.clone();
            assert!(!app.enter_coding_target(&path, Some(2), window, cx));
            assert_eq!(
                app.design_ui.home_reason,
                Some("design.directory_unavailable")
            );
            assert_eq!((app.selected_workspace, app.selected_session), (None, None));
            assert!(app.enter_coding_target(&root, Some(1), window, cx));
            assert!(app.design_ui.home_reason.is_none());
            assert!(app.select_design_project(id, window, cx));
            assert_eq!(app.selected_session, Some(session));
            app.store.design.project_mut(id).unwrap().design_session = Some(2);
            assert!(!app.select_design_project(id, window, cx));
            assert_eq!(
                app.design_ui.home_reason,
                Some("design.session_unavailable")
            );
            assert_eq!(app.design_ui.mode, WorkMode::Home);
            assert_eq!((app.selected_workspace, app.selected_session), (None, None));
            assert!(app.design_ui.preview.is_none());
        });
        // A stale selection is a recoverable bookmark, even with other valid projects.
        store.design.selected_project = Some(id + 1);
        assert!(store.design.validate().is_ok());
        let restored = cx.new(|cx| ConduitApp::with_store(window, cx, Ok(store), false, false));
        restored.update(cx, |app, cx| {
            assert_eq!(app.design_ui.mode, WorkMode::Home);
            assert_eq!(app.design_ui.home_reason, Some("design.project_missing"));
            assert_eq!((app.selected_workspace, app.selected_session), (None, None));
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert!(app.design_ui.home_reason.is_none());
            assert!(app.store.design.selected_project.is_none());
            assert_eq!((app.selected_workspace, app.selected_session), (None, None));
            assert_eq!(app.store.design.projects.len(), 1);
            assert!(app.design_ui.preview.is_none());
        });
    });
}

#[gpui_kit::test]
fn failed_coding_reentry_forgets_only_the_unavailable_target(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "mode-retry-coding");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.input.update(cx, |input, cx| {
                input.set_value("recoverable draft", window, cx)
            });
            app.set_work_mode(WorkMode::Home, window, cx);
            app.session_mut(1).unwrap().archived = true;
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Home);
            assert_eq!(
                app.design_ui.home_reason,
                Some("design.session_unavailable")
            );
            assert!(app.design_ui.coding_context.is_none());
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            assert!(app.design_ui.home_reason.is_none());
            assert_eq!((app.selected_workspace, app.selected_session), (None, None));
            assert!(app.session(1).unwrap().archived);
            assert_eq!(app.drafts[&1], "recoverable draft");
            app.session_mut(1).unwrap().archived = false;
            assert!(app.enter_coding_target(&root, Some(1), window, cx));
            assert_eq!(app.input.read(cx).value().as_ref(), "recoverable draft");
        })
    });
}

#[gpui_kit::test]
fn coding_bookmark_survives_restart_without_exit_snapshot(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "durable-coding-bookmark");
    std::fs::create_dir_all(root.join("other")).unwrap();
    cx.update(|window, cx| {
        for session in [Some(2), None] {
            let saved = app.update(cx, |app, cx| {
                app.store.ui.remember_work_mode = true;
                app.switch(1, session, window, cx);
                assert!(app.dirty || app.persistence.busy());
                app.persist();
                app.persistence.flush();
                crate::store::Store::load().unwrap()
            });
            assert_eq!(
                saved.ui.last_coding_target.as_ref().unwrap().session,
                session
            );
            assert!(
                !crate::store::Store::path()
                    .with_file_name("draft-recovery.json")
                    .exists()
            );
            // Reorder the manifest: the bookmark must use a path, not an index.
            let mut saved = saved;
            saved.workspaces.reverse();
            for _ in 0..2 {
                let restored = cx
                    .new(|cx| ConduitApp::with_store(window, cx, Ok(saved.clone()), false, false));
                let restored = restored.read(cx);
                assert_eq!(restored.design_ui.home_reason, None);
                assert_eq!(restored.design_ui.mode, WorkMode::Coding);
                assert_eq!(restored.selected_workspace, Some(0));
                assert_eq!(restored.selected_session, session);
                assert!(restored.session_control.runs.is_empty());
                saved = restored.store.clone();
            }
        }
    });
}

#[gpui_kit::test]
fn coding_startup_migrates_recent_session_and_honors_saved_target(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "legacy-coding-bookmark");
    std::fs::create_dir_all(root.join("other")).unwrap();
    cx.update(|window, cx| {
        let mut store = app.read(cx).store.clone();
        store.ui.remember_work_mode = true;
        store.ui.last_work_mode = WorkMode::Coding;
        store.ui.last_coding_target = None;
        store.ui.recent_sessions = vec![2, 1];
        let restored =
            cx.new(|cx| ConduitApp::with_store(window, cx, Ok(store.clone()), false, false));
        assert_eq!(restored.read(cx).selected_session, Some(2));
        assert_eq!(
            restored
                .read(cx)
                .store
                .ui
                .last_coding_target
                .as_ref()
                .unwrap()
                .session,
            Some(2)
        );
        store.ui.last_coding_target = Some(super::NavigationTarget {
            workspace: root.clone(),
            session: Some(1),
        });
        let restored =
            cx.new(|cx| ConduitApp::with_store(window, cx, Ok(store.clone()), false, false));
        restored.update(cx, |app, cx| {
            app.finish_mode_startup(
                false,
                Some(super::NavigationTarget {
                    workspace: root.join("other"),
                    session: Some(2),
                }),
                window,
                cx,
            );
            assert_eq!(app.selected_session, Some(1));
        });
        // An invalid bookmark must not silently redirect to recent history.
        store.ui.last_coding_target.as_mut().unwrap().session = Some(99);
        let restored =
            cx.new(|cx| ConduitApp::with_store(window, cx, Ok(store.clone()), false, false));
        assert_eq!(
            restored.read(cx).design_ui.home_reason,
            Some("design.session_unavailable")
        );
        store.ui.remember_work_mode = false;
        let restored = cx.new(|cx| ConduitApp::with_store(window, cx, Ok(store), false, false));
        assert_eq!(restored.read(cx).design_ui.mode, WorkMode::Home);
        assert_eq!(restored.read(cx).selected_workspace, None);
    });
}
