use super::{ChatItem, status};
use crate::app::files::{DocumentTab, Pane};
use gpui_kit::{
    Modifiers, MouseButton, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext,
    point, px, size,
};

fn edit(index: usize) -> ChatItem {
    serde_json::from_value(serde_json::json!({
        "key": format!("edit-{index}"), "kind": "Tool", "text": "Edit",
        "input": serde_json::json!({
            "file_path": format!("src/file-{}.rs", index % 3),
            "old_string": format!("before-{index}"), "new_string": format!("after-{index}")
        }).to_string(), "status": "completed"
    }))
    .unwrap()
}

fn long_diff() -> ChatItem {
    let mut item = edit(0);
    item.text = "fileChange".into();
    let changes = (242..282)
        .map(|line| format!("+let value_{line} = {line};\n"))
        .collect::<String>();
    item.input = serde_json::json!([{
        "path": "src/file-0.rs", "kind": "update",
        "diff": format!("@@ -241,0 +242,40 @@\n{changes}")
    }])
    .to_string()
    .into();
    item
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

fn toggle(cx: &mut VisualTestContext) {
    click(cx, "edit-group-toggle-1-0");
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing control: {selector}"))
        .center();
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    draw(cx);
}

#[gpui_kit::test]
fn edit_group_disclosure_shows_every_patch_and_keeps_its_choice_when_appended(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "edit-group");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/file-0.rs"), "current file contents\n").unwrap();
    cx.simulate_resize(size(px(1600.), px(900.)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.store.ui.files_open_beside = false;
            app.session_mut(1).unwrap().messages = (0..16).map(edit).collect();
            app.sync_chat_rows();
            cx.notify();
        });
    });
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("edit-group-toggle-1-0").is_some());
    assert!(cx.debug_bounds("edit-group-body-1-0").is_none());
    assert!(cx.debug_bounds("message-row-1").is_none());
    click(cx, "edit-group-preview-1-0-0");
    assert!(cx.debug_bounds("edit-group-body-1-0").is_none());
    let preview = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let id = app.pane_file(Pane::Reference).unwrap();
            // Opening the exact expected path must reuse the preview from the badge.
            app.open_file_preview(
                crate::workspace_files::FileKey {
                    workspace: root.clone(),
                    relative: "src/file-0.rs".into(),
                },
                false,
                window,
                cx,
            );
            assert_eq!(app.pane_file(Pane::Reference), Some(id));
            assert_eq!(app.selected_session, Some(1));
            assert!(app.main_pane_visible());
            assert!(app.reference_pane_visible());
            assert!(!app.store.ui.files_open_beside);
            id
        })
    });
    toggle(cx);
    assert!(cx.debug_bounds("edit-group-body-1-0").is_some());
    click(cx, "edit-file-preview-1-edit-0-0");
    assert!(cx.debug_bounds("edit-group-body-1-0").is_some());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.pane_file(Pane::Reference), Some(preview));
        assert_eq!(
            app.open_tabs
                .iter()
                .filter(|tab| matches!(tab, DocumentTab::File(_)))
                .count(),
            1
        );
    });
    // A file already opened in Main must also return to the preview column.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.move_file_to_pane(preview, Pane::Main, window, cx);
            app.select_document(DocumentTab::Chat(1), window, cx);
            // Follow mode can place the bottom of this tall edit group in view.
            app.at_bottom = false;
            app.scroll.scroll_to(gpui_kit::ListOffset::default());
        });
    });
    draw(cx);
    click(cx, "edit-file-preview-1-edit-0-0");
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.pane_file(Pane::Reference), Some(preview));
        assert!(app.main_pane_visible());
        assert!(app.reference_pane_visible());
        assert!(!app.store.ui.files_open_beside);
    });
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let items = app.session(1).unwrap().messages.clone();
            let analyses: Vec<_> = items
                .iter()
                .map(|item| app.tool_analysis.get(item, cx).unwrap())
                .collect();
            for (index, value) in analyses.iter().enumerate() {
                let file = &value.files[0];
                let state = app
                    .tool_diffs
                    .state(&(1, "edit-0".into(), index), &file.patch, cx)
                    .unwrap();
                assert_eq!(
                    state.read(cx).files()[0].path().as_ref(),
                    format!("src/file-{}.rs", index % 3)
                );
                assert!(
                    file.patch
                        .contains(&format!("-before-{index}\n+after-{index}\n"))
                );
            }
            app.session_mut(1).unwrap().messages.push(edit(16));
            app.sync_chat_rows();
            cx.notify();
        });
    });
    draw(cx);
    assert!(cx.debug_bounds("edit-group-body-1-0").is_some());
    toggle(cx);
    assert!(cx.debug_bounds("edit-group-body-1-0").is_none());
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.session_mut(1).unwrap().messages.push(edit(17));
            app.sync_chat_rows();
            cx.notify();
        });
    });
    draw(cx);
    assert!(cx.debug_bounds("edit-group-body-1-0").is_none());
}

