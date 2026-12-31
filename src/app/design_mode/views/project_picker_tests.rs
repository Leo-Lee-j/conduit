use super::ProjectPicker;
use crate::app::{
    ConduitApp,
    design_mode::{WorkMode, label},
};
use crate::domain::Workspace;
use gpui_kit::{
    AppContext as _, Context, Modifiers, TestAppContext, VisualTestContext, Window,
    component::WindowExt as _, px, size,
};
use std::path::Path;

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

fn seed(
    app: &mut ConduitApp,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<ConduitApp>,
) -> (u64, u64) {
    app.create_design(path, "Same name".into(), "Goal".into(), vec![], window, cx)
        .unwrap();
    app.persistence.flush();
    app.poll_design(window, cx);
    (
        app.store.design.selected_project.unwrap(),
        app.selected_session.unwrap(),
    )
}

#[gpui_kit::test]
fn workbench_title_actions_remain_usable_across_design_modes(cx: &mut TestAppContext) {
    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "workbench-title-actions");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let (id, _) = seed(app, &root, window, cx);
            app.store.design.project_mut(id).unwrap().title = "Long project name ".repeat(12);
        });
    });
    for width in [850., 1400.] {
        cx.simulate_resize(size(px(width), px(900.)));
        draw(cx);
        for (selector, mode) in [
            ("mode-home", WorkMode::Home),
            ("mode-design", WorkMode::Design),
            ("mode-coding", WorkMode::Coding),
            ("mode-design", WorkMode::Design),
        ] {
            let target = cx.debug_bounds(selector).unwrap();
            cx.simulate_click(target.center(), Modifiers::default());
            draw(cx);
            cx.update(|_, cx| assert_eq!(app.read(cx).design_ui.mode, mode));
            // Even a long project name must leave the mode and action buttons reachable.
            let mut previous = cx.debug_bounds("title-bar-brand").unwrap();
            for id in [
                "mode-home",
                "mode-design",
                "mode-coding",
                "title-update",
                "title-theme-toggle",
                "title-settings",
                "title-about",
            ] {
                let bounds = cx
                    .debug_bounds(id)
                    .unwrap_or_else(|| panic!("missing {id}"));
                assert!(bounds.left() >= previous.right(), "overlapping {id}");
                assert!(bounds.right() < px(width), "offscreen {id}");
                assert_eq!(bounds.size, size(px(36.), px(28.)), "{id}");
                previous = bounds;
            }
            cx.update(|window, _| {
                for (id, title) in [
                    ("mode-home", label("design.home")),
                    ("mode-design", "Design"),
                    ("mode-coding", "Coding"),
                ] {
                    let button =
                        gpui_kit::base::test_support::find(window, &[], &id.into()).unwrap();
                    assert_eq!(button.label(), Some(title), "{id}");
                }
            });
            let was_dark = cx.update(|_, cx| gpui_kit::component::Theme::global(cx).is_dark());
            let target = cx.debug_bounds("title-theme-toggle").unwrap();
            cx.simulate_click(target.center(), Modifiers::default());
            draw(cx);
            cx.update(|_, cx| {
                assert_ne!(gpui_kit::component::Theme::global(cx).is_dark(), was_dark)
            });
            let target = cx.debug_bounds("title-about").unwrap();
            cx.simulate_click(target.center(), Modifiers::default());
            cx.update(|window, cx| {
                assert!(window.has_active_dialog(cx));
                window.close_dialog(cx);
            });
            draw(cx);
        }
    }
}

fn session_count(app: &ConduitApp) -> usize {
    app.store.workspaces.iter().map(|w| w.sessions.len()).sum()
}

