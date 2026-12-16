use super::{WorkMode, conversations, external_entry};
use crate::design::{GameAssets, ProjectType};
use crate::{commands::RequestIntent, store::Store};
use gpui_kit::{
    KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, TestAppContext, VisualTestContext,
    component::WindowExt as _,
};

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_click(bounds.center(), Modifiers::default());
}

fn press_space(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let keystroke = Keystroke::parse("space").unwrap();
    cx.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    cx.simulate_event(KeyUpEvent { keystroke });
}

#[gpui_kit::test]
fn design_permission_button_opens_and_narrows_only_this_conversation(cx: &mut TestAppContext) {
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-media-permission");
    let id = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Prototype".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            app.selected_session.unwrap()
        })
    });
    click(cx, "permission-picker-trigger");
    click(cx, "media.write");
    cx.update(|_, cx| {
        app.update(cx, |app, _| {
            assert!(app.store.media.policy(id).read_only);
            assert!(!app.store.media.policy(id + 1).read_only);
            let prompt =
                app.design_turn_prompt(id, &root, &RequestIntent::Message, "Review".into());
            assert!(prompt.contains("Review only"));
            assert!(!prompt.contains("full working access"));
            app.persistence.flush();
        })
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn game_asset_dialog_capture_and_coding_handoff_keep_the_typed_baseline(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-game-assets");
    let options = GameAssets {
        sprites: true,
        sfx: false,
        maps: false,
    };
    let expected = ProjectType::GameAssets(options.clone());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Original".into(), "Keep".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
        })
    });
    click(cx, "design-new-project");
    click(cx, "design-type-game-assets");
    click(cx, "design-assets-maps");
    click(cx, "design-assets-sfx");
    // Styled checkboxes preserve the previous focus on pointer activation.
    // Reach this checkbox through the dialog's keyboard focus order instead.
    let mut focused = false;
    for _ in 0..20 {
        focused = cx.update(|window, cx| {
            window.focus_next(cx);
            let _ = window.draw(cx);
            gpui_kit::base::test_support::find(window, &[], &"design-assets-sfx".into())
                .unwrap()
                .focused()
                == Some(true)
        });
        if focused {
            break;
        }
    }
    assert!(focused, "sound effects checkbox must be keyboard reachable");
    press_space(cx);
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        assert_eq!(
            gpui_kit::base::test_support::find(window, &[], &"design-assets-sfx".into())
                .unwrap()
                .checked(),
            Some(true)
        );
    });
    press_space(cx);
    // The final category cannot be unchecked.
    click(cx, "design-assets-sprites");
    // Selecting the same type or going through Web must retain the custom options.
    click(cx, "design-type-game-assets");
    click(cx, "design-type-web");
    click(cx, "design-type-game-assets");
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        assert_eq!(
            gpui_kit::base::test_support::find(window, &[], &"design-type-game-assets".into())
                .unwrap()
                .checked(),
            Some(true)
        );
        for (id, checked) in [
            ("design-assets-sprites", true),
            ("design-assets-sfx", false),
            ("design-assets-maps", false),
        ] {
            assert_eq!(
                gpui_kit::base::test_support::find(window, &[], &id.into())
                    .unwrap()
                    .checked(),
                Some(checked)
            );
        }
    });
    click(cx, "design-new-title");
    cx.simulate_input("Potion assets");
    click(cx, "design-new-goal");
    cx.simulate_input("A small red potion");
    click(cx, "design-create");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert!(!window.has_active_dialog(cx));
            let project = app.design_project().unwrap();
            assert_eq!(project.project_type, expected);
            assert!(app.input.read(cx).value().contains("gallery.html"));
            assert!(app.input.read(cx).value().contains(&conduit::i18n::format(
                "design.asset_scope_prompt",
                &[("categories", "sprites/".into())]
            )));
            assert!(!app.input.read(cx).value().contains("{categories}"));
            let context = app.design_turn_prompt(
                project.design_session.unwrap(),
                &root,
                &RequestIntent::Message,
                "Make a potion".into(),
            );
            assert!(context.contains("game-assets") && context.contains("gallery.html"));
            assert!(!context.contains("index.html"));
            let working = project
                .working_directory(Store::path().parent().unwrap())
                .unwrap();
            crate::design::test_assets::write(&working, &options);
            let id = project.id;
            app.store
                .design
                .project_mut(id)
                .unwrap()
                .replace_artboard(&working.join("gallery.html"))
                .unwrap();
            app.capture_design(window, cx);
            assert!(app.design_ui.busy);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            let project = app.design_project().unwrap().clone();
            let revision = project.viewed().unwrap().clone();
            assert_eq!(revision.format_version, 2);
            assert_eq!(revision.project_type.as_ref(), Some(&expected));
            let entry = external_entry::ExternalEntry::for_project(&project)
                .unwrap()
                .resolve()
                .unwrap();
            let image = image::open(entry.parent().unwrap().join("sprites/potion.png")).unwrap();
            assert_eq!((image.width(), image.height()), (16, 16));
            assert!(!entry.parent().unwrap().join("audio").exists());
            assert!(!entry.parent().unwrap().join("maps").exists());
            app.prepare_design_handoff(project, revision, window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Coding);
            let project = app.design_project().unwrap();
            assert_eq!(
                project.implementation.as_ref().unwrap().coding_session,
                app.selected_session.unwrap()
            );
            assert_eq!(
                project.adopted().unwrap().project_type.as_ref(),
                Some(&expected)
            );
            assert!(app.input.read(cx).value().contains("conflicting paths"));
            assert!(
                app.input
                    .read(cx)
                    .value()
                    .contains("confirmed game assets (sprites/)")
            );
            assert!(app.session_control.runs.is_empty());
            assert!(!root.join("assets").exists());
        })
    });
}