#[test]
fn group_status_keeps_failures_and_running_edits_visible() {
    let mut items = vec![edit(0), edit(1), edit(2)];
    assert_eq!(status(&items), items[2].status);
    items[0].status = "failed".into();
    assert_eq!(status(&items), items[0].status);
    items[0].status = Default::default();
    items[2].status = "failed".into();
    assert_eq!(status(&items), items[2].status);
    items[1].status = "running".into();
    assert_eq!(status(&items), items[1].status);
}

#[gpui_kit::test]
fn python_writes_have_chat_file_targets_without_a_synthetic_diff(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "python-write-chat");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/a.txt"), "current contents\n").unwrap();
    cx.simulate_resize(size(px(1600.), px(1000.)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.session_mut(1).unwrap().messages = vec![serde_json::from_value(serde_json::json!({
                "key":"python-write", "kind":"Tool", "text":"exec_command", "status":"completed",
                "input":serde_json::json!({"cmd":"@'\nfrom pathlib import Path\np = Path('src/a.txt')\nwith p.open('w') as f:\n    f.write('after')\n'@ | python -"}).to_string(),
                "detail":serde_json::json!({"exitCode":0}).to_string()
            })).unwrap()];
            app.sync_chat_rows();
            cx.notify();
        });
    });
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("edit-group-preview-1-0-0").is_some());
    toggle(cx);
    assert!(
        cx.debug_bounds("command-write-targets-1-python-write")
            .is_some()
    );
    assert!(cx.debug_bounds("turn-diff-preview").is_none());
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let item = app.session(1).unwrap().messages[0].clone();
            let value = app.tool_analysis.get(&item, cx).unwrap();
            assert!(value.files.is_empty());
            assert_eq!(value.writes.as_ref().unwrap().paths, ["src/a.txt"]);
        });
    });
    click(cx, "command-write-1-python-write-0-src/a.txt");
    cx.update(|_, cx| {
        assert!(app.read(cx).pane_file(Pane::Reference).is_some());
        app.update(cx, |app, cx| {
            let mut next = app.session(1).unwrap().messages[0].clone();
            next.key = "python-write-next".into();
            app.session_mut(1).unwrap().messages.push(next);
            app.sync_chat_rows();
            cx.notify();
        });
    });
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("edit-group-toggle-1-0").is_some());
    assert!(cx.debug_bounds("edit-group-body-1-0").is_some());
    assert!(
        cx.debug_bounds("command-write-targets-1-python-write")
            .is_some()
    );
    assert!(
        cx.debug_bounds("command-write-targets-1-python-write-next")
            .is_some()
    );
    assert!(cx.debug_bounds("turn-diff-preview").is_none());
}

