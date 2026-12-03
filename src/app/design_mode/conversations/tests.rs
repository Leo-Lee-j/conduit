use super::WorkMode;
use gpui_kit::TestAppContext;

#[gpui_kit::test]
fn generic_new_chat_preserves_design_project_and_routes_older_activity(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-conversation-history");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Checkout".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let project = app.store.design.selected_project.unwrap();
            let source = root.join("checkout-design");
            let p = app.store.design.project_mut(project).unwrap();
            p.source_root = Some(source.clone());
            p.entry = Some("checkout.html".into());
            let first = app.selected_session.unwrap();
            app.input
                .update(cx, |input, cx| input.set_value("first draft", window, cx));

            // The composer '+' and /new dispatch here. Reproduce through
            // that shared entry point instead of calling the Design helper.
            app.new_composer_session(window, cx);
            let second = app.selected_session.unwrap();
            assert_ne!(second, first);
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.store.design.selected_project, Some(project));
            assert_eq!(
                app.design_project()
                    .unwrap()
                    .conversations()
                    .collect::<Vec<_>>(),
                [second, first]
            );
            let fresh = app.session(second).unwrap();
            assert!(fresh.native_id.is_none() && fresh.messages.is_empty());
            let draft = app.input.read(cx).value().to_string();
            for expected in [
                super::label("design.design_prompt"),
                "Checkout",
                "Goal",
                &source.display().to_string(),
                "checkout.html",
                super::label("design.output_prompt"),
            ] {
                assert!(
                    draft.contains(expected),
                    "Missing project context: {expected}"
                );
            }
            assert_eq!(app.drafts[&second], draft);
            assert!(!draft.contains("first draft"));
            assert!(app.session_control.runs.is_empty());
            app.persistence.flush();
            app.poll_design(window, cx);
            app.input
                .update(cx, |input, cx| input.set_value("second draft", window, cx));

            app.set_work_mode(WorkMode::Home, window, cx);
            assert!(app.open_activity_session(first, window, cx));
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.selected_session, Some(first));
            assert_eq!(app.input.read(cx).value().as_ref(), "first draft");
            assert_eq!(app.design_project().unwrap().design_session, Some(first));
            assert_eq!(app.drafts[&second], "second draft");
            app.set_work_mode(WorkMode::Coding, window, cx);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.recent_coding_session(&root), Some(1));
            assert!(!app.session_in_mode_history(first) && !app.session_in_mode_history(second));
            // A newer Design model cannot seed the next Coding conversation.
            app.session_mut(first).unwrap().provider = crate::app::Provider::Codex;
            app.session_mut(first).unwrap().created_at = u64::MAX / 2;
            app.new_composer_session(window, cx);
            let coding = app.selected_session.unwrap();
            assert_eq!(
                app.session(coding).unwrap().provider,
                app.session(1).unwrap().provider
            );
            assert!(app.store.design.conversation_owner(coding).is_none());
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.selected_session, Some(first));
            app.switch(0, Some(second), window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.input.read(cx).value().as_ref(), "second draft");
            app.persistence.flush();
        })
    });
}

#[gpui_kit::test]
fn failed_save_distinguishes_untouched_context_from_a_user_edit(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-conversation-rollback");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(&root, "Checkout".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let first = app.selected_session.unwrap();
            let project = app.design_project().unwrap().id;
            let previous = app.store.design.clone();
            app.input
                .update(cx, |i, cx| i.set_value("previous draft", window, cx));
            app.persistence = crate::persistence::Persistence::with_writer(move |store| {
                if store
                    .design
                    .project(project)
                    .unwrap()
                    .conversations()
                    .count()
                    > 1
                {
                    Err("disk full".into())
                } else {
                    Ok(())
                }
            });
            app.new_composer_session(window, cx);
            let untouched = app.selected_session.unwrap();
            assert!(app.input.read(cx).value().contains("Goal"));
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(app.design_ui.error.as_deref(), Some("disk full"));
            assert_eq!(app.store.design, previous);
            assert!(app.session(untouched).is_none());
            assert!(!app.drafts.contains_key(&untouched));
            assert_eq!(app.selected_session, Some(first));
            assert_eq!(app.input.read(cx).value().as_ref(), "previous draft");

            app.new_composer_session(window, cx);
            let edited = app.selected_session.unwrap();
            app.input
                .update(cx, |i, cx| i.set_value("edited before save", window, cx));
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(app.design_ui.error.as_deref(), Some("disk full"));
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(app.design_project().unwrap().design_session, Some(edited));
            assert_eq!(
                app.store.design.conversation_owner(first).unwrap().id,
                project
            );
            assert_eq!(app.drafts[&edited], "edited before save");
            assert!(app.session_control.runs.is_empty());
            app.persistence.flush();
        })
    });
}
