use super::{ConduitApp, Store, Workspace, git, git_branches};
use gpui_kit::InputEvent as _;
use gpui_kit::component::Root;
use gpui_kit::{AppContext, Entity, Modifiers, MouseButton, point, px, size};
use gpui_kit::{TestAppContext, VisualTestContext};
use std::{
    path::PathBuf,
    sync::atomic::AtomicBool,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Repo(PathBuf);
impl Repo {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "conduit-branch-view-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        let repo = Self(path);
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.name", "Log Tester"]);
        repo.git(&["config", "user.email", "log@example.invalid"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(repo.0.join("history.txt"), format!("{label}\n")).unwrap();
        repo.git(&["add", "--", "history.txt"]);
        repo.git(&["commit", "-qm", label]);
        repo
    }
    fn git(&self, args: &[&str]) -> String {
        let result = std::process::Command::new(git::resolve_git().unwrap())
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8_lossy(&result.stdout).trim().into()
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.background_executor
        .advance_clock(Duration::from_millis(200));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}
fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let point = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"))
        .center();
    cx.simulate_mouse_move(point, None, Modifiers::default());
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    draw(cx);
}
fn assert_branch_dialog_centered(cx: &mut VisualTestContext, max_width: f32) {
    let dialog = cx.debug_bounds("dialog-0").expect("native branch dialog");
    let viewport = cx.update(|window, _| window.viewport_size());
    let center = dialog.center();
    assert!(
        f32::from(center.x - viewport.width / 2.).abs() <= 2.
            && f32::from(center.y - viewport.height / 2.).abs() <= 2.,
        "branch dialog {dialog:?} must be centered in {viewport:?}"
    );
    assert!(dialog.size.width <= px(max_width));
}
fn assert_commit_visible(cx: &mut VisualTestContext) {
    let panel = cx.debug_bounds("git-log-panel").unwrap();
    let row = cx
        .debug_bounds("git-log-commit-0")
        .expect("loaded history must render a visible commit row");
    let details = cx.debug_bounds("git-log-details").unwrap();
    assert!(
        row.size.width > px(100.),
        "commit row is too narrow: {row:?}"
    );
    assert_eq!(row.size.height, px(30.));
    assert!(
        row.left() >= panel.left() && row.right() <= panel.right() + px(1.),
        "commit row {row:?} is outside panel {panel:?}"
    );
    assert!(
        row.top() >= panel.top() && row.bottom() <= panel.bottom() + px(1.),
        "commit row {row:?} is outside panel {panel:?}"
    );
    assert!(
        row.right() <= details.left() + px(1.) || row.bottom() <= details.top() + px(1.),
        "commit row {row:?} overlaps details {details:?}"
    );
}
fn wait(cx: &mut VisualTestContext, app: &Entity<ConduitApp>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        draw(cx);
        let done = cx.update(|_, cx| {
            app.update(cx, |app, cx| app.poll_branches(cx));
            let app = app.read(cx);
            let view = app.branch_manager.as_ref().unwrap().read(cx);
            !view.loading && !view.details_loading && app.git.branch_probe.is_none()
        });
        if done {
            draw(cx);
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("history did not finish loading");
}

#[gpui_kit::test]
fn branch_push_review_requires_confirmation_and_cancel_keeps_remote_unchanged(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    cx.update(gpui_kit::init);
    let repo = Repo::new("push-review");
    let remote = repo.0.join("remote.git");
    repo.git(&["init", "--bare", "-q", remote.to_str().unwrap()]);
    repo.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    repo.git(&["push", "-u", "origin", "main"]);
    let original = repo.git(&["rev-parse", "HEAD"]);
    std::fs::write(repo.0.join("history.txt"), "reviewed change\n").unwrap();
    repo.git(&["add", "history.txt"]);
    repo.git(&["commit", "-qm", "outgoing commit"]);
    let expected = repo.git(&["rev-parse", "HEAD"]);
    let workspace = repo.0.canonicalize().unwrap();
    let repository = git::load_repository(&workspace, &AtomicBool::new(false)).unwrap();
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let output = slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let store = Store {
                workspaces: vec![Workspace {
                    path: workspace.clone(),
                    sessions: vec![super::super::tests::session()],
                }],
                ..Default::default()
            };
            let mut app = ConduitApp::with_store(window, cx, Ok(store), false, true);
            app.startup = None;
            app.writable = true;
            app.selected_workspace = Some(0);
            app.git.workspace = Some(workspace.clone());
            app.git.repository = Some(repository.clone());
            app
        });
        *output.borrow_mut() = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = slot.borrow().as_ref().unwrap().clone();
    let open = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            app.update(cx, |_, cx| {
                git_branches::open_form(
                    cx.entity(),
                    workspace.clone(),
                    repository.clone(),
                    git::BranchRequest {
                        expected: repository.context.clone(),
                        selected: repository
                            .branch_info
                            .iter()
                            .find(|branch| branch.name == "main")
                            .cloned(),
                        action: git::BranchAction::Checkout,
                    },
                    git_branches::FormKind::Push,
                    window,
                    cx,
                );
            });
        });
        // Before the preview timer runs, keep both detail regions in place.
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert!(cx.debug_bounds("push-files").is_some());
        assert!(cx.debug_bounds("push-message").is_some());
        assert!(cx.debug_bounds("push-files-skeleton").is_some());
        assert!(cx.debug_bounds("push-message-skeleton").is_some());
        let files = cx.debug_bounds("push-files").unwrap();
        let message = cx.debug_bounds("push-message").unwrap();
        assert!(files.size.height > px(20.) && message.size.height > px(20.));
        assert!(files.bottom() <= message.top());
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            draw(cx);
            if cx.debug_bounds("push-file-0").is_some() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "push review did not finish loading"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(cx.debug_bounds("push-commit-0").is_some());
        assert!(cx.debug_bounds("push-message").is_some());
        assert!(cx.debug_bounds("push-files-skeleton").is_none());
        assert!(cx.debug_bounds("push-message-skeleton").is_none());
        assert_eq!(cx.debug_bounds("push-files").unwrap(), files);
        assert_eq!(cx.debug_bounds("push-message").unwrap(), message);
        assert!(cx.update(|_, cx| app.read(cx).git.operation.is_none()));
        assert_eq!(
            repo.git(&["--git-dir", remote.to_str().unwrap(), "rev-parse", "main"]),
            original
        );
    };
    open(cx);
    click(cx, "push-file-0");
    assert!(cx.debug_bounds("git-diff-dialog").is_none());
    let position = cx.debug_bounds("push-file-0").unwrap().center();
    cx.update(|window, cx| {
        window.dispatch_event(
            gpui_kit::MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 2,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        window.dispatch_event(
            gpui_kit::MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Modifiers::default(),
                click_count: 2,
            }
            .to_platform_input(),
            cx,
        );
    });
    draw(cx);
    assert!(cx.debug_bounds("git-diff-dialog").is_some());
    assert!(cx.update(|_, cx| app.read(cx).git.operation.is_none()));
    cx.simulate_keystrokes("escape");
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("git-diff-dialog").is_none());
    assert!(cx.debug_bounds("branch-form").is_some());
    assert!(cx.debug_bounds("push-file-0").is_some());
    click(cx, "branch-form-cancel");
    assert!(cx.debug_bounds("branch-form").is_none());
    open(cx);
    cx.simulate_keystrokes("escape");
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("branch-form").is_none());
    open(cx);
    // Changing the remote invalidates the reviewed target immediately, including Enter.
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("missing-remote");
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(cx.debug_bounds("branch-form").is_some());
    assert!(cx.update(|_, cx| app.read(cx).git.operation.is_none()));
    click(cx, "branch-form-cancel");
    open(cx);
    click(cx, "branch-form-submit");
    assert!(cx.debug_bounds("branch-form").is_none());
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        draw(cx);
        let done = cx.update(|window, cx| {
            app.update(cx, |app, cx| app.poll_git_actions(window, cx));
            app.read(cx).git.operation.is_none()
        });
        if done {
            break;
        }
        assert!(Instant::now() < deadline, "confirmed push did not complete");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        repo.git(&["--git-dir", remote.to_str().unwrap(), "rev-parse", "main"]),
        expected
    );
}