#[gpui_kit::test]
fn design_new_project_is_reachable_from_the_chat_header_and_preserves_existing_drafts(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-chat-header-new");
    let original = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let original = seed(app, &root, window, cx);
            app.input.update(cx, |input, cx| {
                input.set_value("keep original draft", window, cx)
            });
            original
        })
    });
    for (width, height) in [(866., 500.), (1400., 900.)] {
        cx.simulate_resize(size(px(width), px(height)));
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let panel = cx.debug_bounds("design-chat-panel").unwrap();
        let button = cx.debug_bounds("design-new-project").unwrap();
        assert!(panel.contains(&button.origin));
        assert!(panel.contains(&button.bottom_right()));
        click(cx, "design-new-project");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let create = cx.debug_bounds("design-create").unwrap();
        assert!(create.top() >= px(0.) && create.bottom() <= px(height));
        cx.update(|window, cx| {
            let create =
                gpui_kit::base::test_support::find(window, &[], &"design-create".into()).unwrap();
            assert_eq!(create.disabled(), Some(true));
            assert!(window.has_active_dialog(cx));
            assert_eq!(app.read(cx).selected_session, Some(original.1));
            window.close_dialog(cx);
        });
    }
    click(cx, "design-new-project");
    click(cx, "design-new-title");
    cx.simulate_input("Second design");
    click(cx, "design-new-goal");
    cx.simulate_input("Second goal");
    click(cx, "design-create");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert!(!window.has_active_dialog(cx));
            let project = app.design_project().unwrap();
            assert_ne!(project.id, original.0);
            assert_eq!(project.title, "Second design");
            assert_eq!(project.workspace, root);
            assert_eq!(app.drafts[&original.1], "keep original draft");
        })
    });
}

#[gpui_kit::test]
fn title_picker_opens_all_projects_by_id_and_preserves_drafts(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-picker-open");
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let ((first, first_session), (second, second_session), count) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let first = seed(app, &root, window, cx);
            app.input
                .update(cx, |input, cx| input.set_value("first draft", window, cx));
            let second = seed(app, &other, window, cx);
            app.input.update(cx, |input, cx| {
                input.set_value("second draft", window, cx);
                input.set_selected_range(1..5, cx);
            });
            (first, second, session_count(app))
        })
    });
    click(cx, "design-project-picker");
    cx.update(|window, cx| {
        assert!(window.has_active_dialog(cx));
        window.close_dialog(cx);
        let app = app.read(cx);
        assert_eq!(app.selected_session, Some(second_session));
        assert_eq!(app.store.design.selected_project, Some(second));
        assert_eq!(app.input.read(cx).selected_range(), 1..5);
    });
    click(cx, "design-project-picker");
    click(cx, format!("design-picker-project-{first}").leak());
    cx.update(|window, cx| {
        assert!(!window.has_active_dialog(cx));
        let app = app.read(cx);
        assert_eq!(app.store.design.selected_project, Some(first));
        assert_eq!(app.selected_session, Some(first_session));
        assert_eq!(app.selected_workspace_path(), Some(root));
        assert_eq!(app.input.read(cx).value().as_ref(), "first draft");
        assert_eq!(app.drafts[&second_session], "second draft");
        assert_eq!(session_count(app), count);
    });
}

#[gpui_kit::test]
fn picker_creates_only_on_confirm_in_the_pinned_workspace(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-picker-new");
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    cx.update(|window, cx| {
        let ((id, session), count) = app.update(cx, |app, cx| {
            app.store.workspaces.push(Workspace {
                path: empty.clone(),
                sessions: vec![],
            });
            let current = seed(app, &root, window, cx);
            app.input
                .update(cx, |input, cx| input.set_value("keep me", window, cx));
            (current, session_count(app))
        });
        let picker = cx.new(|_| ProjectPicker {
            host: app.clone(),
            form: None,
            error: None,
        });
        picker.update(cx, |picker, cx| {
            // Both an occupied workspace and an empty one offer creation without navigation.
            picker.new_in(&root, window, cx);
            assert_eq!(picker.form.as_ref().unwrap().read(cx).workspace, root);
            picker.new_in(&empty, window, cx);
            let form = picker.form.as_ref().unwrap().read(cx);
            let (title, goal, project_type) = (
                form.title.clone(),
                form.goal.clone(),
                form.project_type.clone(),
            );
            title.update(cx, |input, cx| input.set_value("New task", window, cx));
            goal.update(cx, |input, cx| input.set_value("New goal", window, cx));
            project_type.update(cx, |picker, _| {
                picker.selected =
                    crate::design::ProjectType::GameAssets(crate::design::GameAssets {
                        sprites: false,
                        sfx: false,
                        maps: true,
                    });
            });
        });
        app.update(cx, |app, _| {
            assert_eq!(session_count(app), count);
            assert_eq!(app.store.design.selected_project, Some(id));
            assert_eq!(app.selected_session, Some(session));
            app.store.workspaces.swap(1, 2);
            app.design_ui.busy = true;
        });
        picker
            .read(cx)
            .form
            .clone()
            .unwrap()
            .update(cx, |form, cx| form.create(window, cx));
        app.update(cx, |app, cx| {
            assert_eq!(session_count(app), count);
            assert_eq!(app.input.read(cx).value().as_ref(), "keep me");
            app.design_ui.busy = false;
        });
        picker
            .read(cx)
            .form
            .clone()
            .unwrap()
            .update(cx, |form, cx| form.create(window, cx));
        app.update(cx, |app, cx| {
            assert_eq!(session_count(app), count + 1);
            assert_eq!(app.design_project().unwrap().workspace, empty);
            assert_eq!(
                app.design_project().unwrap().project_type,
                crate::design::ProjectType::GameAssets(crate::design::GameAssets {
                    sprites: false,
                    sfx: false,
                    maps: true,
                })
            );
            assert!(app.input.read(cx).value().contains("gallery.html"));
            assert_eq!(app.selected_workspace_path().as_ref(), Some(&empty));
            assert_eq!(app.drafts[&session], "keep me");
            assert!(app.design_save_pending());
            app.open_project_picker(window, cx);
            assert!(!window.has_active_dialog(cx));
        });
        // A callback from before the confirmed save must not switch the editor.
        picker.update(cx, |picker, cx| picker.open_project(id, window, cx));
        app.update(cx, |app, cx| {
            assert_ne!(app.selected_session, Some(session));
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(app.design_project().unwrap().workspace, empty);
        });
    });
}

