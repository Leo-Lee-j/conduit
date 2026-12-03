use super::{ConduitApp, WorkMode};
use gpui_kit::{
    Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, component::WindowExt as _,
    point, px, size, test::TestWindowExt as _,
};
use std::path::PathBuf;

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        if window.simulate_next_frame(cx) > 0 {
            let _ = window.draw(cx);
        }
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    draw(cx);
}

fn copy_id(cx: &mut VisualTestContext, id: u64) {
    let button = cx.update(|window, _| window.find(("design-chat-copy-id", id)));
    cx.simulate_mouse_down(
        button.bounds().center(),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.simulate_mouse_up(
        button.bounds().center(),
        MouseButton::Left,
        Modifiers::default(),
    );
    draw(cx);
}

fn has_session(cx: &mut VisualTestContext, id: u64) -> bool {
    cx.update(|window, _| {
        gpui_kit::base::test_support::snapshots(window)
            .iter()
            .any(|item| {
                item.visible()
                    && item
                        .path()
                        .contains(&gpui_kit::ElementId::from(("design-chat-history", id)))
            })
    })
}

fn fixture<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (
    Entity<ConduitApp>,
    &'a mut VisualTestContext,
    PathBuf,
    [u64; 3],
) {
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, name);
    cx.simulate_resize(size(px(1400.), px(900.)));
    let ids = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.create_design(&root, "Checkout".into(), "Goal".into(), vec![], window, cx)
                .unwrap();
            let mut ids = [0; 3];
            for (i, (title, native)) in [
                ("Alpha 中文方案", Some("native-alpha-ABC")),
                ("Beta checkout", Some("native-beta-DEF")),
                ("Unsent draft", None),
            ]
            .into_iter()
            .enumerate()
            {
                if i > 0 {
                    app.new_composer_session(window, cx);
                }
                app.persistence.flush();
                app.poll_design(window, cx);
                let id = app.selected_session.unwrap();
                let session = app.session_mut(id).unwrap();
                session.title = title.into();
                session.native_id = native.map(str::to_owned);
                ids[i] = id;
            }
            app.input.update(cx, |input, cx| {
                input.set_value("Keep this design draft", window, cx)
            });
            cx.notify();
            ids
        })
    });
    draw(cx);
    (app, cx, root, ids)
}

fn query(cx: &mut VisualTestContext, value: &str) {
    click(cx, "design-conversations-search");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(value);
    draw(cx);
}

fn row_action(cx: &mut VisualTestContext, action: &str, id: u64) {
    click(cx, format!("design-chat-{action}-{id}").leak());
}