#[gpui_kit::test]
fn branch_update_runs_alongside_a_conversation_on_another_branch(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    cx.update(gpui_kit::init);
    let repo = Repo::new("branch concurrency");
    repo.git(&["branch", "other"]);
    repo.git(&["branch", "--set-upstream-to=main", "other"]);
    repo.git(&["commit", "--allow-empty", "-m", "advance main"]);
    let repository = git::load_repository(&repo.0, &AtomicBool::new(false)).unwrap();
    let request = |name: &str| git::BranchRequest {
        expected: repository.context.clone(),
        selected: repository
            .branch_info
            .iter()
            .find(|b| b.name == name)
            .cloned(),
        action: git::BranchAction::Update { rebase: false },
    };
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let output = slot.clone();
    let (runtime, _sender) = crate::chat_runtime::ChatRuntime::test_channel();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let first = super::super::tests::session();
            let mut second = first.clone();
            second.id = 2;
            let store = Store {
                workspaces: vec![Workspace {
                    path: repo.0.clone(),
                    sessions: vec![first, second],
                }],
                ..Default::default()
            };
            let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
            app.startup = None;
            app.writable = true;
            app.selected_workspace = Some(0);
            // The running conversation still protects main when another chat is selected.
            app.selected_session = Some(2);
            app.git.workspace = Some(repo.0.clone());
            app.git.branch_probe = None;
            app.git.repository = Some(repository.clone());
            app.session_control.runs.insert(
                1,
                super::super::ActiveRun::new(
                    runtime,
                    repo.0.clone(),
                    "turn-0".into(),
                    Default::default(),
                    None,
                    Default::default(),
                ),
            );
            app
        });
        *output.borrow_mut() = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = slot.borrow().as_ref().unwrap().clone();
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert_eq!(
                app.session_control.runs[&1].branch.as_deref(),
                Some("refs/heads/main")
            );
            assert!(!app.start_branch_operation(repo.0.clone(), request("main"), cx));
            let checkout = git::BranchRequest {
                action: git::BranchAction::Checkout,
                ..request("other")
            };
            assert!(!app.start_branch_operation(repo.0.clone(), checkout, cx));
            assert!(app.start_branch_operation(repo.0.clone(), request("other"), cx));
        })
    });
    let wait_for_operation = |cx: &mut VisualTestContext| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let done = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.poll_git_actions(window, cx);
                    app.git.operation.is_none()
                })
            });
            if done {
                break;
            }
            assert!(Instant::now() < deadline, "branch update did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait_for_operation(cx);
    assert_eq!(
        repo.git(&["rev-parse", "other"]),
        repo.git(&["rev-parse", "main"])
    );
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
    let refreshed = git::load_repository(&repo.0, &AtomicBool::new(false)).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |_, cx| {
            let checkout = git::BranchRequest {
                expected: refreshed.context.clone(),
                selected: refreshed
                    .branch_info
                    .iter()
                    .find(|branch| branch.name == "other")
                    .cloned(),
                action: git::BranchAction::Checkout,
            };
            git_branches::open_form(
                cx.entity(),
                repo.0.clone(),
                refreshed,
                checkout,
                git_branches::FormKind::Confirm(git::BranchAction::Checkout),
                window,
                cx,
            );
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("branch-run-warning").is_some());
    assert_eq!(repo.git(&["branch", "--show-current"]), "main");
    click(cx, "branch-form-submit");
    wait_for_operation(cx);
    assert_eq!(repo.git(&["branch", "--show-current"]), "other");
    cx.update(|_, cx| {
        assert!(app.read(cx).session_control.runs.contains_key(&1));
    });
}

