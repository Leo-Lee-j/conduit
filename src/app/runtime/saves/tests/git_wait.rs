//! Sends must wait for both persistence and Git cleanup without losing drafts.
use super::*;
use crate::app::GitOperation;
use crate::git::{BranchContext, BranchInfo, OperationProbe, OperationResult, Repository};
use std::path::{Path, PathBuf};

fn hold_git(
    app: &mut ConduitApp,
    path: PathBuf,
    incoming_fetch: bool,
    automatic_stage: bool,
) -> mpsc::Sender<Result<OperationResult, String>> {
    let (sender, events) = mpsc::channel();
    let mut probe = OperationProbe::test_pending(path.clone());
    probe.events = events;
    app.git.operation = Some(GitOperation {
        probe,
        worktree: crate::git::worktree_root(&path),
        draft: String::new(),
        commit_push: None,
        automatic_stage,
        incoming_fetch,
    });
    sender
}

fn repository() -> Repository {
    Repository {
        current: "main".into(),
        detached: false,
        branches: vec![],
        truncated: false,
        upstream: Some("origin/main".into()),
        ahead: 0,
        behind: Some(2),
        context: BranchContext {
            current_ref: Some("refs/heads/main".into()),
            head: Some("tip".into()),
        },
        branch_info: vec![BranchInfo {
            name: "main".into(),
            full_ref: "refs/heads/main".into(),
            oid: "tip".into(),
            remote: false,
            upstream: Some("refs/remotes/origin/main".into()),
            upstream_remote: Some("origin".into()),
            upstream_ref: Some("refs/heads/main".into()),
            occupied: None,
        }],
        integration: None,
        conflicts: vec![],
        remotes: vec!["origin".into()],
    }
}

fn complete_git() -> OperationResult {
    OperationResult {
        retry_completed: false,
        retry_tag: None,
        committed: false,
        message: String::new(),
        error: None,
        worktree_created: None,
        parallel: None,
    }
}

#[gpui_kit::test]
fn automatic_fetch_yields_to_commit_and_branch_navigation(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "git-navigation-yields");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.store.git.auto_fetch_incoming = true;
            app.git.workspace = Some(root.clone());
            app.git.repository = Some(repository());
            for branches in [false, true] {
                app.leave_branch_navigation();
                app.plugins.set_collapsed(true);
                let done = hold_git(app, root.clone(), true, false);
                if branches {
                    app.show_branch_navigation(window, cx);
                } else {
                    app.show_git_navigation(cx);
                }
                let operation = app.git.operation.as_ref().unwrap();
                assert!(operation.probe.cancellation_requested());
                assert!(app.git_write_blocked().is_some(), "wait for worker exit");
                done.send(Err("cancelled for navigation".into())).unwrap();
                app.poll_git_actions(window, cx);
                app.git.branch_probe = None;
                app.poll_branches(cx);
                assert!(
                    app.git.operation.is_none(),
                    "visible controls keep fetch paused"
                );
                assert!(app.git_write_blocked().is_none());

                let done = hold_git(app, root.clone(), false, false);
                if branches {
                    app.show_branch_navigation(window, cx);
                } else {
                    app.activate_git_navigation(cx);
                }
                app.poll_branches(cx);
                assert!(
                    !app.git
                        .operation
                        .as_ref()
                        .unwrap()
                        .probe
                        .cancellation_requested()
                );
                done.send(Ok(complete_git())).unwrap();
                app.poll_git_actions(window, cx);
            }
        });
    });
}

fn launcher(root: &Path, marker_name: &str) -> PathBuf {
    let marker = root.join(marker_name);
    if marker.exists() {
        std::fs::remove_file(&marker).unwrap();
    }
    std::fs::write(
        root.join("offline.cmd"),
        format!("@echo off\r\n> \"%~dp0{marker_name}\" echo launched\r\nexit /b 0\r\n",),
    )
    .unwrap();
    marker
}

fn assert_launched(app: &mut ConduitApp, id: u64, marker: &Path) {
    assert!(app.session_control.runs[&id].pending_save.is_none());
    assert!(matches!(
        app.session_control.runs[&id]
            .runtime
            .events
            .recv_timeout(Duration::from_secs(5))
            .unwrap(),
        Event::Finished { .. }
    ));
    assert!(marker.exists());
    app.session_control.runs.remove(&id);
}

