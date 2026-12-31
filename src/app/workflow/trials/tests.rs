use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::TestAppContext;
use serde_json::json;
use std::{fs, os::windows::process::CommandExt, prelude::v1::test};

fn git_at(root: &Path, args: &[&str]) {
    let output = std::process::Command::new(git::resolve_git().unwrap())
        .args([
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(root)
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn source(root: &Path) -> WorkItem {
    serde_json::from_value(json!({"id":9,"workspace":root,"title":"Task","goal":"Keep API","sessions":[1],"criteria":[{"id":3,"text":"Keep API stable","done":true,"accepted_at":10}],"status":"Active","archived":false,"created_at":10,"acceptance_revision":4})).unwrap()
}

#[test]
fn parallel_trial_rejects_replaced_requirements_and_does_not_transfer_acceptance() {
    let mut flow = workflow::Workflow::default();
    flow.tasks
        .push(source(&std::env::temp_dir().join("trial-source")));
    let base = git::BranchContext {
        current_ref: Some("refs/heads/main".into()),
        head: Some("a".repeat(40)),
    };
    assert!(Trial::plan(10, &flow.tasks[0], base.clone(), [Provider::Claude; 2]).is_err());
    let plan = Trial::plan(
        10,
        &flow.tasks[0],
        base,
        [Provider::Claude, Provider::Codex],
    )
    .unwrap();
    let task = plan.sides[0].fork_task(plan.source(&flow).unwrap(), 20);
    assert!(
        task.sessions.is_empty()
            && task.criteria[0].accepted_at.is_none()
            && !task.criteria[0].done
    );
    flow.tasks[0].goal = "different".into();
    assert!(plan.source(&flow).is_none());
}

#[gpui_kit::test]
fn parallel_trial_launches_both_isolated_sessions_and_compares_only_clean_commits(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::scoped("en");
    let (host, cx, temp) = fixture(cx, "parallel-trial");
    let repo = temp
        .join(format!(
            "case-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
        .join("repo");
    fs::create_dir_all(&repo).unwrap();
    git_at(&repo, &["init", "-q", "--initial-branch=main"]);
    fs::write(repo.join("a.rs"), "baseline\n").unwrap();
    git_at(&repo, &["add", "a.rs"]);
    git_at(&repo, &["commit", "-qm", "base"]);
    fs::write(repo.join("a.rs"), "private local change\n").unwrap();
    let cancel = AtomicBool::new(false);
    cx.update(|window, cx| {
        host.update(cx, |app, cx| {
            app.startup = None;
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.store.cli.codex_path = Some(temp.join("offline.cmd"));
            app.store.workspaces[0].path = repo.clone();
            app.store.workflow.tasks.push(source(&repo));
            app.git.workspace = Some(repo.clone());
            app.git.repository = Some(git::load_repository(&repo, &cancel).unwrap());
            app.input.update(cx, |input, cx| {
                input.set_value("original draft", window, cx)
            });
            let trial = app
                .plan_trial(9, &repo, [Provider::Claude, Provider::Codex])
                .unwrap();
            app.confirm_trial(trial, window, cx);
        });
        let _ = window.draw(cx);
    });
    cx.simulate_keystrokes("enter");
    cx.update(|window, cx| {
        assert!(host.read(cx).git.operation.is_none());
        let _ = window.draw(cx);
    });
    let point = cx.update(|window, _| {
        assert!(gpui_kit::base::test_support::find(window, &[], &"cancel".into()).is_some());
        gpui_kit::base::test_support::find(window, &[], &"ok".into())
            .unwrap()
            .bounds()
            .center()
    });
    cx.simulate_mouse_down(point, gpui_kit::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(point, gpui_kit::MouseButton::Left, Default::default());
    let trial = cx.update(|window, cx| {
        host.update(cx, |app, cx| {
            let probe = &mut app.git.operation.as_mut().unwrap().probe;
            let result = probe
                .events
                .recv_timeout(Duration::from_secs(40))
                .unwrap()
                .unwrap();
            assert!(result.error.is_none(), "{:?}", result.error);
            let (tx, rx) = std::sync::mpsc::channel();
            probe.events = rx;
            tx.send(Ok(result)).unwrap();
            app.poll_git_actions(window, cx);
            let trial = app.store.workflow.trials[0].clone();
            assert_eq!(trial.revision, 4);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "original draft");
            assert_ne!(trial.sides[0].path, trial.sides[1].path);
            for side in &trial.sides {
                assert!(side.issue.is_none(), "{:?}", side.issue);
                let id = side.session.unwrap().0;
                let session = app.session(id).unwrap();
                assert!(side.matches(session));
                assert_eq!(session.permission, PermissionLevel::WorkspaceWrite);
                assert!(session.messages[0].text.contains("[ ] Keep API stable"));
                let run = &app.session_control.runs[&id];
                assert!(run.pending_save.is_some());
                assert_eq!(run.worktree, side.path);
                assert_eq!(
                    fs::read_to_string(side.path.join("a.rs")).unwrap().trim(),
                    "baseline"
                );
            }
            assert_eq!(app.session_control.runs.len(), 2);
            for run in app.session_control.runs.values_mut() {
                run.cancel();
            }
            app.persistence.flush();
            app.poll_pending_sends(window, cx);
            app.persistence.flush();
            app.writable = false;
            trial
        })
    });
    let a = &trial.sides[0];
    let compare =
        || git::parallel::compare(&repo, &trial.base, &a.path, &a.branch, &cancel).unwrap();
    fs::write(a.path.join("a.rs"), "solution A\n").unwrap();
    let dirty = compare();
    assert_eq!(dirty.blocked, Some(git::parallel::MergeBlock::Pending));
    assert!(dirty.pending.contains("a.rs"));
    let files = |kind| {
        git::load_comparison(&a.path, dirty.request(&trial.base, kind), &cancel)
            .unwrap()
            .files
    };
    assert!(files(git::ComparisonKind::Branches).is_empty());
    assert_eq!(files(git::ComparisonKind::WorkingTree)[0].path, "a.rs");
    fs::write(trial.sides[1].path.join("a.rs"), "solution B\n").unwrap();
    cx.simulate_resize(gpui_kit::size(px(1400.), px(1000.)));
    cx.update(|window, cx| {
        host.update(cx, |app, cx| app.open_trial(trial.id, window, cx));
    });
    cx.run_until_parked();
    let point = cx.update(|window, cx| {
        let _ = window.draw(cx);
        gpui_kit::base::test_support::find(window, &[], &"workflow.trial_files".into())
            .unwrap()
            .bounds()
            .center()
    });
    cx.simulate_mouse_down(point, gpui_kit::MouseButton::Left, Default::default());
    cx.simulate_mouse_up(point, gpui_kit::MouseButton::Left, Default::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        let controls =
            gpui_kit::base::test_support::find_all(window, &[], &"git-diff-refresh".into());
        assert_eq!(controls.len(), 2, "both worktrees have a diff for a.rs");
        assert!(controls[0].bounds().center().x < controls[1].bounds().center().x);
        window.close_dialog(cx);
        host.update(cx, |app, cx| {
            app.writable = true;
            app.session_control.runs.clear();
            cx.notify();
        });
    });
    for selector in ["trial-commit-0", "trial-return"] {
        cx.run_until_parked();
        let point = cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            let _ = window.draw(cx);
            if selector == "trial-return" {
                assert_eq!(
                    host.read(cx).selected_workspace_path().as_ref(),
                    Some(&a.path)
                );
                assert!(host.read(cx).git_navigation_open());
            }
            let element = if selector == "trial-return" {
                "trial-return".into()
            } else {
                ("trial-commit", 0usize).into()
            };
            gpui_kit::base::test_support::find(window, &[], &element)
                .unwrap_or_else(|| panic!("missing {selector}"))
                .bounds()
                .center()
        });
        cx.simulate_mouse_down(point, gpui_kit::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(point, gpui_kit::MouseButton::Left, Default::default());
    }
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert_eq!(
            host.read(cx).selected_workspace_path().as_ref(),
            Some(&repo)
        );
        assert!(window.has_active_dialog(cx));
        window.close_dialog(cx);
        host.update(cx, |app, _| app.writable = false);
    });
    fs::write(trial.sides[1].path.join("a.rs"), "baseline\n").unwrap();
    git_at(&a.path, &["commit", "-qam", "solution A"]);
    assert_eq!(
        compare().blocked,
        Some(git::parallel::MergeBlock::SourceDirty)
    );
    fs::write(repo.join("a.rs"), "baseline\n").unwrap();
    let ready = compare();
    assert!(ready.blocked.is_none() && ready.committed.contains("a.rs"));
    let merge = || {
        let probe = git::OperationProbe::start(
            repo.clone(),
            git::Operation::Branch(Box::new(git::BranchRequest {
                expected: trial.base.clone(),
                selected: Some(ready.branch.clone()),
                action: git::BranchAction::MergeTrial {
                    path: a.path.clone(),
                },
            })),
        );
        probe
            .events
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
            .unwrap()
    };
    fs::write(a.path.join("untracked.txt"), "untracked").unwrap();
    assert_eq!(compare().blocked, Some(git::parallel::MergeBlock::Pending));
    let repository = git::load_repository(&repo, &cancel).unwrap();
    let main = repository
        .branch_info
        .iter()
        .find(|b| b.name == "main")
        .unwrap();
    let requests = ["a", "b"].map(|suffix| git::BranchRequest {
        expected: repository.context.clone(),
        selected: Some(main.clone()),
        action: git::BranchAction::Worktree {
            path: if suffix == "a" {
                a.path.clone()
            } else {
                repo.parent().unwrap().join("other-side")
            },
            new_branch: Some(format!("second/{suffix}")),
        },
    });
    let probe = git::OperationProbe::start_parallel(repo.clone(), 123, requests);
    let result = probe
        .events
        .recv_timeout(Duration::from_secs(30))
        .unwrap()
        .unwrap()
        .parallel
        .unwrap();
    assert!(
        result.paths[0].is_err() && result.paths[1].is_ok(),
        "{:?}",
        result.paths
    );
    assert!(merge().error.is_some(), "changed after opening comparison");
    assert_ne!(trial.base.head.as_ref(), Some(&ready.branch.oid));
    assert_eq!(
        git::load_repository(&repo, &cancel).unwrap().context,
        trial.base
    );
    fs::remove_file(a.path.join("untracked.txt")).unwrap();
    let merged = merge();
    assert!(merged.error.is_none(), "{:?}", merged.error);
    assert_eq!(
        fs::read_to_string(repo.join("a.rs")).unwrap().trim(),
        "solution A"
    );
    assert_eq!(
        fs::read_to_string(trial.sides[1].path.join("a.rs"))
            .unwrap()
            .trim(),
        "baseline"
    );
    assert_eq!(
        compare().blocked,
        Some(git::parallel::MergeBlock::BaseChanged)
    );
}