#[gpui_kit::test]
fn cancelling_type_options_preserves_the_project_and_a_fresh_dialog_uses_defaults(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-type-cancel");
    let before = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Original".into(), "Keep".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            app.input.update(cx, |input, cx| {
                input.set_value("Keep this draft", window, cx)
            });
            (app.store.design.clone(), app.selected_session)
        })
    });
    click(cx, "design-new-project");
    click(cx, "design-type-game-assets");
    click(cx, "design-assets-sprites");
    click(cx, "design-assets-maps");
    cx.update(|window, cx| window.close_dialog(cx));
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.store.design, before.0);
        assert_eq!(app.selected_session, before.1);
        assert_eq!(app.input.read(cx).value().as_ref(), "Keep this draft");
    });
    click(cx, "design-new-project");
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        assert_eq!(
            gpui_kit::base::test_support::find(window, &[], &"design-type-web".into())
                .unwrap()
                .checked(),
            Some(true)
        );
    });
    assert!(cx.debug_bounds("design-assets-sprites").is_none());
    click(cx, "design-type-game-assets");
    click(cx, "design-new-title");
    cx.simulate_input("All categories");
    click(cx, "design-create");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(
                app.design_project().unwrap().project_type,
                ProjectType::game_assets()
            );
            assert_eq!(app.drafts[&before.1.unwrap()], "Keep this draft");
        })
    });
}

#[gpui_kit::test]
fn unsupported_project_blocks_navigation_and_execution_without_losing_other_projects(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-unknown-type");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Future".into(), "Keep".into(), vec![], window, cx)
                .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            let id = app.design_project().unwrap().id;
            let session = app.selected_session.unwrap();
            let raw =
                serde_json::json!({"type": "future-type", "configuration": {"quality": "high"}});
            app.store.design.project_mut(id).unwrap().project_type =
                serde_json::from_value(raw.clone()).unwrap();
            assert!(app.design_mode_target(id).is_err());
            assert!(
                app.design_execution_directory(Some(session), &root)
                    .is_err()
            );
            assert!(
                external_entry::ExternalEntry::for_project(app.design_project().unwrap()).is_none()
            );
            assert!(
                conversations::context_draft(&app.store.workflow.tasks[0], app.design_project())
                    .is_err()
            );
            app.set_work_mode(WorkMode::Home, window, cx);
            app.set_work_mode(WorkMode::Design, window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Home);
            assert_eq!(app.design_ui.home_reason, Some("design.type_unavailable"));
            app.create_design(
                &root,
                "Available".into(),
                "Continue".into(),
                vec![],
                window,
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(app.design_ui.mode, WorkMode::Design);
            assert_eq!(
                app.design_project().unwrap().project_type,
                ProjectType::WebPrototype
            );
            assert_eq!(
                serde_json::to_value(&app.store.design.project(id).unwrap().project_type).unwrap(),
                raw
            );
            assert!(app.session_control.runs.is_empty());
        })
    });
}