#[gpui_kit::test]
fn automatic_fetch_yields_and_send_waits_for_save_and_verified_exit(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "git-send-two-barriers");
    let attachment = root.join("reference.txt");
    std::fs::write(&attachment, "attachment").unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            for git_first in [false, true] {
                app.session_mut(1).unwrap().messages.clear();
                let marker = launcher(&root, "git-send-launched.txt");
                let (release, snapshot) = hold_save(app);
                let git_done = hold_git(app, root.clone(), true, false);
                let last_success = chrono::Local::now();
                app.store.git.auto_fetch_incoming = true;
                app.git.incoming_fetch = Some(crate::app::git_state::IncomingFetch {
                    workspace: root.clone(),
                    target: repository().incoming_fetch_target().unwrap(),
                    attempted_at: std::time::Instant::now(),
                    last_success: Some(last_success),
                    failed: false,
                });
                app.attach_paths(std::slice::from_ref(&attachment), window, cx);
                app.input
                    .update(cx, |input, cx| input.set_value("send once", window, cx));
                assert!(app.composer_send_blocked().is_none());
                app.send_prompt(window, cx);
                snapshot.recv_timeout(Duration::from_secs(3)).unwrap();
                assert!(
                    app.git
                        .operation
                        .as_ref()
                        .unwrap()
                        .probe
                        .cancellation_requested()
                );
                app.send_prompt(window, cx);
                assert_eq!(app.session(1).unwrap().messages.len(), 1);
                assert!(app.queued_messages.is_empty());
                if git_first {
                    // A fetch that finished just before cancellation still counts as success.
                    git_done.send(Ok(complete_git())).unwrap();
                    app.poll_git_actions(window, cx);
                    app.poll_pending_sends(window, cx);
                } else {
                    release.send(Ok(())).unwrap();
                    finish_save(app, window, cx);
                    // Poll again after consuming the one-shot save acknowledgement.
                    app.poll_pending_sends(window, cx);
                }
                assert!(app.session_control.runs[&1].pending_save.is_some());
                assert!(app.session_control.runs[&1].api_request_started.is_none());
                assert_eq!(app.input.read(cx).value().as_ref(), "send once");
                assert_eq!(app.current_files().unwrap().references.len(), 1);
                assert!(
                    !marker.exists(),
                    "both barriers must finish before launching"
                );
                if git_first {
                    release.send(Ok(())).unwrap();
                    finish_save(app, window, cx);
                } else {
                    git_done.send(Err("cancelled for send".into())).unwrap();
                    app.poll_git_actions(window, cx);
                    let check = app.git.incoming_fetch.as_ref().unwrap();
                    assert!(!check.failed, "yielding is not a failed fetch");
                    assert_eq!(check.last_success, Some(last_success));
                    app.poll_pending_sends(window, cx);
                }
                assert!(app.input.read(cx).value().is_empty());
                assert!(app.current_files().is_none());
                assert_launched(app, 1, &marker);
            }
        })
    });
}

#[gpui_kit::test]
fn git_wait_cancellation_save_failure_and_worker_loss_preserve_unsent_content(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "git-send-failures");
    let file = root.join("attachment.txt");
    std::fs::write(&file, "attachment").unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            for failure in ["cancel", "close", "save", "worker", "read_only"] {
                let marker = launcher(&root, "should-not-launch.txt");
                let (release, snapshot) = hold_save(app);
                let git_done = hold_git(app, root.clone(), true, false);
                app.attach_paths(std::slice::from_ref(&file), window, cx);
                app.input
                    .update(cx, |input, cx| input.set_value("keep me", window, cx));
                app.send_prompt(window, cx);
                snapshot.recv_timeout(Duration::from_secs(3)).unwrap();
                release
                    .send(if failure == "save" {
                        Err("disk full".into())
                    } else {
                        Ok(())
                    })
                    .unwrap();
                finish_save(app, window, cx);
                if failure == "worker" {
                    drop(git_done);
                    app.poll_git_actions(window, cx);
                } else {
                    match failure {
                        "cancel" => app.session_control.runs.get_mut(&1).unwrap().cancel(),
                        "close" => app.closing = true,
                        "read_only" => app.writable = false,
                        _ => {}
                    }
                    app.poll_pending_sends(window, cx);
                    git_done.send(Err("late cancellation".into())).unwrap();
                    app.poll_git_actions(window, cx);
                }
                app.poll_pending_sends(window, cx);
                assert!(app.session_control.runs.is_empty(), "{failure}");
                assert!(app.session(1).unwrap().messages.is_empty());
                assert_eq!(app.input.read(cx).value().as_ref(), "keep me");
                assert_eq!(app.current_files().unwrap().references.len(), 1);
                assert!(!marker.exists());
                assert!(!app.closing);
                app.writable = true;
            }
        })
    });
}

