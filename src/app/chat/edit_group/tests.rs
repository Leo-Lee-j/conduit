use super::{ChatItem, status};
use crate::app::files::{DocumentTab, Pane};
use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};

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
    click(cx, "edit-file-preview-1-edit-0-src/file-0.rs");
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
        });
    });
    draw(cx);
    click(cx, "edit-group-preview-1-0-0");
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
            let patch: String = analyses
                .iter()
                .flat_map(|value| value.files.iter())
                .map(|file| file.patch.as_str())
                .collect();
            let state = app
                .tool_diffs
                .state(&(1, "edit-0".into()), &patch, cx)
                .unwrap();
            assert_eq!(state.read(cx).files().len(), 16);
            for index in 0..16 {
                assert_eq!(
                    state.read(cx).files()[index].path().as_ref(),
                    format!("src/file-{}.rs", index % 3)
                );
                assert!(patch.contains(&format!("-before-{index}\n+after-{index}\n")));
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
    assert!(cx.debug_bounds("edit-preview-1-0-0").is_some());
    click(cx, "tool-title-1-0");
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
    assert!(cx.debug_bounds("edit-group-preview-1-0-0").is_some());
    if cx.debug_bounds("edit-group-body-1-0").is_none() {
        toggle(cx);
    }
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
