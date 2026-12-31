use super::{Changes, ChatItem, DiffFile, EditFileStatus};
use serde_json::json;

fn edit(key: &str, path: &str, kind: &str, patch: &str) -> ChatItem {
    serde_json::from_value(json!({
        "key": key, "kind": "Tool", "text": "fileChange", "status": "completed",
        "input": json!([{"path": path, "kind": kind, "diff": patch}]).to_string()
    }))
    .unwrap()
}

fn messages() -> Vec<ChatItem> {
    vec![
        edit(
            "create",
            "C:/project/new.txt",
            "add",
            "@@ -0,0 +1,2 @@\n+first\n+second\n",
        ),
        serde_json::from_value(json!({"key":"next", "kind":"User", "text":"Next turn"})).unwrap(),
        edit(
            "update",
            "new.txt",
            "update",
            "@@ -1 +1 @@\n-first\n+latest\n",
        ),
        edit(
            "other",
            "C:/project/other.txt",
            "update",
            "@@ -1 +1,2 @@\n-before\n+after\n+extra\n",
        ),
        edit(
            "delete",
            "C:/project/gone.txt",
            "delete",
            "@@ -1 +0,0 @@\n-removed\n",
        ),
    ]
}

#[test]
fn session_files_merge_turns_paths_and_keep_only_the_latest_diff() {
    let _locale = crate::test_support::chinese();
    let changes = Changes::collect(&messages(), "C:/project");
    assert_eq!(
        changes.files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["gone.txt", "new.txt", "other.txt"]
    );
    assert_eq!((changes.added, changes.removed), (5, 3));
    let new = &changes.files["new.txt"];
    assert_eq!(new.status, EditFileStatus::Added);
    assert_eq!((new.added, new.removed), (3, 1));
    assert!(new.latest.as_ref().unwrap().patch.contains("+latest"));
    assert!(!new.latest.as_ref().unwrap().patch.contains("+first"));
    assert_eq!(changes.files["other.txt"].status, EditFileStatus::Modified);
    assert_eq!(changes.files["gone.txt"].status, EditFileStatus::Deleted);
}

struct Repository(crate::transcript::tests::Fixture);

impl Repository {
    fn new() -> Self {
        let repo = Self(crate::transcript::tests::Fixture::new());
        repo.git(&["init", "-q"]);
        // Keep the test independent of the developer's global ignore patterns.
        std::fs::write(repo.0.root.join("global-ignore"), "*.global\n").unwrap();
        repo.git(&[
            "config",
            "core.excludesFile",
            repo.0.root.join("global-ignore").to_str().unwrap(),
        ]);
        repo
    }