#[gpui_kit::test]
fn stale_picker_targets_keep_the_current_editor(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-picker-stale");
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    cx.update(|window, cx| {
        let (missing, current, count) = app.update(cx, |app, cx| {
            let (missing, _) = seed(app, &other, window, cx);
            let current = seed(app, &root, window, cx);
            app.input
                .update(cx, |input, cx| input.set_value("still here", window, cx));
            (missing, current, session_count(app))
        });
        let picker = cx.new(|_| ProjectPicker {
            host: app.clone(),
            form: None,
            error: None,
        });
        picker.update(cx, |picker, cx| picker.new_in(&other, window, cx));
        // Replacing a row at the same index must not redirect a captured path.
        app.update(cx, |app, _| {
            app.store.workspaces[1].path = root.join("replacement")
        });
        picker.update(cx, |picker, cx| {
            let form = picker.form.clone().unwrap();
            form.read(cx)
                .title
                .clone()
                .update(cx, |input, cx| input.set_value("New task", window, cx));
            form.update(cx, |form, cx| form.create(window, cx));
            assert_eq!(
                form.read(cx).error(),
                Some(label("design.workspace_missing"))
            );
            picker.open_project(missing, window, cx);
            assert_eq!(
                picker.error.as_deref(),
                Some(label("design.workspace_missing"))
            );
        });
        let app = app.read(cx);
        assert_eq!(app.design_ui.mode, WorkMode::Design);
        assert_eq!(app.store.design.selected_project, Some(current.0));
        assert_eq!(app.selected_session, Some(current.1));
        assert_eq!(app.input.read(cx).value().as_ref(), "still here");
        assert_eq!(session_count(app), count);
    });
}

#[gpui_kit::test]
fn unbound_workspace_draft_can_browse_then_resume_an_existing_design(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-picker-workspace-draft");
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let ((id, session), count) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let project = seed(app, &root, window, cx);
            app.store.design.selected_project = None;
            app.switch(1, None, window, cx);
            app.input.update(cx, |input, cx| {
                input.set_value("workspace draft", window, cx)
            });
            (project, session_count(app))
        })
    });
    click(cx, "design-project-picker");
    cx.update(|window, cx| {
        assert!(window.has_active_dialog(cx));
        let app = app.read(cx);
        assert_eq!(app.selected_session, None);
        assert_eq!(app.input.read(cx).value().as_ref(), "workspace draft");
        assert_eq!(session_count(app), count);
    });
    click(cx, format!("design-picker-project-{id}").leak());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.workspace_drafts[&other], "workspace draft");
        assert_eq!(app.selected_session, Some(session));
        assert_eq!(session_count(app), count);
    });
}