#[gpui_kit::test]
fn single_edit_opens_and_copies_only_its_diff(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "single-edit-diff");
    cx.simulate_resize(size(px(1200.), px(800.)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.session_mut(1).unwrap().messages = vec![long_diff()];
            app.sync_chat_rows();
            cx.notify();
        })
    });
    draw(cx);
    draw(cx);
    let id = "edit-file-diff-1-edit-0-0";
    let diff = cx
        .debug_bounds(id)
        .expect("single edit should open automatically");
    assert!(cx.debug_bounds("tool-status-1-0").is_none());
    click(cx, "edit-file-copy-1-edit-0-0");
    let patch = cx.update(|_, cx| cx.read_from_clipboard().unwrap().text().unwrap());
    assert!(patch.starts_with("--- a/src/file-0.rs\n+++ b/src/file-0.rs\n"));
    assert!(patch.contains("+let value_242 = 242;"));
    assert!(patch.contains("+let value_281 = 281;"));
    let top = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.tool_diffs
                    .state(&(1, "edit-0".into(), 0), &patch, cx)
                    .unwrap()
                    .read(cx)
                    .first_visible_row()
            })
        })
    };
    let first = top(cx);
    cx.simulate_event(ScrollWheelEvent {
        position: diff.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-80.))),
        modifiers: Modifiers::default(),
        touch_phase: gpui_kit::TouchPhase::Moved,
    });
    draw(cx);
    assert_eq!(cx.debug_bounds(id).unwrap(), diff);
    let scrolled = top(cx);
    assert!(
        scrolled > first,
        "the wheel must scroll the diff's own viewport"
    );
    toggle(cx);
    assert!(cx.debug_bounds(id).is_none());
    toggle(cx);
    assert!(cx.debug_bounds(id).is_some());
    assert_eq!(top(cx), scrolled);
}

/// Run with a Windows desktop and GPU to review the actual renderer at rest.
#[test]
#[ignore = "requires a real Windows desktop and GPU"]
fn edit_group_native_snapshots() {
    use crate::app::{ConduitApp, Store, Workspace};
    use gpui_kit::{AppContext as _, Bounds, WindowBounds, WindowOptions};
    use std::{cell::Cell, rc::Rc, time::Duration};

    let _locale = crate::test_support::chinese();
    let output = std::path::PathBuf::from("target/edit-group-native-snapshots");
    std::fs::create_dir_all(&output).unwrap();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            crate::app::install_theme_packs(cx);
            cx.spawn(async move |cx| {
                let mut previous: Option<gpui_kit::WindowHandle<gpui_kit::component::Root>> = None;
                for (width, appearance, label) in [
                    (1200., crate::store::AppearanceMode::Dark, "dark"),
                    (800., crate::store::AppearanceMode::Light, "light-narrow"),
                ] {
                    let handle = cx.update(|cx| {
                        cx.open_window(
                            WindowOptions {
                                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                    point(px(40.), px(40.)),
                                    size(px(width), px(800.)),
                                ))),
                                focus: false,
                                ..Default::default()
                            },
                            move |window, cx| {
                                let mut session = crate::app::tests::session();
                                session.messages = vec![long_diff()];
                                let mut store = Store::default();
                                store.workspaces.push(Workspace {
                                    path: std::env::temp_dir().join("conduit-edit-card-fixture"),
                                    sessions: vec![session],
                                });
                                store.ui.appearance = appearance;
                                store.ui.language =
                                    serde_json::from_value(serde_json::json!("zh-CN")).unwrap();
                                let app = cx.new(|cx| {
                                    let mut app = ConduitApp::coding_fixture(
                                        window,
                                        cx,
                                        Ok(store),
                                        false,
                                        false,
                                    );
                                    app.startup = None;
                                    app.writable = false;
                                    app.selected_workspace = Some(0);
                                    app.selected_session = Some(1);
                                    if width < 1000. {
                                        // The narrow shell overlays its inspector on the chat.
                                        app.sync_plugin_context();
                                        app.close_right_view(window, cx);
                                    }
                                    app.sync_chat_rows();
                                    app
                                });
                                cx.new(|cx| gpui_kit::component::Root::new(app, window, cx))
                            },
                        )
                        .unwrap()
                    });
                    if let Some(old) = previous.replace(handle) {
                        old.update(cx, |_, window, _| window.remove_window())
                            .unwrap();
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(800))
                        .await;
                    let saved = Rc::new(Cell::new(false));
                    let completed = saved.clone();
                    let path = output.join(format!("{label}.png"));
                    handle
                        .update(cx, |_, window, cx| {
                            window.defer(cx, move |window, cx| {
                                window.refresh();
                                window.draw(cx).clear(cx);
                                window.render_to_image().unwrap().save(&path).unwrap();
                                println!("{}", path.display());
                                completed.set(true);
                            })
                        })
                        .unwrap();
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    assert!(saved.get(), "snapshot {label} was not saved");
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