#[gpui_kit::test]
fn incoming_badge_follows_current_branch_and_retains_count_after_remote_failure(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    cx.update(gpui_kit::init);
    let repo = Repo::new("incoming client");
    let remote = Repo::new("incoming remote");
    remote.git(&["fetch", repo.0.to_str().unwrap(), "main"]);
    remote.git(&["reset", "--hard", "FETCH_HEAD"]);
    repo.git(&["remote", "add", "origin", remote.0.to_str().unwrap()]);
    repo.git(&["remote", "add", "offline", remote.0.to_str().unwrap()]);
    repo.git(&["fetch", "origin"]);
    repo.git(&["branch", "--set-upstream-to=origin/main", "main"]);
    repo.git(&["branch", "other"]);
    remote.git(&["commit", "--allow-empty", "-m", "incoming"]);
    remote.git(&["branch", "new-remote-branch"]);
    repo.git(&[
        "update-ref",
        "refs/remotes/origin/deleted-remote-branch",
        "HEAD",
    ]);

    let output = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = output.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let store = Store {
                workspaces: vec![Workspace {
                    path: repo.0.clone(),
                    sessions: vec![super::super::tests::session()],
                }],
                ..Default::default()
            };
            let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
            app.startup = None;
            app.selected_workspace = Some(0);
            app.selected_session = Some(1);
            app.git.workspace = Some(repo.0.clone());
            app.git.branch_probe = None;
            app.git.repository =
                Some(git::load_repository(&repo.0, &AtomicBool::new(false)).unwrap());
            app.show_branch_navigation(window, cx);
            app
        });
        *slot.borrow_mut() = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = output.borrow().as_ref().unwrap().clone();
    cx.simulate_resize(size(px(1400.), px(1000.)));
    wait(cx, &app);
    assert!(cx.debug_bounds("git-branch-incoming-0").is_none());
    cx.update(|_, cx| {
        app.update(cx, |app, _| {
            app.store.git.auto_fetch_incoming = true;
            app.defer_background_git(&repo.0);
            app.refresh_branches();
        });
    });
    let wait_for_check = |cx: &mut VisualTestContext, failed| {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            draw(cx);
            let done = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.poll_branches(cx);
                    app.poll_git_actions(window, cx);
                    app.git.branch_probe.is_none()
                        && app.git.operation.is_none()
                        && app.git.incoming_fetch.as_ref().is_some_and(|check| {
                            check.failed == failed && check.last_success.is_some()
                        })
                })
            });
            if done {
                draw(cx);
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("background fetch did not complete (expected failure: {failed})");
    };
    wait(cx, &app);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(
                app.git.operation.is_none(),
                "cooldown must defer automatic fetch"
            );
            assert!(app.git.incoming_fetch.is_none());
            // Expire the idle window without sleeping or changing the fetch interval.
            for until in app.git.background_resume_at.values_mut() {
                *until = Instant::now();
            }
            app.poll_branches(cx);
            assert!(
                app.git.operation.is_none(),
                "open branch controls defer fetch"
            );
            assert!(app.git.incoming_fetch.is_none());
            // Closing the view must resume the due check without another local read.
            app.leave_branch_navigation();
        });
    });
    wait_for_check(cx, false);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| app.show_branch_navigation(window, cx));
    });
    wait(cx, &app);
    cx.update(|_, cx| {
        let repository = app.read(cx).git.repository.as_ref().unwrap();
        assert!(
            repository
                .branch_info
                .iter()
                .any(|branch| branch.name == "origin/new-remote-branch")
        );
        assert!(
            !repository
                .branch_info
                .iter()
                .any(|branch| branch.name == "origin/deleted-remote-branch")
        );
    });
    assert!(cx.debug_bounds("git-branch-incoming-0").is_some());
    assert!(cx.debug_bounds("git-branch-incoming-1").is_none());

    remote.git(&["branch", "-D", "new-remote-branch"]);
    remote.git(&["branch", "after-partial-fetch"]);
    // The first remote fails, but additions and deletions from the next one
    // must still reach the branch list while the failure retains its status.
    repo.git(&["remote", "set-url", "offline", "./missing-remote"]);
    cx.update(|_, cx| {
        app.update(cx, |app, _| {
            app.git.incoming_fetch.as_mut().unwrap().attempted_at -= Duration::from_secs(300);
            app.leave_branch_navigation();
            app.refresh_branches();
        });
    });
    wait_for_check(cx, true);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| app.show_branch_navigation(window, cx));
    });
    wait(cx, &app);
    cx.update(|_, cx| {
        let repository = app.read(cx).git.repository.as_ref().unwrap();
        assert!(
            repository
                .branch_info
                .iter()
                .any(|branch| branch.name == "origin/after-partial-fetch")
        );
        assert!(
            !repository
                .branch_info
                .iter()
                .any(|branch| branch.name == "origin/new-remote-branch")
        );
        let (count, tooltip) = app.read(cx).incoming_commits().unwrap();
        assert_eq!(count, 1);
        assert!(tooltip.contains("origin/main"));
        assert!(tooltip.contains(conduit::i18n::text_static(
            "git_log.tree.incoming_check_failed"
        )));
    });
    assert!(cx.debug_bounds("git-branch-incoming-0").is_some());

    repo.git(&["switch", "other"]);
    cx.update(|_, cx| app.update(cx, |app, _| app.refresh_branches()));
    wait(cx, &app);
    assert!(cx.debug_bounds("git-branch-incoming-0").is_none());
    assert!(cx.debug_bounds("git-branch-incoming-1").is_none());
}