#[gpui_kit::test]
fn design_history_archive_and_delete_keep_artwork_and_restore_the_next_draft(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _, [first, second, current]) = fixture(cx, "design-history-manage");
    let (project, epoch, storage) = cx.update(|_, cx| {
        let app = app.read(cx);
        (
            app.design_project().unwrap().id,
            app.design_ui.view_epoch,
            app.design_project().unwrap().storage.clone(),
        )
    });
    click(cx, "design-conversations");
    let bounds = cx
        .debug_bounds(format!("design-chat-history-{current}").leak())
        .unwrap();
    assert_eq!(bounds.size.height, px(34.));
    row_action(cx, "archive", current);
    assert!(!has_session(cx, current));
    assert!(has_session(cx, second));
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert!(app.session(current).unwrap().archived);
        assert_eq!(app.drafts[&current], "Keep this design draft");
        assert_eq!(app.selected_session, Some(second));
        assert_eq!(app.design_project().unwrap().design_session, Some(second));
        assert_ne!(
            app.input.read(cx).value().as_ref(),
            "Keep this design draft"
        );
        assert_eq!(app.design_ui.view_epoch, epoch);
        assert_eq!(app.design_project().unwrap().storage, storage);
    });
    row_action(cx, "delete", first);
    assert!(cx.debug_bounds("design-chat-delete-confirmation").is_some());
    click(cx, "design-chat-delete-cancel");
    assert!(has_session(cx, first));
    row_action(cx, "delete", first);
    click(cx, "design-chat-delete-confirm");
    assert!(!has_session(cx, first));
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert!(app.session(first).is_none());
        assert!(!app.design_project().unwrap().owns_conversation(first));
        assert_eq!(app.selected_session, Some(second));
        assert_eq!(app.store.design.selected_project, Some(project));
        assert_eq!(app.design_ui.mode, WorkMode::Design);
    });
    row_action(cx, "delete", second);
    click(cx, "design-chat-delete-confirm");
    assert!(cx.debug_bounds("design-conversations-empty").is_some());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert!(app.selected_session.is_none());
        assert!(app.design_project().unwrap().design_session.is_none());
        assert_eq!(app.design_ui.mode, WorkMode::Design);
        assert_eq!(app.design_ui.view_epoch, epoch);
        assert_eq!(app.design_project().unwrap().storage, storage);
    });
    // Empty projects can be reopened and start a fresh conversation.
    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Home, window, cx);
            assert!(app.select_design_project(project, window, cx));
        })
    });
    draw(cx);
    click(cx, "design-conversations");
    click(cx, "design-chat-new");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            let fresh = app.selected_session.unwrap();
            assert!(![first, second, current].contains(&fresh));
            assert!(app.design_project().unwrap().owns_conversation(fresh));
            // Archived history remains owned by this design, so restoring it cannot
            // accidentally route it into Coding.
            app.toggle_archive(current, cx);
            assert!(app.select_project_conversation(project, Some(current), window, cx));
            assert_eq!(
                app.input.read(cx).value().as_ref(),
                "Keep this design draft"
            );
        })
    });
}

#[gpui_kit::test]
fn design_history_management_rejects_running_sessions_and_read_only_mode(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _, [_, _, current]) = fixture(cx, "design-history-manage-guard");
    let _sender =
        cx.update(|_, cx| app.update(cx, |app, _| crate::app::queue::tests::running(app, current)));
    click(cx, "design-conversations");
    row_action(cx, "delete", current);
    assert!(cx.debug_bounds("design-chat-delete-confirmation").is_none());
    row_action(cx, "archive", current);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(!app.session(current).unwrap().archived);
            assert!(!app.remove_design_conversation(current, false, window, cx));
            app.session_control.runs.remove(&current);
            app.writable = false;
            assert!(!app.remove_design_conversation(current, true, window, cx));
            assert!(app.session(current).is_some());
        })
    });
}

#[gpui_kit::test]
fn design_history_dropdown_search_copy_and_dismiss_preserve_the_conversation(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _, [first, second, current]) = fixture(cx, "design-dropdown-search");
    click(cx, "design-conversations");
    let trigger = cx.debug_bounds("design-conversations").unwrap();
    let menu = cx.debug_bounds("design-conversations-menu").unwrap();
    assert!(menu.top() >= trigger.bottom());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(!window.has_active_dialog(cx));
            assert!(app.design_preview_visible(window, cx));
        });
    });
    // Initial keyboard focus belongs to search, never the chat composer.
    cx.simulate_input("  aLpHa  ");
    draw(cx);
    assert!(has_session(cx, first));
    assert!(!has_session(cx, second));
    copy_id(cx, first);
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("native-alpha-ABC".into())
    );
    assert!(cx.debug_bounds("design-conversations-copied").is_some());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.selected_session, Some(current));
        assert_eq!(
            app.input.read(cx).value().as_ref(),
            "Keep this design draft"
        );
        assert!(app.session_control.runs.is_empty());
    });
    query(cx, "中文");
    assert!(has_session(cx, first));
    query(cx, "BETA-def");
    assert!(has_session(cx, second));
    query(cx, &format!("#{current}"));
    assert!(has_session(cx, current));
    query(cx, "no-match-不存在");
    assert!(cx.debug_bounds("design-conversations-empty").is_some());
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("design-conversations-menu").is_none());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(app.design_preview_visible(window, cx))
        });
    });
    click(cx, "design-conversations");
    query(cx, "alpha");
    // Clicking outside dismisses the dropdown without choosing a result.
    let outside = cx.debug_bounds("design-chat-panel").unwrap().origin + point(px(8.), px(8.));
    cx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("design-conversations-menu").is_none());
    assert_eq!(
        cx.update(|_, cx| app.read(cx).selected_session),
        Some(current)
    );
}

