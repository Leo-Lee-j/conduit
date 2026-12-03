use crate::app::design_mode::WorkMode;
use gpui_kit::TestAppContext;
use std::path::Path;

#[gpui_kit::test]
fn managed_design_links_and_engine_references_use_their_respective_directories(
    cx: &mut TestAppContext,
) {
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "managed-design-links");
    std::fs::write(root.join("index.html"), "original code workspace").unwrap();
    let (session, working) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Prototype".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let session = app.selected_session.unwrap();
            let working = app
                .design_execution_directory(Some(session), &root)
                .unwrap();
            std::fs::write(working.join("index.html"), "generated prototype").unwrap();
            let reference = crate::file_ref::FileReference {
                path: root.join("index.html"),
                mention: "index.html".into(),
            };
            let prompt = crate::file_ref::compose_prompt("Use this as reference", &[reference]);
            let sent = app.design_turn_prompt(session, &root, &Default::default(), prompt.clone());
            assert!(sent.contains(
                &crate::file_ref::display_path(&root.join("index.html")).replace('\\', "/")
            ));
            assert!(prompt.contains("- index.html"));
            assert_eq!(
                app.command_context_for(0, Some(session), crate::app::Provider::Claude)
                    .unwrap()
                    .workspace
                    .canonicalize()
                    .unwrap(),
                working
            );
            app.open_chat_link(session, "index.html#L1", window, cx);
            (session, working)
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let key = app.current_file_key().unwrap();
            assert_eq!(key.workspace.canonicalize().unwrap(), working);
            assert_eq!(
                std::fs::read_to_string(key.workspace.join(key.relative)).unwrap(),
                "generated prototype"
            );
            app.open_chat_file(session, "index.html", window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let app = app.read(cx);
        let key = app.current_file_key().unwrap();
        assert_eq!(
            std::fs::read_to_string(key.workspace.join(key.relative)).unwrap(),
            "original code workspace"
        );
    });
}

#[gpui_kit::test]
fn managed_design_migration_waits_for_old_runs_and_rolls_back_on_save_failure(
    cx: &mut TestAppContext,
) {
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "managed-design-migration-failure");
    std::fs::write(root.join("legacy.html"), "legacy artwork").unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Prototype".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let project_id = app.design_project().unwrap().id;
            let project = app.store.design.project_mut(project_id).unwrap();
            project.storage = None;
            project.replace_artboard(&root.join("legacy.html")).unwrap();
            app.design_ui.close_preview();
            let session = app.selected_session.unwrap();
            let sender = crate::app::queue::tests::running(app, session);
            app.poll_design(window, cx);
            assert!(!app.design_ui.busy);
            assert!(app.design_project().unwrap().storage.is_none());
            assert!(!app.session_control.runs[&session].runtime.is_cancelled());
            app.session_control.runs.clear();
            drop(sender);
            app.persistence =
                crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
            app.poll_design(window, cx);
            assert!(app.design_ui.busy);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert!(app.design_project().unwrap().storage.is_none());
            assert_eq!(
                app.design_project().unwrap().source_root.as_ref(),
                Some(&root)
            );
            assert_eq!(app.design_ui.error.as_deref(), Some("disk full"));
            app.poll_design(window, cx);
            assert!(!app.design_ui.busy);
            assert!(
                app.design_execution_directory(app.selected_session, &root)
                    .is_err()
            );
            assert_eq!(
                std::fs::read_to_string(root.join("legacy.html")).unwrap(),
                "legacy artwork"
            );
        })
    });
}

#[gpui_kit::test]
fn managed_design_sessions_share_output_but_coding_keeps_the_original_workspace(
    cx: &mut TestAppContext,
) {
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "managed-design-cwd");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Prototype".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let first = app.selected_session.unwrap();
            let directory = app.design_execution_directory(Some(first), &root).unwrap();
            assert!(directory.is_dir());
            assert!(!directory.starts_with(root.canonicalize().unwrap()));
            assert_eq!(
                app.design_execution_directory(Some(1), &root).unwrap(),
                root
            );
            assert!(
                app.design_execution_directory(Some(first), Path::new("C:/wrong-workspace"))
                    .is_err()
            );
            let draft = app.input.read(cx).value().to_string();
            assert!(draft.contains("working"));
            app.new_design_conversation(0, window, cx);
            app.persistence.flush();
            app.poll_design(window, cx);
            let second = app.selected_session.unwrap();
            assert_ne!(first, second);
            assert_eq!(
                app.design_execution_directory(Some(second), &root).unwrap(),
                directory
            );
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.selected_workspace_path(), Some(root.clone()));
            assert_eq!(
                app.design_execution_directory(Some(first), &root).unwrap(),
                directory
            );
        })
    });
}

#[gpui_kit::test]
fn managed_design_output_appears_and_legacy_migration_preserves_the_original(
    cx: &mut TestAppContext,
) {
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "managed-design-discovery");
    let directory = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Prototype".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            app.design_execution_directory(app.selected_session, &root)
                .unwrap()
        })
    });
    cx.run_until_parked();
    std::fs::write(directory.join("index.html"), "<html>generated</html>").unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.design_ui.discovery_at = None;
            app.poll_design(window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            let project = app.design_project().unwrap();
            assert_eq!(project.source_root.as_ref(), Some(&directory));
            assert_eq!(project.entry.as_deref(), Some(Path::new("index.html")));
            assert!(!root.join("index.html").exists());
            let id = project.id;
            let external = root.join("legacy");
            std::fs::create_dir_all(&external).unwrap();
            std::fs::write(external.join("old.html"), "original").unwrap();
            let project = app.store.design.project_mut(id).unwrap();
            project.storage = None;
            project
                .replace_artboard(&external.join("old.html"))
                .unwrap();
            app.design_ui.close_preview();
            assert!(
                app.design_execution_directory(app.selected_session, &root)
                    .is_err()
            );
            app.poll_design(window, cx);
            assert!(app.design_ui.busy);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            let project = app.design_project().unwrap();
            assert!(project.storage.is_some());
            assert!(
                project
                    .source_root
                    .as_ref()
                    .unwrap()
                    .starts_with(&directory)
            );
            assert_eq!(
                std::fs::read_to_string(root.join("legacy/old.html")).unwrap(),
                "original"
            );
        })
    });
}