#[gpui_kit::test]
fn branch_manager_navigation_filters_favorites_commit_diff_and_workspace_isolation(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    cx.update(gpui_kit::init);
    let repo = Repo::new("first workspace");
    let other = Repo::new("second workspace");
    repo.git(&["branch", "feat/a"]);
    repo.git(&["branch", "feat/b"]);
    repo.git(&["branch", "feat/ui/panel"]);
    // Seed overlapping remote names directly: newer Git rejects them in `remote add`.
    for remote in ["origin", "origin/team"] {
        repo.git(&[
            "config",
            "--local",
            &format!("remote.{remote}.url"),
            other.0.to_str().unwrap(),
        ]);
        repo.git(&[
            "config",
            "--local",
            &format!("remote.{remote}.fetch"),
            &format!("+refs/heads/*:refs/remotes/{remote}/*"),
        ]);
        repo.git(&[
            "update-ref",
            &format!("refs/remotes/{remote}/feat/a"),
            "feat/a",
        ]);
    }
    std::fs::write(repo.0.join("history.txt"), "updated\n").unwrap();
    repo.git(&["commit", "-qam", "main update"]);
    repo.git(&["tag", "v1"]);
    let output = std::rc::Rc::new(std::cell::RefCell::new(None));
    let slot = output.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let store = Store {
                workspaces: vec![
                    Workspace {
                        path: repo.0.clone(),
                        sessions: vec![super::super::tests::session()],
                    },
                    Workspace {
                        path: other.0.clone(),
                        sessions: vec![],
                    },
                ],
                ..Default::default()
            };
            let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
            app.startup = None;
            app.writable = false;
            app.selected_workspace = Some(0);
            app.selected_session = Some(1);
            app.git.workspace = Some(repo.0.clone());
            app.git.branch_probe = None;
            app.git.repository =
                Some(git::load_repository(&repo.0, &AtomicBool::new(false)).unwrap());
            app.input.update(cx, |input, cx| {
                input.set_value("preserved draft", window, cx)
            });
            app
        });
        *slot.borrow_mut() = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = output.borrow().as_ref().unwrap().clone();
    // Keep all folder targets in view; narrow-window coverage follows below.
    cx.simulate_resize(size(px(1400.), px(1000.)));
    draw(cx);
    let trigger = cx.debug_bounds("git-branch-trigger").unwrap();
    let toolbar = cx.debug_bounds("conversation-toolbar").unwrap();
    assert!(trigger.size.width > px(0.) && trigger.size.height > px(0.));
    assert!(trigger.left() >= toolbar.left() && trigger.right() <= toolbar.right());
    assert!(
        trigger.top() >= toolbar.top() && trigger.bottom() <= toolbar.bottom() + px(1.),
        "branch trigger {trigger:?} is outside toolbar {toolbar:?}"
    );
    click(cx, "git-branch-trigger");
    wait(cx, &app);
    assert!(cx.debug_bounds("git-log-panel").is_some());
    assert!(cx.debug_bounds("git-branch-navigation").is_some());
    assert_commit_visible(cx);
    let manager = cx.update(|_, cx| app.read(cx).branch_manager.clone().unwrap());
    manager.update(cx, |view, cx| {
        assert!(view.interaction.read(cx).local_expanded);
        assert!(!view.interaction.read(cx).remote_expanded);
        assert!(view.collapsed.contains("git-tags-section"));
    });
    // Document shortcuts return to their target instead of leaving the log over it.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.select_document(super::super::files::DocumentTab::Chat(1), window, cx)
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("git-log-panel").is_none());
    click(cx, "git-branch-trigger");
    wait(cx, &app);

    manager.update(cx, |view, _| {
        assert_eq!(view.history.as_ref().unwrap().commits.len(), 2);
        assert!(view.error.is_none());
    });
    click(cx, "git-log-search");
    cx.simulate_input("main update");
    wait(cx, &app);
    manager.update(cx, |view, _| {
        assert_eq!(view.history.as_ref().unwrap().commits.len(), 1)
    });
    cx.simulate_keystrokes("ctrl-a backspace");
    wait(cx, &app);
    // Enlarge the dock so the remote folder clicks land inside its scroll viewport.
    let panel = cx.debug_bounds("branch-bottom-panel").unwrap();
    let start = point(panel.center().x, panel.top() - px(2.));
    let end = point(start.x, px(200.));
    cx.simulate_mouse_move(start, None, Modifiers::default());
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(
        point(start.x, panel.top() + px(10.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(cx);

    // Folding a virtual folder only hides descendants; full refs stay intact.
    assert!(
        cx.debug_bounds("git-branch-folder-refs/heads/feat")
            .is_some()
    );
    assert!(
        cx.debug_bounds("git-branch-folder-refs/heads/feat/ui")
            .is_some()
    );
    assert!(cx.debug_bounds("git-branch-row-1").is_some());
    assert!(cx.debug_bounds("git-branch-row-2").is_some());
    assert!(cx.debug_bounds("git-branch-row-3").is_some());
    let main = cx.debug_bounds("git-branch-row-0").unwrap();
    let folder = cx
        .debug_bounds("git-branch-folder-refs/heads/feat")
        .unwrap();
    assert!(main.top() < folder.top(), "main stays above branch folders");
    let actions = cx.debug_bounds("git-branch-actions-0").unwrap();
    let favorite = cx.debug_bounds("git-branch-favorite-0").unwrap();
    for (row_id, actions_id, favorite_id) in [
        (
            "git-branch-row-1",
            "git-branch-actions-1",
            "git-branch-favorite-1",
        ),
        (
            "git-branch-row-2",
            "git-branch-actions-2",
            "git-branch-favorite-2",
        ),
        (
            "git-branch-row-3",
            "git-branch-actions-3",
            "git-branch-favorite-3",
        ),
    ] {
        let row = cx.debug_bounds(row_id).unwrap();
        let other_actions = cx.debug_bounds(actions_id).unwrap();
        let other_favorite = cx.debug_bounds(favorite_id).unwrap();
        assert_eq!(
            other_actions.right(),
            actions.right(),
            "{row_id}: {row:?}, main: {main:?}"
        );
        assert_eq!(other_favorite.right(), favorite.right());
        assert_eq!(other_actions.size, actions.size);
        assert_eq!(other_favorite.size, favorite.size);
    }
    click(cx, "git-branch-folder-refs/heads/feat/ui");
    assert!(cx.debug_bounds("git-branch-row-3").is_none());
    click(cx, "git-branch-folder-refs/heads/feat");
    assert!(cx.debug_bounds("git-branch-row-1").is_none());
    assert!(cx.debug_bounds("git-branch-row-2").is_none());
    manager.update(cx, |view, _| assert!(view.query.reference.is_none()));

    // The same prefix in different remotes has independent expansion state.
    // A remote name can contain slashes: resolve its longest matching prefix.
    click(cx, "git-branches-remote-section");
    assert!(
        cx.debug_bounds("git-branch-folder-refs/remotes/origin/feat")
            .is_some()
    );
    assert!(
        cx.debug_bounds("git-branch-folder-refs/remotes/origin/team/feat")
            .is_some()
    );
    assert!(
        cx.debug_bounds("git-branch-folder-refs/remotes/origin/team")
            .is_none()
    );
    click(cx, "git-branch-folder-refs/remotes/origin/feat");
    manager.update(cx, |view, _| {
        assert!(
            view.collapsed
                .contains("git-branch-folder-refs/remotes/origin/feat"),
            "remote folder click must collapse it: {:?}",
            view.collapsed
        );
        assert_eq!(
            view.repository.as_ref().unwrap().branch_info[4].full_ref,
            "refs/remotes/origin/feat/a"
        );
    });
    assert!(cx.debug_bounds("git-branch-row-4").is_none());
    assert!(cx.debug_bounds("git-branch-row-5").is_some());
    assert!(cx.debug_bounds("git-branch-row-1").is_none());
    click(cx, "git-branch-row-5");
    wait(cx, &app);
    manager.update(cx, |view, _| {
        assert_eq!(
            view.query.reference.as_deref(),
            Some("refs/remotes/origin/team/feat/a")
        );
    });
    click(cx, "git-log-all-branches");
    wait(cx, &app);

    // Full-path search temporarily reveals collapsed ancestors without losing them.
    click(cx, "git-branch-search");
    cx.simulate_input("FEAT/UI");
    draw(cx);
    assert!(
        cx.debug_bounds("git-branch-folder-refs/heads/feat/ui")
            .is_some()
    );
    assert!(cx.debug_bounds("git-branch-row-3").is_some());
    assert!(cx.debug_bounds("git-branch-row-1").is_none());
    assert!(
        cx.debug_bounds("git-branch-folder-refs/remotes/origin/feat")
            .is_none()
    );
    cx.simulate_keystrokes("ctrl-a backspace");
    draw(cx);
    assert!(cx.debug_bounds("git-branch-row-1").is_none());
    assert!(cx.debug_bounds("git-branch-row-3").is_none());
    assert!(cx.debug_bounds("git-branch-row-4").is_none());
    assert!(cx.debug_bounds("git-branch-row-5").is_some());
    click(cx, "git-branches-remote-section");
    click(cx, "git-branch-folder-refs/heads/feat");
    assert!(cx.debug_bounds("git-branch-row-1").is_some());
    assert!(cx.debug_bounds("git-branch-row-2").is_some());
    assert!(cx.debug_bounds("git-branch-row-3").is_none());

    click(cx, "git-branch-search");
    cx.simulate_input("feat/a");
    draw(cx);
    assert!(cx.debug_bounds("git-branch-row-0").is_none());
    assert!(cx.debug_bounds("git-branch-row-1").is_some());
    click(cx, "git-branch-favorite-1");
    cx.update(|_, cx| {
        assert_eq!(
            app.read(cx).store.git.favorite_branches[&git::repository_scope(&repo.0)],
            vec!["refs/heads/feat/a"]
        )
    });
    click(cx, "git-branch-row-1");
    wait(cx, &app);
    assert_commit_visible(cx);
    manager.update(cx, |view, _| {
        assert_eq!(view.query.reference.as_deref(), Some("refs/heads/feat/a"));
        assert_eq!(view.history.as_ref().unwrap().commits.len(), 1);
    });
    assert_eq!(
        repo.git(&["branch", "--show-current"]),
        "main",
        "selecting the history filter must not check out a branch"
    );
    click(cx, "git-log-file-0");
    assert!(cx.debug_bounds("git-diff-dialog").is_some());
    cx.simulate_keystrokes("escape");
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("git-diff-dialog").is_none());
    // Creating from HEAD stays available when the current branch is hidden by search.
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.writable = true;
            cx.notify();
        })
    });
    draw(cx);
    click(cx, "git-log-new-branch");
    assert!(cx.debug_bounds("branch-form").is_some());
    assert_branch_dialog_centered(cx, 320.);
    // The dialog stays centered after resizing and as validation changes its height.
    cx.simulate_resize(size(px(850.), px(500.)));
    draw(cx);
    assert_branch_dialog_centered(cx, 320.);
    cx.simulate_resize(size(px(1400.), px(1000.)));
    draw(cx);
    // The dialog owns initial input focus and keeps invalid submissions open.
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(cx.debug_bounds("branch-form-error").is_some());
    assert_branch_dialog_centered(cx, 320.);
    cx.simulate_input("draft-branch");
    draw(cx);
    assert!(cx.debug_bounds("branch-form-error").is_none());
    cx.simulate_keystrokes("escape");
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("branch-form").is_none());
    click(cx, "git-log-new-branch");
    assert!(cx.debug_bounds("branch-form").is_some());
    click(cx, "branch-form-cancel");
    draw(cx);
    assert!(cx.debug_bounds("branch-form").is_none());
    click(cx, "git-log-new-branch");
    // Clicking the backdrop dismisses the dialog without activating the filter below.
    click(cx, "git-log-all-branches");
    draw(cx);
    assert!(cx.debug_bounds("branch-form").is_none());
    manager.update(cx, |view, _| {
        assert_eq!(view.query.reference.as_deref(), Some("refs/heads/feat/a"));
    });
    assert!(repo.git(&["branch", "--list", "draft-branch"]).is_empty());
    // The row menu opens the same component while retaining its source branch.
    click(cx, "git-branch-actions-1");
    cx.simulate_keystrokes("down down enter");
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("branch-form").is_some());
    assert_branch_dialog_centered(cx, 320.);
    cx.simulate_input("row-draft");
    click(cx, "branch-form-cancel");
    draw(cx);
    assert!(cx.debug_bounds("branch-form").is_none());
    assert!(repo.git(&["branch", "--list", "row-draft"]).is_empty());
    // Worktree uses the same centered dialog with a compact, inline directory picker.
    cx.update(|window, cx| {
        app.update(cx, |this, cx| {
            let repository = this.git.repository.clone().unwrap();
            let selected = repository
                .branch_info
                .iter()
                .find(|branch| branch.name == "feat/a")
                .cloned();
            let request = git::BranchRequest {
                expected: repository.context.clone(),
                selected,
                action: git::BranchAction::Worktree {
                    path: PathBuf::new(),
                    new_branch: None,
                },
            };
            git_branches::open_form(
                cx.entity(),
                repo.0.canonicalize().unwrap(),
                repository,
                request,
                git_branches::FormKind::Worktree,
                window,
                cx,
            );
        });
    });
    draw(cx);
    assert_branch_dialog_centered(cx, 420.);
    let path_row = cx.debug_bounds("worktree-path-row").unwrap();
    let browse = cx.debug_bounds("worktree-browse").unwrap();
    assert_eq!(path_row.size.height, px(28.));
    assert_eq!(browse.size, size(px(28.), px(28.)));
    assert_eq!(path_row.center().y, browse.center().y);
    assert!(browse.left() > path_row.left() && browse.right() <= path_row.right() + px(1.));
    cx.simulate_resize(size(px(850.), px(500.)));
    draw(cx);
    assert_branch_dialog_centered(cx, 420.);
    cx.simulate_keystrokes("ctrl-a backspace enter");
    draw(cx);
    assert!(cx.debug_bounds("branch-form-error").is_some());
    assert_branch_dialog_centered(cx, 420.);
    cx.simulate_input(&super::super::display_path(&repo.0.join("中文 工作目录")));
    draw(cx);
    assert!(cx.debug_bounds("branch-form-error").is_none());
    cx.simulate_keystrokes("escape");
    draw(cx);
    draw(cx);
    assert!(cx.debug_bounds("branch-form").is_none());
    assert!(!repo.0.join("中文 工作目录").exists());
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.writable = false;
            cx.notify();
        })
    });
    for (width, height) in [(1400., 850.), (850., 500.)] {
        cx.simulate_resize(size(px(width), px(height)));
        draw(cx);
        assert_commit_visible(cx);
        let branch_header = cx.debug_bounds("git-branch-header").unwrap();
        let log_header = cx.debug_bounds("git-log-header").unwrap();
        assert!(branch_header.top() >= log_header.bottom());
        assert_eq!(branch_header.size.height, log_header.size.height);
        assert_eq!(log_header.size.height, px(36.));
        let filters = cx.debug_bounds("git-log-filters").unwrap();
        assert!(filters.size.width >= px(100.));
        assert_eq!(filters.left(), log_header.left() + px(12.));
        for selector in ["git-log-search", "git-log-author", "git-log-path"] {
            let input = cx.debug_bounds(selector).unwrap();
            assert_eq!(input.size.height, px(28.));
            assert!(
                input.top() >= filters.top() + px(2.)
                    && input.bottom() <= filters.bottom() - px(2.),
                "{selector} {input:?} must fit inside {filters:?} without clipping"
            );
        }
        assert_eq!(
            cx.debug_bounds("git-log-author").unwrap().size.width,
            px(104.)
        );
        assert_eq!(
            cx.debug_bounds("git-log-path").unwrap().size.width,
            px(160.)
        );
        for selector in [
            "git-log-search",
            "git-log-author",
            "git-log-path",
            "git-log-date",
            "git-log-new-branch",
            "git-log-fetch",
            "git-branches-refresh",
            "close-branch-panel",
        ] {
            let control = cx.debug_bounds(selector).unwrap();
            assert!(
                control.top() >= log_header.top() && control.bottom() <= log_header.bottom(),
                "{selector} {control:?} must share the single toolbar {log_header:?}"
            );
            if width >= 1400.
                || !selector.starts_with("git-log-")
                || matches!(selector, "git-log-new-branch" | "git-log-fetch")
            {
                assert!(
                    control.left() >= log_header.left()
                        && control.right() <= log_header.right() + px(1.),
                    "{selector} {control:?} must remain inside {log_header:?}"
                );
            }
        }
        let actions = cx.debug_bounds("git-log-new-branch").unwrap();
        assert!(filters.right() <= actions.left());
        let panel = cx.debug_bounds("git-log-panel").unwrap();
        let details = cx.debug_bounds("git-log-details").unwrap();
        assert!(panel.right() <= px(width) + px(1.));
        assert!(
            details.bottom() <= panel.bottom() + px(1.),
            "{details:?} exceeds {panel:?}"
        );
    }
    // Return to a wide viewport before clicking controls beside the detail dock.
    cx.simulate_resize(size(px(1400.), px(1000.)));
    draw(cx);
    // A pending query for the old repository must not replace the new repository's history.
    manager.update(cx, |view, cx| {
        view.collapsed.clear();
        view.interaction.update(cx, |state, _| {
            state.local_expanded = false;
            state.remote_expanded = true;
        });
    });
    click(cx, "git-log-search");
    cx.simulate_input("second workspace");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.selected_workspace = Some(1);
            app.sync_git_workspace(cx);
            cx.notify();
        })
    });
    wait(cx, &app);
    manager.update(cx, |view, cx| {
        assert_eq!(view.workspace.as_ref(), Some(&other.0));
        assert!(view.interaction.read(cx).local_expanded);
        assert!(!view.interaction.read(cx).remote_expanded);
        assert!(view.collapsed.contains("git-tags-section"));
        assert_eq!(
            view.history.as_ref().unwrap().commits[0].subject,
            "second workspace"
        );
        assert!(
            view.details
                .as_ref()
                .unwrap()
                .message
                .contains("second workspace")
        );
    });
    click(cx, "nav-workspaces");
    assert!(cx.debug_bounds("git-log-panel").is_some());
    click(cx, "close-branch-panel");
    assert!(cx.debug_bounds("git-log-panel").is_none());
    cx.update(|_, cx| assert_eq!(app.read(cx).input.read(cx).value(), "preserved draft"));
    cx.update(|window, _| window.remove_window());
    output.borrow_mut().take();
    drop(manager);
    drop(app);
    cx.run_until_parked();
}