#[gpui_kit::test]
fn automatic_staging_waits_without_cancelling_and_keeps_original_send_target(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "git-send-navigation");
    let marker = launcher(&root, "original-session-launched.txt");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let (release, snapshot) = hold_save(app);
            let git_done = hold_git(app, root.clone(), false, true);
            app.input.update(cx, |input, cx| {
                input.set_value("original message", window, cx)
            });
            app.send_prompt(window, cx);
            snapshot.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(
                !app.git
                    .operation
                    .as_ref()
                    .unwrap()
                    .probe
                    .cancellation_requested()
            );
            release.send(Ok(())).unwrap();
            finish_save(app, window, cx);
            assert!(!marker.exists());
            app.switch(1, Some(2), window, cx);
            app.input
                .update(cx, |input, cx| input.set_value("other draft", window, cx));
            git_done.send(Ok(complete_git())).unwrap();
            app.poll_git_actions(window, cx);
            app.poll_pending_sends(window, cx);
            assert_eq!(app.selected_session, Some(2));
            assert_eq!(app.selected_workspace, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "other draft");
            assert!(app.session(2).unwrap().messages.is_empty());
            assert_eq!(
                app.session(1).unwrap().messages[0].text.as_str(),
                "original message"
            );
            assert_launched(app, 1, &marker);
        })
    });
}

#[gpui_kit::test]
fn manual_git_still_blocks_and_other_repositories_do_not_get_preempted(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "git-send-scope");
    let marker = launcher(&root, "independent-launched.txt");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let manual_done = hold_git(app, root.clone(), false, false);
            app.input.update(cx, |input, cx| {
                input.set_value("manual stays protected", window, cx)
            });
            assert!(app.composer_send_blocked().is_some());
            app.send_prompt(window, cx);
            assert!(app.session_control.runs.is_empty());
            assert!(
                !app.git
                    .operation
                    .as_ref()
                    .unwrap()
                    .probe
                    .cancellation_requested()
            );
            assert_eq!(
                app.input.read(cx).value().as_ref(),
                "manual stays protected"
            );
            manual_done.send(Ok(complete_git())).unwrap();
            app.poll_git_actions(window, cx);
            let other = root.with_file_name("other-git-repository");
            let unrelated = hold_git(app, other, true, false);
            let (release, snapshot) = hold_save(app);
            assert!(app.composer_send_blocked().is_none());
            app.send_prompt(window, cx);
            snapshot.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(
                !app.git
                    .operation
                    .as_ref()
                    .unwrap()
                    .probe
                    .cancellation_requested()
            );
            release.send(Ok(())).unwrap();
            finish_save(app, window, cx);
            assert_launched(app, 1, &marker);
            unrelated.send(Ok(complete_git())).unwrap();
            app.poll_git_actions(window, cx);
        })
    });
}

#[gpui_kit::test]
fn linked_worktree_fetch_yields_and_keeps_the_shared_repository_reserved(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "git-send-linked-worktree");
    let linked = root.join("linked");
    let git = |args: &[&str]| {
        let output = std::process::Command::new(crate::git::resolve_git().unwrap())
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q", "-b", "main"]);
    git(&[
        "-c",
        "user.name=Send Tester",
        "-c",
        "user.email=send@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-qm",
        "seed",
    ]);
    git(&["worktree", "add", "--detach", linked.to_str().unwrap()]);
    assert_ne!(
        crate::git::worktree_root(&root),
        crate::git::worktree_root(&linked)
    );
    assert_eq!(
        crate::git::repository_scope(&root),
        crate::git::repository_scope(&linked)
    );
    let marker = launcher(&root, "linked-launched.txt");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let (release, snapshot) = hold_save(app);
            let git_done = hold_git(app, linked.clone(), true, false);
            app.input.update(cx, |input, cx| {
                input.set_value("shared repository", window, cx)
            });
            assert!(app.composer_send_blocked().is_none());
            app.send_prompt(window, cx);
            snapshot.recv_timeout(Duration::from_secs(3)).unwrap();
            assert!(
                app.git
                    .operation
                    .as_ref()
                    .unwrap()
                    .probe
                    .cancellation_requested()
            );
            assert!(app.worktree_has_runs(&linked));
            release.send(Ok(())).unwrap();
            finish_save(app, window, cx);
            assert!(!marker.exists());
            git_done
                .send(Err("cancelled for linked worktree send".into()))
                .unwrap();
            app.poll_git_actions(window, cx);
            app.poll_pending_sends(window, cx);
            assert_launched(app, 1, &marker);
        })
    });
}