    fn git(&self, args: &[&str]) {
        let output = std::process::Command::new(crate::git::resolve_git().expect("Git for tests"))
            .current_dir(&self.0.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

impl Drop for Repository {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0.root).unwrap();
    }
}

#[test]
fn session_files_exclude_git_ignored_paths_from_rows_and_totals() {
    let _locale = crate::test_support::chinese();
    let repo = Repository::new();
    std::fs::create_dir(repo.0.root.join("nested")).unwrap();
    std::fs::write(repo.0.root.join("tracked.log"), "tracked\n").unwrap();
    repo.git(&["add", "tracked.log"]);
    std::fs::write(
        repo.0.root.join(".gitignore"),
        "target/\n*.log\n!keep.log\n",
    )
    .unwrap();
    std::fs::write(
        repo.0.root.join("nested/.gitignore"),
        "*.cache\n!keep.cache\n",
    )
    .unwrap();
    std::fs::write(repo.0.root.join(".git/info/exclude"), "*.local\n").unwrap();
    let root = repo.0.root.to_string_lossy();
    let paths = [
        "src/main.rs".to_owned(),
        "untracked.rs".to_owned(),
        "deleted.rs".to_owned(),
        "tracked.log".to_owned(),
        "keep.log".to_owned(),
        "nested/keep.cache".to_owned(),
        // Absolute and Windows verbatim paths are normalized before filtering.
        repo.0
            .root
            .join("target/generated.rs")
            .to_string_lossy()
            .into_owned(),
        std::fs::canonicalize(&repo.0.root)
            .unwrap()
            .join("debug.log")
            .to_string_lossy()
            .into_owned(),
        "nested/deleted.cache".to_owned(),
        "private.local".to_owned(),
        "private.global".to_owned(),
        "target/中文 空格.txt".to_owned(),
    ];
    // Most paths no longer exist: filtering must use the recorded paths, not a directory walk.
    let items: Vec<_> = paths
        .iter()
        .enumerate()
        .map(|(i, path)| {
            edit(
                &format!("edit-{i}"),
                path,
                "update",
                "@@ -1 +1 @@\n-before\n+after\n",
            )
        })
        .collect();
    let changes = Changes::collect(&items, &root);
    assert_eq!(
        changes.files.keys().map(String::as_str).collect::<Vec<_>>(),
        [
            "deleted.rs",
            "keep.log",
            "nested/keep.cache",
            "src/main.rs",
            "tracked.log",
            "untracked.rs"
        ]
    );
    assert_eq!((changes.added, changes.removed), (6, 6));

    // A workspace can point at a subdirectory and still inherit repository ignores.
    let changes = Changes::collect(
        &[
            edit(
                "ignored",
                "deleted.cache",
                "delete",
                "@@ -1 +0,0 @@\n-old\n",
            ),
            edit("kept", "keep.cache", "add", "@@ -0,0 +1 @@\n+new\n"),
        ],
        &repo.0.root.join("nested").to_string_lossy(),
    );
    assert_eq!(
        changes.files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["keep.cache"]
    );
    assert_eq!((changes.added, changes.removed), (1, 0));
}

#[test]
fn session_files_match_canonical_paths_under_workspace_aliases() {
    let _locale = crate::test_support::chinese();
    let repo = Repository::new();
    std::fs::create_dir(repo.0.root.join("nested")).unwrap();
    std::fs::write(repo.0.root.join(".gitignore"), "*.log\n").unwrap();
    let canonical_root = std::fs::canonicalize(&repo.0.root).unwrap();
    // Reproduce distinct workspace/tool spellings without relying on a host's
    // Windows short temp paths. Neither recorded file needs to exist.
    let alias = repo.0.root.join("nested/..");
    let changes = Changes::collect(
        &[
            edit(
                "ignored",
                &canonical_root.join("debug.log").to_string_lossy(),
                "delete",
                "@@ -1 +0,0 @@\n-old\n",
            ),
            edit(
                "kept",
                &canonical_root.join("source.rs").to_string_lossy(),
                "add",
                "@@ -0,0 +1 @@\n+new\n",
            ),
        ],
        &alias.to_string_lossy(),
    );
    assert_eq!(
        changes.files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["source.rs"]
    );
    assert_eq!((changes.added, changes.removed), (1, 0));
}

#[test]
fn session_files_keep_recorded_changes_outside_git_repositories() {
    let _locale = crate::test_support::chinese();
    let fixture = crate::transcript::tests::Fixture::new();
    std::fs::write(fixture.root.join(".gitignore"), "*.log\n").unwrap();
    let changes = Changes::collect(
        &[edit("write", "debug.log", "add", "@@ -0,0 +1 @@\n+entry\n")],
        &fixture.root.to_string_lossy(),
    );
    assert_eq!(changes.files.len(), 1);
    assert_eq!((changes.added, changes.removed), (1, 0));
}

#[test]
fn session_files_filter_large_batches_and_handle_empty_git_results() {
    let _locale = crate::test_support::chinese();
    let repo = Repository::new();
    std::fs::write(repo.0.root.join(".gitignore"), "*.ignored\n").unwrap();
    let root = repo.0.root.to_string_lossy();
    let ordinary = edit("kept", "ordinary.rs", "add", "@@ -0,0 +1 @@\n+source\n");
    let changes = Changes::collect(std::slice::from_ref(&ordinary), &root);
    assert_eq!(
        (changes.files.len(), changes.added, changes.removed),
        (1, 1, 0)
    );

    let mut items: Vec<_> = (0..600)
        .map(|i| {
            edit(
                &format!("ignored-{i}"),
                &format!("中文 空格 {i} {}.ignored", "x".repeat(160)),
                "add",
                "@@ -0,0 +1 @@\n+generated\n",
            )
        })
        .collect();
    let changes = Changes::collect(&items, &root);
    assert!(changes.files.is_empty());
    assert_eq!((changes.added, changes.removed), (0, 0));
    items.push(ordinary);
    let changes = Changes::collect(&items, &root);
    assert_eq!(
        (changes.files.len(), changes.added, changes.removed),
        (1, 1, 0)
    );
}

#[test]
fn failed_pending_and_denied_edits_do_not_replace_completed_changes() {
    let _locale = crate::test_support::chinese();
    let mut items = messages();
    for status in ["failed", "running", "cancelled", "interrupted"] {
        let mut item = edit(status, "new.txt", "delete", "@@ -1 +0,0 @@\n-no\n");
        item.status = status.into();
        items.push(item);
    }
    let mut denied = edit("denied", "new.txt", "delete", "@@ -1 +0,0 @@\n-no\n");
    denied.approval = Some(crate::domain::ToolApproval {
        request: "approval".into(),
        status: crate::message_status::ApprovalStatus::Denied,
        questions: Vec::new(),
    });
    items.push(denied);
    let changes = Changes::collect(&items, "C:/project");
    assert_eq!((changes.added, changes.removed), (5, 3));
    assert_eq!(changes.files["new.txt"].status, EditFileStatus::Added);
    assert!(
        changes.files["new.txt"]
            .latest
            .as_ref()
            .unwrap()
            .patch
            .contains("+latest")
    );
}

#[test]
fn session_files_keep_diff_previews_beyond_the_inline_tool_limit() {
    let _locale = crate::test_support::chinese();
    let changes: Vec<_> = (0..12)
        .map(|index| {
            json!({
                "path": format!("file-{index}.txt"), "kind": "add",
                "diff": "@@ -0,0 +1 @@\n+content\n"
            })
        })
        .collect();
    let item: ChatItem = serde_json::from_value(json!({
        "key": "many", "kind": "Tool", "text": "fileChange", "status": "completed",
        "input": serde_json::to_string(&changes).unwrap()
    }))
    .unwrap();
    let changes = Changes::collect(&[item], "C:/project");
    assert_eq!(changes.files.len(), 12);
    assert_eq!(changes.added, 12);
    for file in changes.files.values() {
        assert_eq!(
            DiffFile::parse(&file.latest.as_ref().unwrap().patch)
                .unwrap()
                .len(),
            1
        );
        assert!(file.latest.as_ref().unwrap().patch.contains("+content"));
    }
}

#[test]
fn session_files_and_diff_survive_restart_without_workspace_files() {
    let _locale = crate::test_support::chinese();
    let fixture = crate::transcript::tests::Fixture::new();
    let mut store = fixture.store(1);
    store.workspaces[0].sessions[0].messages = messages();
    // Save before ever building the card, as happens when its panel stays closed.
    store.save_to(&fixture.state).unwrap();
    drop(store);
    let restored = crate::store::Store::load_from(&fixture.state).unwrap();
    let cold = &restored.workspaces[0].sessions[0];
    assert!(!cold.transcript.loaded);
    assert!(cold.messages.is_empty());
    let loaded = crate::transcript::load(cold.clone()).unwrap();
    let changes = Changes::collect(&loaded.messages, "C:/project");
    assert_eq!(changes.files.len(), 3);
    assert_eq!((changes.added, changes.removed), (5, 3));
    let new = &changes.files["new.txt"];
    assert_eq!(new.status, EditFileStatus::Added);
    let files = DiffFile::parse(&new.latest.as_ref().unwrap().patch).unwrap();
    assert_eq!(files.len(), 1);
    assert!(new.latest.as_ref().unwrap().patch.contains("-first"));
    assert!(new.latest.as_ref().unwrap().patch.contains("+latest"));
}

#[cfg(feature = "ui-tests")]
#[gpui_kit::test]
fn session_files_double_click_opens_latest_diff_without_edit_navigation(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::app::files::{DocumentTab, Pane};
    use conduit::plugins::{builtins, ids::ViewId};
    use gpui_kit::{Modifiers, MouseButton, MouseUpEvent, VisualTestContext, px, size};

    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "session-files");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/a.txt"), "current contents\n").unwrap();
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    };
    cx.simulate_resize(size(px(1600.), px(1100.)));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.store.ui.files_open_beside = false;
            app.session_mut(1).unwrap().messages = vec![
                edit("first", "src/a.txt", "add", "@@ -0,0 +1 @@\n+first\n"),
                serde_json::from_value(json!({"key":"next", "kind":"User", "text":"Next turn"}))
                    .unwrap(),
                edit(
                    "last",
                    "src/a.txt",
                    "update",
                    "@@ -1 +1 @@\n-first\n+latest\n",
                ),
            ];
            assert!(app.open_right_view(&ViewId::new(builtins::SESSION_DATA).unwrap(), window, cx));
            cx.notify();
        });
    });
    draw(cx);
    draw(cx);
    let preview_position = cx
        .debug_bounds("session-data-file-preview-1-0")
        .expect("file preview button")
        .center();
    cx.simulate_mouse_down(preview_position, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(preview_position, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("turn-diff-preview").is_none());
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let preview = app
                .pane_file(Pane::Reference)
                .expect("preview in right column");
            assert_eq!(app.pane_document(Pane::Main), Some(DocumentTab::Chat(1)));
            assert!(app.main_pane_visible());
            assert!(app.reference_pane_visible());
            assert!(!app.store.ui.files_open_beside);
            app.open_file_preview(
                crate::workspace_files::FileKey {
                    workspace: root.clone(),
                    relative: "src/a.txt".into(),
                },
                false,
                window,
                cx,
            );
            assert_eq!(app.pane_file(Pane::Reference), Some(preview));
        });
    });
    draw(cx);
    let position = cx
        .debug_bounds("session-data-file-0")
        .expect("file row")
        .center();
    assert!(cx.debug_bounds("session-data-file-1").is_none());
    assert!(cx.debug_bounds("turn-diff-preview").is_none());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(
        cx.debug_bounds("turn-diff-preview").is_none(),
        "single click must not open diff"
    );
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
    cx.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    draw(cx);
    assert!(cx.debug_bounds("turn-diff-preview").is_some());
    assert!(cx.debug_bounds("turn-diff-edit-0").is_none());
    assert!(cx.debug_bounds("turn-diff-previous-edit").is_none());
    assert!(cx.debug_bounds("turn-diff-next-edit").is_none());
    let value = cx.update(|_, cx| {
        let app = app.read(cx);
        let state = app.plugins.session_data.values().next().unwrap().read(cx);
        state.files.value.as_ref().unwrap().clone()
    });
    assert_eq!(value.files.len(), 1);
    assert!(
        value.files["src/a.txt"]
            .latest
            .as_ref()
            .unwrap()
            .patch
            .contains("+latest")
    );
}