#[gpui_kit::test]
fn automatic_staging_resumes_only_after_the_conversation_idle_window(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let repo = Repo::new("idle auto staging");
    std::fs::write(repo.0.join("history.txt"), "edited after the seed\n").unwrap();
    let (app, cx, _) = super::super::queue::tests::fixture(cx, "auto-stage-idle");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.store.workspaces[0].path = repo.0.clone();
            app.git.workspace = Some(repo.0.clone());
            app.git.probe = None;
            app.git.branch_probe = None;
            app.git.repository =
                Some(git::load_repository(&repo.0, &AtomicBool::new(false)).unwrap());
            app.git.snapshot = Some(git::load(&repo.0, &AtomicBool::new(false)).unwrap());
            app.git.auto_stage_after_refresh = true;
            let events = super::super::queue::tests::running(app, 1);
            app.poll_git(window, cx);
            assert!(app.git.operation.is_none());
            assert!(app.git.auto_stage_after_refresh);
            events
                .send(crate::protocol::Event::Finished {
                    error: None,
                    cancelled: false,
                })
                .unwrap();
            app.poll_streams(window, cx);
            assert!(!app.session_control.runs.contains_key(&1));
            // Isolate the staging request from any read refresh scheduled by completion.
            app.git.probe = None;
            app.git.snapshot = Some(git::load(&repo.0, &AtomicBool::new(false)).unwrap());
            app.git.auto_stage_after_refresh = true;
            app.poll_git(window, cx);
            assert!(
                app.git.operation.is_none(),
                "completion must not immediately start staging"
            );
            assert!(app.git.auto_stage_after_refresh);
            assert!(repo.git(&["diff", "--cached", "--name-only"]).is_empty());
            for until in app.git.background_resume_at.values_mut() {
                *until = Instant::now();
            }
            app.poll_git(window, cx);
            assert!(
                app.git
                    .operation
                    .as_ref()
                    .is_some_and(|operation| operation.automatic_stage)
            );
        })
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let done = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.poll_git_actions(window, cx);
                app.git.operation.is_none()
            })
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "automatic staging did not complete"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "history.txt"
    );
}