#[gpui_kit::test]
fn design_history_dropdown_keyboard_navigation_and_pending_ids(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _, [first, second, current]) = fixture(cx, "design-dropdown-keyboard");
    click(cx, "design-conversations");
    cx.update(|_, cx| {
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string("unchanged".into()))
    });
    copy_id(cx, current);
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some("unchanged".into())
    );
    click(cx, "design-conversations-search");
    cx.simulate_keystrokes("down");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(cx.debug_bounds("design-conversations-menu").is_none());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.selected_session, Some(second));
        assert_eq!(app.drafts[&current], "Keep this design draft");
    });
    click(cx, "design-conversations");
    query(cx, "alpha");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert_eq!(
        cx.update(|_, cx| app.read(cx).selected_session),
        Some(first)
    );
    click(cx, "design-conversations");
    click(cx, "design-chat-new");
    draw(cx);
    assert!(cx.debug_bounds("design-conversations-menu").is_none());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            let fresh = app.selected_session.unwrap();
            assert!(![first, second, current].contains(&fresh));
            assert!(app.design_project().unwrap().owns_conversation(fresh));
            assert!(app.session_control.runs.is_empty());
        });
    });
}

#[gpui_kit::test]
fn design_versions_dropdown_switches_snapshots_and_releases_hidden_popup_context(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root, _) = fixture(cx, "design-dropdown-versions");
    // The working-copy entry is available even before the first snapshot.
    click(cx, "design-versions");
    assert!(cx.debug_bounds("design-version-option-0").is_some());
    cx.simulate_keystrokes("escape");
    draw(cx);
    let versions = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let project = app.design_project().unwrap().id;
            let task_id = app.design_project().unwrap().task_id;
            let source = root.join("artwork");
            std::fs::create_dir_all(&source).unwrap();
            let mut versions = vec![];
            for html in ["first", "second"] {
                std::fs::write(source.join("index.html"), html).unwrap();
                let task = app
                    .store
                    .workflow
                    .tasks
                    .iter()
                    .find(|t| t.id == task_id)
                    .unwrap();
                let revision = crate::design::capture_revision(
                    &source,
                    std::path::Path::new("index.html"),
                    &root.join("snapshots"),
                    task,
                )
                .unwrap();
                versions.push(revision.id.clone());
                app.store.design.add_revision(project, revision).unwrap();
            }
            app.store
                .design
                .project_mut(project)
                .unwrap()
                .replace_artboard(&source.join("index.html"))
                .unwrap();
            app.design_ui.dismiss_preview();
            app.poll_design(window, cx);
            cx.notify();
            versions
        })
    });
    draw(cx);
    click(cx, "design-versions");
    cx.update(|window, cx| assert!(!window.has_active_dialog(cx)));
    assert!(
        cx.debug_bounds("design-versions-menu").unwrap().top()
            >= cx.debug_bounds("design-versions").unwrap().bottom()
    );
    click(cx, "design-version-option-2");
    assert!(cx.debug_bounds("design-versions-menu").is_none());
    assert_eq!(
        cx.update(|_, cx| app
            .read(cx)
            .design_project()
            .unwrap()
            .viewed_revision
            .clone()),
        Some(versions[0].clone())
    );
    click(cx, "design-versions");
    click(cx, "design-version-option-0");
    assert_eq!(
        cx.update(|_, cx| app
            .read(cx)
            .design_project()
            .unwrap()
            .viewed_revision
            .clone()),
        None
    );
    click(cx, "design-versions");
    // Unmounting an open trigger must not leave the native canvas suppressed.
    cx.update(|window, cx| app.update(cx, |app, cx| app.set_work_mode(WorkMode::Home, window, cx)));
    draw(cx);
    draw(cx);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx)
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("design-versions-menu").is_none());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(app.design_preview_visible(window, cx))
        })
    });
}