#[test]
fn session_files_command_writes_merge_without_inventing_diffs_and_survive_restart() {
    let fixture = crate::transcript::tests::Fixture::new();
    let mut store = fixture.store(1);
    let mut command = serde_json::from_value::<ChatItem>(json!({
        "key":"shell-write", "kind":"Tool", "text":"exec_command", "status":"completed",
        "input":json!({"cmd":"$path = Join-Path (Get-Location) 'new.txt'; [IO.File]::WriteAllText($path, 'after'); Set-Content 'other.txt' 'new'", "workdir":"C:/project"}).to_string(),
        "detail":json!({"exitCode":0}).to_string()
    })).unwrap();
    let first = edit("initial", "new.txt", "add", "@@ -0,0 +1 @@\n+first\n");
    store.workspaces[0].sessions[0].messages = vec![first.clone(), command.clone()];
    store.save_to(&fixture.state).unwrap();
    drop(store);
    let restored = crate::store::Store::load_from(&fixture.state).unwrap();
    let loaded = crate::transcript::load(restored.workspaces[0].sessions[0].clone()).unwrap();
    let changes = Changes::collect(&loaded.messages, "C:/project");
    assert_eq!(changes.files.len(), 2);
    assert_eq!((changes.added, changes.removed), (1, 0));
    assert_eq!(changes.files["new.txt"].status, EditFileStatus::Added);
    assert!(
        changes.files["new.txt"].latest.is_none(),
        "old diff must not masquerade as latest"
    );
    assert_eq!(
        changes.files["new.txt"].command_key.as_deref(),
        Some("shell-write")
    );
    assert!(changes.files.values().all(|f| f.incomplete));
    let later = edit(
        "later",
        "new.txt",
        "update",
        "@@ -1 +1 @@\n-after\n+latest\n",
    );
    let changes = Changes::collect(&[first.clone(), command.clone(), later], "C:/project");
    assert!(
        changes.files["new.txt"]
            .latest
            .as_ref()
            .unwrap()
            .patch
            .contains("+latest")
    );
    assert!(changes.files["new.txt"].command_key.is_none());
    assert!(
        changes.files["new.txt"].incomplete,
        "a later diff cannot fill missing earlier counts"
    );
    command.detail = json!({"exitCode":1}).to_string();
    let changes = Changes::collect(&[first, command], "C:/project");
    assert_eq!(changes.files.len(), 1);
    assert!(!changes.files["new.txt"].incomplete);
}

#[test]
fn session_files_command_writes_respect_cwd_and_git_ignores() {
    let repo = Repository::new();
    std::fs::write(repo.0.root.join(".gitignore"), "*.tmp\n").unwrap();
    let root = repo.0.root.to_string_lossy();
    let command: ChatItem=serde_json::from_value(json!({
        "key":"shell", "kind":"Tool", "text":"exec_command", "status":"completed",
        "input":json!({"command":"[IO.File]::WriteAllText('saved.txt','ok'); [IO.File]::WriteAllText('ignored.tmp','temp')", "cwd":repo.0.root.join("nested")}).to_string(),
        "detail":json!({"exit_code":0}).to_string()
    })).unwrap();
    let changes = Changes::collect(&[command], &root);
    assert_eq!(
        changes.files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["nested/saved.txt"]
    );
}

/// Opt-in, read-only verification of an exported transcript; no CLI is invoked.
#[test]
#[ignore = "set CONDUIT_FILE_WRITES_FIXTURE and CONDUIT_FILE_WRITES_ROOT to inspect a local transcript"]
fn session_files_probe_recorded_commands() {
    let path = std::env::var("CONDUIT_FILE_WRITES_FIXTURE").unwrap();
    let root = std::env::var("CONDUIT_FILE_WRITES_ROOT").unwrap();
    let messages: Vec<ChatItem> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let changes = Changes::collect(&messages, &root);
    for (path, file) in &changes.files {
        println!(
            "{path}: incomplete={}, uncertain={}, diff={}",
            file.incomplete,
            file.uncertain,
            file.latest.is_some()
        );
    }
    assert!(
        !changes.files.is_empty(),
        "expected recoverable command write targets"
    );
}

#[cfg(feature = "ui-tests")]
#[gpui_kit::test]
fn session_files_command_row_opens_original_tool_without_a_fake_diff(
    cx: &mut gpui_kit::TestAppContext,
) {
    use conduit::plugins::{builtins, ids::ViewId};
    use gpui_kit::{Modifiers, MouseButton, MouseUpEvent, VisualTestContext, px, size};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "session-command-files");
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    };
    cx.simulate_resize(size(px(1400.), px(1100.)));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.session_mut(1).unwrap().messages = vec![serde_json::from_value(json!({
                "key":"terminal-write", "kind":"Tool", "text":"exec_command", "status":"completed",
                "input":json!({"cmd":"[IO.File]::WriteAllText('src/a.txt', 'after')"}).to_string(),
                "detail":json!({"exitCode":0}).to_string()
            })).unwrap()];
            assert!(app.open_right_view(&ViewId::new(builtins::SESSION_DATA).unwrap(), window, cx));
            cx.notify();
        });
    });
    draw(cx);
    draw(cx);
    let position = cx
        .debug_bounds("session-data-file-0")
        .expect("command target row")
        .center();
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
    cx.simulate_event(MouseUpEvent {
        position,
        button: MouseButton::Left,
        modifiers: Modifiers::default(),
        click_count: 2,
    });
    draw(cx);
    assert!(cx.debug_bounds("turn-diff-preview").is_none());
    cx.update(|_, cx| {
        let app = app.read(cx);
        let session = app.plugins.session_key().unwrap();
        assert_eq!(app.tool_details.selected(&session), Some("terminal-write"));
    });
}

#[test]
fn python_command_targets_survive_failures_and_reload_without_displacing_known_diffs() {
    let mut command: ChatItem = serde_json::from_value(json!({
        "key":"python-write", "kind":"Tool", "text":"exec_command", "status":"failed",
        "input":json!({"cmd":"@'\nfrom pathlib import Path\nPath('known.txt').write_text('new')\nPath('partial.txt').write_text('new')\nraise RuntimeError('later check')\n'@ | python -"}).to_string(),
        "detail":json!({"exitCode":1}).to_string()
    })).unwrap();
    let first = edit(
        "known",
        "known.txt",
        "update",
        "@@ -1 +1 @@\n-old\n+known\n",
    );
    let messages = vec![first, command.clone()];
    let encoded = serde_json::to_vec(&messages).unwrap();
    let restored: Vec<ChatItem> = serde_json::from_slice(&encoded).unwrap();
    let changes = Changes::collect(&restored, "C:/project");
    assert_eq!(changes.files.len(), 2);
    assert!(!changes.files["known.txt"].uncertain);
    assert!(!changes.files["known.txt"].incomplete);
    assert!(
        changes.files["known.txt"]
            .latest
            .as_ref()
            .unwrap()
            .patch
            .contains("+known")
    );
    assert!(changes.files["partial.txt"].uncertain);
    assert!(changes.files["partial.txt"].latest.is_none());
    assert_eq!(
        changes.files["partial.txt"].command_key.as_deref(),
        Some("python-write")
    );
    assert_eq!(changes.added, 1);
    assert_eq!(changes.removed, 1);
    command.status = "completed".into();
    command.detail = json!({"exitCode":0}).to_string();
    let changes = Changes::collect(
        &[restored[0].clone(), restored[1].clone(), command],
        "C:/project",
    );
    assert!(
        changes
            .files
            .values()
            .all(|f| !f.uncertain && f.incomplete && f.latest.is_none())
    );
}
