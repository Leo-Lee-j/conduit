// Included in the existing real-repository fixture module.
fn branch_request(repo: &TestRepository, name: &str, action: BranchAction) -> BranchRequest {
    let metadata = repo.metadata();
    BranchRequest {
        expected: metadata.context,
        selected: Some(
            metadata
                .branch_info
                .into_iter()
                .find(|b| b.name == name)
                .unwrap(),
        ),
        action,
    }
}

fn branch_run(repo: &TestRepository, name: &str, action: BranchAction) -> OperationResult {
    operate(
        &repo.path,
        Operation::Branch(Box::new(branch_request(repo, name, action))),
        &AtomicBool::new(false),
    )
}

fn seeded_branch_repo() -> TestRepository {
    let repo = TestRepository::new().expect("Git is required for branch integration tests");
    repo.stage("base\n");
    assert!(repo.commit("seed", false).committed);
    repo
}

#[test]
fn branch_operations_only_block_runs_on_affected_branches_or_worktrees() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["branch", "other"]);
    for action in [
        BranchAction::Update { rebase: false },
        BranchAction::Rename("renamed".into()),
        BranchAction::Delete,
        BranchAction::Track(None),
        BranchAction::Push {
            remote: "origin".into(),
            destination: "other".into(),
            set_upstream: true,
        },
        BranchAction::Create {
            name: "new".into(),
            checkout: false,
        },
        BranchAction::Worktree {
            path: repo.path.join("linked"),
            new_branch: Some("new".into()),
        },
    ] {
        let request = branch_request(&repo, "other", action);
        assert!(
            request
                .run_conflict(&repo.path, &repo.path, Some("refs/heads/main"))
                .is_none(),
            "{:?}",
            request.action
        );
        assert_eq!(
            request.run_conflict(&repo.path, &repo.path, None).is_some(),
            !matches!(
                request.action,
                BranchAction::Push { .. }
                    | BranchAction::Create { .. }
                    | BranchAction::Worktree { .. }
            ),
            "{:?}",
            request.action
        );
    }
    for action in [
        BranchAction::Checkout,
        BranchAction::CheckoutUpdate { rebase: false },
        BranchAction::CheckoutRebase,
        BranchAction::Merge,
        BranchAction::Rebase,
        BranchAction::Create {
            name: "new".into(),
            checkout: true,
        },
    ] {
        let request = branch_request(&repo, "other", action);
        assert_eq!(
            request.run_conflict(&repo.path, &repo.path, Some("refs/heads/main")),
            Some(RunConflict::Confirm),
            "{:?}",
            request.action
        );
    }
    for action in [
        BranchAction::Update { rebase: false },
        BranchAction::Rename("renamed".into()),
        BranchAction::Track(None),
    ] {
        assert!(
            branch_request(&repo, "main", action)
                .run_conflict(&repo.path, &repo.path, Some("refs/heads/main"))
                .is_some()
        );
    }
    let request = branch_request(&repo, "other", BranchAction::Rename("main".into()));
    assert!(
        request
            .run_conflict(&repo.path, &repo.path, Some("refs/heads/main"))
            .is_some()
    );
    let request = branch_request(
        &repo,
        "other",
        BranchAction::Push {
            remote: ".".into(),
            destination: "main".into(),
            set_upstream: false,
        },
    );
    assert!(
        request
            .run_conflict(&repo.path, &repo.path, Some("refs/heads/main"))
            .is_some()
    );
    for action in [
        BranchAction::Fetch,
        BranchAction::Push {
            remote: "origin".into(),
            destination: "main".into(),
            set_upstream: true,
        },
    ] {
        let request = branch_request(&repo, "main", action);
        assert_eq!(
            request.run_conflict(&repo.path, &repo.path, Some("refs/heads/main")),
            None
        );
    }
    let unrelated = seeded_branch_repo();
    assert!(
        request
            .run_conflict(&repo.path, &unrelated.path, Some("refs/heads/main"))
            .is_none()
    );
}

#[test]
fn branch_run_scope_resolves_linked_worktrees_and_workspace_aliases() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    let linked = repo.path.join("linked");
    repo.run(&["worktree", "add", "-b", "other", linked.to_str().unwrap()]);
    assert_eq!(
        worktree_branch(&repo.path).as_deref(),
        Some("refs/heads/main")
    );
    assert_eq!(
        worktree_branch(&linked).as_deref(),
        Some("refs/heads/other")
    );
    let request = branch_request(&repo, "main", BranchAction::Update { rebase: false });
    assert!(
        request
            .run_conflict(&repo.path, &linked, Some("refs/heads/other"))
            .is_none()
    );
    let request = branch_request(&repo, "other", BranchAction::Update { rebase: false });
    assert!(
        request
            .run_conflict(&repo.path, &linked, Some("refs/heads/other"))
            .is_some()
    );
    std::fs::create_dir(repo.path.join("alias")).unwrap();
    let request = branch_request(&repo, "other", BranchAction::Checkout);
    assert!(
        request
            .run_conflict(
                &repo.path.join("alias/.."),
                &repo.path,
                Some("refs/heads/main")
            )
            .is_some()
    );
    repo.run(&["switch", "--detach"]);
    assert_eq!(worktree_branch(&repo.path), None);
}

fn assert_branch_ok(result: OperationResult) -> OperationResult {
    assert!(result.error.is_none(), "{result:?}");
    result
}

#[test]
fn branch_create_switch_rename_track_delete_and_validate_names() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    for name in ["-bad", "bad..name", "bad name", "", "@{-1}"] {
        assert!(
            branch_run(
                &repo,
                "main",
                BranchAction::Create {
                    name: name.into(),
                    checkout: false
                }
            )
            .error
            .is_some(),
            "{name}"
        );
    }
    assert_branch_ok(branch_run(
        &repo,
        "main",
        BranchAction::Create {
            name: "feature/中文".into(),
            checkout: true,
        },
    ));
    assert_eq!(repo.metadata().current, "feature/中文");
    assert_branch_ok(branch_run(
        &repo,
        "feature/中文",
        BranchAction::Rename("feature/renamed".into()),
    ));
    assert!(
        branch_run(&repo, "feature/renamed", BranchAction::Delete)
            .error
            .is_some()
    );
    assert_branch_ok(branch_run(&repo, "main", BranchAction::Checkout));
    repo.seed_remote();
    assert_branch_ok(branch_run(
        &repo,
        "feature/renamed",
        BranchAction::Track(Some("refs/remotes/origin/main".into())),
    ));
    assert_eq!(
        repo.metadata()
            .branch_info
            .iter()
            .find(|b| b.name == "feature/renamed")
            .unwrap()
            .upstream
            .as_deref(),
        Some("refs/remotes/origin/main")
    );
    assert_branch_ok(branch_run(
        &repo,
        "feature/renamed",
        BranchAction::Track(None),
    ));
    assert_branch_ok(branch_run(&repo, "feature/renamed", BranchAction::Delete));
    assert!(
        !repo
            .metadata()
            .branches
            .iter()
            .any(|b| b.name == "feature/renamed")
    );
}

#[test]
fn branch_mutations_reject_stale_head_ref_upstream_and_cancel() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["branch", "other"]);
    let request = branch_request(&repo, "other", BranchAction::Delete);
    repo.stage("new\n");
    assert!(repo.commit("advance main", false).committed);
    assert!(
        operate(
            &repo.path,
            Operation::Branch(Box::new(request)),
            &AtomicBool::new(false)
        )
        .error
        .unwrap()
        .contains("HEAD")
    );
    let request = branch_request(&repo, "other", BranchAction::Delete);
    repo.run(&["branch", "-f", "other", "main"]);
    assert!(
        operate(
            &repo.path,
            Operation::Branch(Box::new(request)),
            &AtomicBool::new(false)
        )
        .error
        .is_some()
    );
    repo.seed_remote();
    let request = branch_request(&repo, "other", BranchAction::Delete);
    repo.run(&["branch", "--set-upstream-to=origin/main", "other"]);
    assert!(
        operate(
            &repo.path,
            Operation::Branch(Box::new(request)),
            &AtomicBool::new(false)
        )
        .error
        .is_some()
    );
    let request = branch_request(&repo, "other", BranchAction::Delete);
    assert!(
        operate(
            &repo.path,
            Operation::Branch(Box::new(request)),
            &AtomicBool::new(true)
        )
        .error
        .is_some()
    );
    assert!(repo.metadata().branches.iter().any(|b| b.name == "other"));
}

#[test]
fn checkout_preserves_local_edits_and_refuses_overwrite() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["branch", "other"]);
    std::fs::write(repo.path.join("tracked.txt"), "local\n").unwrap();
    assert_branch_ok(branch_run(&repo, "other", BranchAction::Checkout));
    assert_eq!(
        std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
        "local\n"
    );
    repo.run(&["restore", "tracked.txt"]);
    repo.stage("other\n");
    assert!(repo.commit("other change", false).committed);
    assert_branch_ok(branch_run(&repo, "main", BranchAction::Checkout));
    std::fs::write(repo.path.join("tracked.txt"), "private\n").unwrap();
    assert!(
        branch_run(&repo, "other", BranchAction::Checkout)
            .error
            .is_some()
    );
    assert_eq!(repo.metadata().current, "main");
    assert_eq!(
        std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
        "private\n"
    );
}

#[test]
fn remote_checkout_creates_tracking_branch_and_rejects_local_collision() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.seed_remote();
    repo.run(&["push", "origin", "main:feature/test"]);
    assert_branch_ok(branch_run(
        &repo,
        "origin/feature/test",
        BranchAction::Checkout,
    ));
    assert_eq!(repo.metadata().current, "feature/test");
    assert_eq!(
        repo.metadata().upstream.as_deref(),
        Some("origin/feature/test")
    );
    assert_branch_ok(branch_run(&repo, "main", BranchAction::Checkout));
    assert!(
        branch_run(&repo, "origin/feature/test", BranchAction::Checkout)
            .error
            .is_some()
    );
    assert_eq!(repo.metadata().current, "main");
}

#[test]
fn push_selected_branch_uses_its_tip_instead_of_current_head() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    let remote = repo.seed_remote();
    repo.run(&["branch", "other"]);
    let other_tip = repo.run(&["rev-parse", "other"]).trim().to_string();
    repo.stage("main advanced\n");
    assert!(repo.commit("advance main", false).committed);
    assert_branch_ok(branch_run(
        &repo,
        "other",
        BranchAction::Push {
            remote: "origin".into(),
            destination: "feature/destination".into(),
            set_upstream: true,
        },
    ));
    let remote_tip = repo.run(&[
        "--git-dir",
        remote.to_str().unwrap(),
        "rev-parse",
        "refs/heads/feature/destination",
    ]);
    assert_eq!(remote_tip.trim(), other_tip);
    assert_eq!(repo.metadata().current, "main");
    assert_eq!(
        repo.metadata()
            .branch_info
            .iter()
            .find(|b| b.name == "other")
            .unwrap()
            .upstream
            .as_deref(),
        Some("refs/remotes/origin/feature/destination")
    );
}

#[test]
fn worktree_creation_reports_path_and_enforces_shared_branch_occupancy() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    let linked = std::fs::canonicalize(&repo.path).unwrap().join("linked");
    let result = assert_branch_ok(branch_run(
        &repo,
        "main",
        BranchAction::Worktree {
            path: linked.clone(),
            new_branch: Some("linked-branch".into()),
        },
    ));
    assert_eq!(
        result.worktree_created,
        Some(std::fs::canonicalize(&linked).unwrap())
    );
    assert_eq!(repository_scope(&repo.path), repository_scope(&linked));
    assert_ne!(worktree_root(&repo.path), worktree_root(&linked));
    for action in [
        BranchAction::Checkout,
        BranchAction::Rename("oops".into()),
        BranchAction::Delete,
    ] {
        assert!(branch_run(&repo, "linked-branch", action).error.is_some());
    }
    assert!(
        branch_run(
            &repo,
            "main",
            BranchAction::Worktree {
                path: repo.path.join("second"),
                new_branch: None
            }
        )
        .error
        .is_some()
    );
    repo.run(&["worktree", "remove", linked.to_str().unwrap()]);
    assert_branch_ok(branch_run(&repo, "linked-branch", BranchAction::Delete));
}

#[test]
fn branch_compare_tracks_final_content_unique_commits_and_worktree_from_subdirectory() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["branch", "other"]);
    repo.stage("main changed\n");
    assert!(repo.commit("main only", false).committed);
    let sub = repo.path.join("src");
    std::fs::create_dir(&sub).unwrap();
    let metadata = repo.metadata();
    let mut request = ComparisonRequest {
        selected: metadata
            .branch_info
            .iter()
            .find(|b| b.name == "other")
            .unwrap()
            .clone(),
        expected: metadata.context,
        kind: ComparisonKind::Branches,
    };
    let comparison = load_comparison(&sub, request.clone(), &AtomicBool::new(false)).unwrap();
    assert_eq!(comparison.files.len(), 1);
    assert!(comparison.commits.contains(">") && comparison.commits.contains("main only"));
    let diff = load_comparison_diff(
        &sub,
        &request,
        &comparison.files[0],
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(diff.patch.contains("-base") && diff.patch.contains("+main changed"));
    std::fs::write(repo.path.join("untracked.txt"), "private\n").unwrap();
    std::fs::write(repo.path.join("tracked.txt"), "working\n").unwrap();
    request.kind = ComparisonKind::WorkingTree;
    let comparison = load_comparison(&sub, request.clone(), &AtomicBool::new(false)).unwrap();
    assert!(
        comparison
            .files
            .iter()
            .any(|file| file.path == "untracked.txt")
    );
    let diff = load_comparison_diff(
        &sub,
        &request,
        comparison
            .files
            .iter()
            .find(|f| f.path == "tracked.txt")
            .unwrap(),
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(diff.patch.contains("-base") && diff.patch.contains("+working"));
    let file = comparison
        .files
        .iter()
        .find(|f| f.path == "untracked.txt")
        .unwrap();
    assert!(
        load_comparison_diff(&sub, &request, file, &AtomicBool::new(false))
            .unwrap()
            .patch
            .contains("+private")
    );
    assert_eq!(
        std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
        "working\n"
    );
}

#[test]
fn merge_conflict_is_detected_blocks_mutations_and_can_abort_or_continue() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["switch", "-c", "other"]);
    repo.stage("other\n");
    assert!(repo.commit("other", false).committed);
    repo.run(&["switch", "main"]);
    repo.stage("main\n");
    assert!(repo.commit("main", false).committed);
    let original = repo.run(&["rev-parse", "HEAD"]);
    let result = branch_run(&repo, "other", BranchAction::Merge);
    assert!(result.error.is_some(), "{result:?}");
    assert_eq!(result.message, "将分支 other 合并到分支 main 未完成");
    assert_eq!(repo.metadata().integration, Some(IntegrationState::Merge));
    assert_eq!(repo.metadata().conflicts, vec!["tracked.txt"]);
    assert!(
        branch_run(&repo, "other", BranchAction::Checkout)
            .error
            .is_some()
    );
    assert!(repo.commit("wrong commit route", false).error.is_some());
    let recover = |action| {
        operate(
            &repo.path,
            Operation::Branch(Box::new(BranchRequest {
                expected: repo.metadata().context,
                selected: None,
                action,
            })),
            &AtomicBool::new(false),
        )
    };
    assert!(
        recover(BranchAction::Continue(IntegrationState::Merge))
            .error
            .is_some()
    );
    assert_branch_ok(recover(BranchAction::Abort(IntegrationState::Merge)));
    assert_eq!(repo.run(&["rev-parse", "HEAD"]), original);
    assert!(
        branch_run(&repo, "other", BranchAction::Merge)
            .error
            .is_some()
    );
    repo.stage("resolved\n");
    assert_branch_ok(recover(BranchAction::Continue(IntegrationState::Merge)));
    let result = assert_branch_ok(branch_run(&repo, "other", BranchAction::Merge));
    assert_eq!(result.message, "已将分支 other 合并到分支 main");
    assert_eq!(repo.metadata().integration, None);
    assert_eq!(
        repo.run(&["rev-list", "--parents", "-n", "1", "HEAD"])
            .split_whitespace()
            .count(),
        3
    );
}

#[test]
fn checkout_rebase_uses_original_current_branch_and_reports_conflict_after_checkout() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["branch", "other"]);
    repo.stage("main\n");
    assert!(repo.commit("main", false).committed);
    let result = assert_branch_ok(branch_run(&repo, "other", BranchAction::CheckoutRebase));
    assert_eq!(result.message, "已切换到 other，并将其变基到 main");
    assert_eq!(repo.metadata().current, "other");
    assert_eq!(
        repo.run(&["rev-parse", "HEAD"]),
        repo.run(&["rev-parse", "main"])
    );
    repo.stage("other\n");
    assert!(repo.commit("other", false).committed);
    repo.run(&["switch", "main"]);
    repo.stage("main2\n");
    assert!(repo.commit("main2", false).committed);
    let result = branch_run(&repo, "other", BranchAction::CheckoutRebase);
    assert_eq!(result.message, "已切换到 other；变基到 main 未完成");
    assert!(result.error.is_some());
    assert_eq!(repo.metadata().integration, Some(IntegrationState::Rebase));
    let request = BranchRequest {
        expected: repo.metadata().context,
        selected: None,
        action: BranchAction::Abort(IntegrationState::Rebase),
    };
    assert_branch_ok(operate(
        &repo.path,
        Operation::Branch(Box::new(request)),
        &AtomicBool::new(false),
    ));
    assert_eq!(repo.metadata().current, "other");
}

#[test]
fn rebase_conflict_can_continue_after_external_resolution() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["switch", "-c", "other"]);
    repo.stage("other\n");
    assert!(repo.commit("other", false).committed);
    repo.run(&["switch", "main"]);
    repo.stage("main\n");
    assert!(repo.commit("main", false).committed);
    let result = branch_run(&repo, "other", BranchAction::Rebase);
    assert!(result.error.is_some());
    assert_eq!(result.message, "将分支 main 变基到 other 未完成");
    assert_eq!(repo.metadata().integration, Some(IntegrationState::Rebase));
    repo.stage("resolved\n");
    let request = BranchRequest {
        expected: repo.metadata().context,
        selected: None,
        action: BranchAction::Continue(IntegrationState::Rebase),
    };
    assert_branch_ok(operate(
        &repo.path,
        Operation::Branch(Box::new(request)),
        &AtomicBool::new(false),
    ));
    assert_eq!(repo.metadata().current, "main");
    assert_eq!(repo.metadata().integration, None);
    repo.run(&["merge-base", "--is-ancestor", "other", "main"]);
    let result = assert_branch_ok(branch_run(&repo, "other", BranchAction::Rebase));
    assert_eq!(result.message, "已将分支 main 变基到 other");
}

#[test]
fn integration_refuses_dirty_files_and_delete_refuses_unmerged_tip() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["switch", "-c", "other"]);
    repo.stage("other\n");
    assert!(repo.commit("other", false).committed);
    repo.run(&["switch", "main"]);
    std::fs::write(repo.path.join("tracked.txt"), "private\n").unwrap();
    for action in [
        BranchAction::Merge,
        BranchAction::Rebase,
        BranchAction::CheckoutRebase,
    ] {
        assert!(branch_run(&repo, "other", action).error.is_some());
        assert_eq!(repo.metadata().current, "main");
        assert_eq!(
            std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
            "private\n"
        );
    }
    assert!(
        branch_run(&repo, "other", BranchAction::Delete)
            .error
            .is_some()
    );
}

#[test]
fn update_fetches_and_fast_forwards_noncurrent_branch_without_checkout() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    let remote = repo.seed_remote();
    repo.run(&["branch", "--track", "other", "origin/main"]);
    let clone = repo.path.join("clone");
    repo.run(&[
        "clone",
        "-q",
        remote.to_str().unwrap(),
        clone.to_str().unwrap(),
    ]);
    std::fs::write(clone.join("upstream.txt"), "upstream\n").unwrap();
    repo.run(&["-C", clone.to_str().unwrap(), "add", "upstream.txt"]);
    repo.run(&[
        "-C",
        clone.to_str().unwrap(),
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.invalid",
        "-c",
        "commit.gpgSign=false",
        "commit",
        "-qm",
        "remote change",
    ]);
    repo.run(&["-C", clone.to_str().unwrap(), "push", "-q"]);
    let main = repo.run(&["rev-parse", "main"]);
    let other = repo.run(&["rev-parse", "other"]);
    let ref_lock = repo.path.join(".git/refs/heads/other.lock");
    std::fs::write(&ref_lock, "external ref writer").unwrap();
    let result = branch_run(&repo, "other", BranchAction::Update { rebase: true });
    let error = result.error.unwrap();
    assert!(error.contains("Git 锁文件已存在"), "{error}");
    assert!(error.contains("other.lock"), "{error}");
    assert_eq!(repo.run(&["rev-parse", "other"]), other);
    assert_eq!(
        std::fs::read_to_string(&ref_lock).unwrap(),
        "external ref writer"
    );
    std::fs::remove_file(ref_lock).unwrap();
    let result = assert_branch_ok(branch_run(
        &repo,
        "other",
        BranchAction::Update { rebase: true },
    ));
    assert_eq!(result.message, "已从上游 origin/main 更新分支 other");
    assert_eq!(repo.metadata().current, "main");
    assert_eq!(repo.run(&["rev-parse", "main"]), main);
    assert_eq!(
        repo.run(&["rev-parse", "other"]),
        repo.run(&["rev-parse", "origin/main"])
    );
    let index = repo.path.join(".git/index");
    let index_before = std::fs::read(&index).unwrap();
    let index_lock = index.with_file_name("index.lock");
    std::fs::write(&index_lock, "external index writer").unwrap();
    let result = branch_run(&repo, "main", BranchAction::Update { rebase: false });
    let error = result.error.unwrap();
    assert!(error.contains("Git 锁文件已存在"), "{error}");
    assert!(error.contains("index.lock"), "{error}");
    assert_eq!(repo.run(&["rev-parse", "main"]), main);
    assert_eq!(std::fs::read(&index).unwrap(), index_before);
    assert_eq!(
        std::fs::read_to_string(&index_lock).unwrap(),
        "external index writer"
    );
    assert!(!repo.path.join("upstream.txt").exists());
    std::fs::remove_file(index_lock).unwrap();
    assert_branch_ok(branch_run(
        &repo,
        "main",
        BranchAction::Update { rebase: false },
    ));
    assert!(repo.path.join("upstream.txt").exists());
    assert_eq!(
        repo.run(&["rev-parse", "HEAD"]),
        repo.run(&["rev-parse", "other"])
    );
    let result = assert_branch_ok(branch_run(
        &repo,
        "other",
        BranchAction::CheckoutUpdate { rebase: false },
    ));
    assert_eq!(
        result.message,
        "已切换到 other，并从上游 origin/main 更新该分支"
    );
}

#[test]
fn checkout_update_partial_failure_keeps_new_branch_and_reports_it() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["branch", "other"]);
    let result = branch_run(
        &repo,
        "other",
        BranchAction::CheckoutUpdate { rebase: false },
    );
    assert!(
        result.error.is_some() && result.message.contains("已切换到 other"),
        "{result:?}"
    );
    assert_eq!(repo.metadata().current, "other");
}

#[test]
fn update_noncurrent_ahead_branch_keeps_its_commits_and_rejects_divergence() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.seed_remote();
    repo.run(&["switch", "-c", "other", "--track", "origin/main"]);
    repo.stage("other\n");
    assert!(repo.commit("other", false).committed);
    let other = repo.run(&["rev-parse", "other"]);
    repo.run(&["switch", "main"]);
    assert_branch_ok(branch_run(
        &repo,
        "other",
        BranchAction::Update { rebase: false },
    ));
    assert_eq!(repo.run(&["rev-parse", "other"]), other);
    repo.stage("main\n");
    assert!(repo.commit("main", false).committed);
    repo.run(&["push", "-q"]);
    let result = branch_run(&repo, "other", BranchAction::Update { rebase: true });
    assert!(result.error.is_some());
    assert_eq!(result.message, "从上游 origin/main 更新分支 other 未完成");
    assert_eq!(repo.run(&["rev-parse", "other"]), other);
    assert_eq!(repo.metadata().current, "main");
    let result = branch_run(
        &repo,
        "other",
        BranchAction::CheckoutUpdate { rebase: false },
    );
    assert!(result.error.is_some());
    assert_eq!(
        result.message,
        "已切换到 other；从上游 origin/main 更新该分支未完成"
    );
}

#[test]
fn current_branch_update_respects_merge_or_rebase_choice_on_divergence() {
    let _locale = crate::test_support::chinese();
    for rebase in [false, true] {
        let repo = seeded_branch_repo();
        repo.seed_remote();
        repo.run(&["switch", "-c", "other"]);
        std::fs::write(repo.path.join("upstream.txt"), "upstream\n").unwrap();
        repo.run(&["add", "upstream.txt"]);
        assert!(repo.commit("upstream", false).committed);
        repo.run(&["push", "origin", "other:main"]);
        repo.run(&["switch", "main"]);
        std::fs::write(repo.path.join("local.txt"), "local\n").unwrap();
        repo.run(&["add", "local.txt"]);
        assert!(repo.commit("local", false).committed);
        assert_branch_ok(branch_run(&repo, "main", BranchAction::Update { rebase }));
        assert!(repo.path.join("local.txt").exists() && repo.path.join("upstream.txt").exists());
        let parents = repo.run(&["rev-list", "--parents", "-n", "1", "HEAD"]);
        assert_eq!(
            parents.split_whitespace().count(),
            if rebase { 2 } else { 3 }
        );
        assert_eq!(repo.metadata().current, "main");
        assert_eq!(repo.metadata().integration, None);
    }
}

#[test]
fn worktree_comparison_reads_recreated_untracked_file_against_selected_branch() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    repo.run(&["branch", "other"]);
    repo.run(&["rm", "tracked.txt"]);
    assert!(repo.commit("delete", false).committed);
    std::fs::write(repo.path.join("tracked.txt"), "recreated\n").unwrap();
    let metadata = repo.metadata();
    let request = ComparisonRequest {
        selected: metadata
            .branch_info
            .iter()
            .find(|b| b.name == "other")
            .unwrap()
            .clone(),
        expected: metadata.context,
        kind: ComparisonKind::WorkingTree,
    };
    let comparison = load_comparison(&repo.path, request.clone(), &AtomicBool::new(false)).unwrap();
    let file = comparison
        .files
        .iter()
        .find(|file| file.path == "tracked.txt")
        .unwrap();
    assert_eq!(file.kind(), ChangeKind::Modified);
    let diff = load_comparison_diff(&repo.path, &request, file, &AtomicBool::new(false)).unwrap();
    assert!(
        diff.patch.contains("-base") && diff.patch.contains("+recreated"),
        "{}",
        diff.patch
    );
    assert!(!diff.patch.contains("conduit-compare-"));
    assert!(
        repo.run(&["status", "--porcelain"])
            .contains("?? tracked.txt")
    );
}

#[test]
fn incoming_fetch_syncs_remote_branches_and_counts_divergence() {
    let repo = seeded_branch_repo();
    let remote = repo.seed_remote();
    repo.run(&["update-ref", "refs/remotes/origin/keep", "HEAD"]);
    repo.run(&["config", "fetch.prune", "true"]);
    repo.run(&["config", "fetch.pruneTags", "true"]);
    repo.run(&["tag", "local-only"]);
    let writer = seeded_branch_repo();
    writer.run(&["fetch", remote.to_str().unwrap(), "main"]);
    writer.run(&["reset", "--hard", "FETCH_HEAD"]);
    writer.run(&["commit", "--allow-empty", "-m", "first remote commit"]);
    writer.run(&["commit", "--allow-empty", "-m", "second remote commit"]);
    writer.run(&["tag", "remote-only"]);
    writer.run(&[
        "push",
        remote.to_str().unwrap(),
        "HEAD:main",
        "HEAD:other",
        "refs/tags/remote-only",
    ]);
    let original = repo.metadata();
    assert_eq!((original.ahead, original.behind), (0, Some(0)));
    let target = original.incoming_fetch_target().unwrap();
    let fetch_head = repo.path.join(".git/FETCH_HEAD");
    std::fs::write(&fetch_head, "sentinel\n").unwrap();
    let cancel = AtomicBool::new(false);
    branches::fetch_incoming(&repo.path, &target, &cancel).unwrap();
    let fetched = repo.metadata();
    assert_eq!((fetched.ahead, fetched.behind), (0, Some(2)));
    assert_eq!(original.context, fetched.context);
    assert_eq!(std::fs::read_to_string(fetch_head).unwrap(), "sentinel\n");
    assert_eq!(
        repo.run(&["branch", "--remotes", "--format=%(refname:short)"])
            .lines()
            .collect::<Vec<_>>(),
        ["origin/main", "origin/other"]
    );
    assert_eq!(repo.run(&["tag"]).trim(), "local-only");

    repo.run(&["commit", "--allow-empty", "-m", "local commit"]);
    let diverged = repo.metadata();
    assert_eq!((diverged.ahead, diverged.behind), (1, Some(2)));
    assert_branch_ok(branch_run(
        &repo,
        "main",
        BranchAction::Update { rebase: true },
    ));
    let updated = repo.metadata();
    assert_eq!((updated.ahead, updated.behind), (1, Some(0)));

    repo.run(&["switch", "--detach"]);
    let detached = repo.metadata();
    assert_eq!(detached.behind, None);
    assert!(branches::fetch_incoming(&repo.path, &target, &cancel).is_err());
    branches::fetch_incoming(
        &repo.path,
        &detached.incoming_fetch_target().unwrap(),
        &cancel,
    )
    .unwrap();
    repo.run(&["switch", "-c", "untracked-branch"]);
    let untracked = repo.metadata();
    assert_eq!(untracked.behind, None);
    branches::fetch_incoming(
        &repo.path,
        &untracked.incoming_fetch_target().unwrap(),
        &cancel,
    )
    .unwrap();
}

#[test]
fn incoming_fetch_syncs_all_remotes_without_upstream_and_preserves_local_refs() {
    let repo = seeded_branch_repo();
    assert!(repo.metadata().incoming_fetch_target().is_none());
    let origin = seeded_branch_repo();
    let backup = seeded_branch_repo();
    origin.run(&["branch", "new-origin"]);
    backup.run(&["branch", "new-backup"]);
    repo.run(&["remote", "add", "origin", origin.path.to_str().unwrap()]);
    repo.run(&["remote", "add", "backup", backup.path.to_str().unwrap()]);
    repo.run(&["branch", "local-only"]);
    repo.run(&["tag", "local-only"]);
    // Even custom mappings and prune-tags settings must not redirect writes
    // into local branches/tags or prune those refs during background fetches.
    repo.run(&[
        "config",
        "remote.origin.fetch",
        "+refs/heads/*:refs/heads/*",
    ]);
    repo.run(&["config", "fetch.pruneTags", "true"]);
    repo.run(&["config", "remote.origin.pruneTags", "true"]);
    repo.run(&["update-ref", "refs/remotes/origin/deleted", "HEAD"]);
    repo.run(&["update-ref", "refs/remotes/backup/deleted", "HEAD"]);
    repo.stage("staged local work\n");
    std::fs::write(repo.path.join("tracked.txt"), "unstaged local work\n").unwrap();
    let before = repo.metadata();
    assert_eq!(before.behind, None);
    let local_refs = repo.run(&["show-ref", "--heads", "--tags"]);
    let index = std::fs::read(repo.path.join(".git/index")).unwrap();
    let content = std::fs::read(repo.path.join("tracked.txt")).unwrap();
    let target = before.incoming_fetch_target().unwrap();
    let cancel = AtomicBool::new(false);
    branches::fetch_incoming(&repo.path, &target, &cancel).unwrap();
    assert_eq!(
        repo.run(&["branch", "--remotes", "--format=%(refname:short)"])
            .lines()
            .collect::<Vec<_>>(),
        [
            "backup/main",
            "backup/new-backup",
            "origin/main",
            "origin/new-origin"
        ]
    );
    assert_eq!(before.context, repo.metadata().context);
    assert_eq!(local_refs, repo.run(&["show-ref", "--heads", "--tags"]));
    assert_eq!(std::fs::read(repo.path.join(".git/index")).unwrap(), index);
    assert_eq!(
        std::fs::read(repo.path.join("tracked.txt")).unwrap(),
        content
    );

    origin.run(&["branch", "-D", "new-origin"]);
    backup.run(&["branch", "-D", "new-backup"]);
    branches::fetch_incoming(&repo.path, &target, &cancel).unwrap();
    assert_eq!(
        repo.run(&["branch", "--remotes", "--format=%(refname:short)"])
            .lines()
            .collect::<Vec<_>>(),
        ["backup/main", "origin/main"]
    );
    assert_eq!(local_refs, repo.run(&["show-ref", "--heads", "--tags"]));

    // Discover remote branches before the first local commit, too.
    let unborn = TestRepository::new().unwrap();
    unborn.run(&["remote", "add", "origin", origin.path.to_str().unwrap()]);
    branches::fetch_incoming(
        &unborn.path,
        &unborn.metadata().incoming_fetch_target().unwrap(),
        &cancel,
    )
    .unwrap();
    assert!(unborn.metadata().context.head.is_none());
    assert_eq!(
        unborn
            .run(&["branch", "--remotes", "--format=%(refname:short)"])
            .trim(),
        "origin/main"
    );

    // A queued check must not run with a stale set of remotes.
    repo.run(&["remote", "remove", "backup"]);
    assert!(branches::fetch_incoming(&repo.path, &target, &cancel).is_err());
}

#[test]
fn incoming_fetch_cancellation_stops_slow_transport_before_reporting_completion() {
    let repo = seeded_branch_repo();
    repo.seed_remote();
    let target = repo.metadata().incoming_fetch_target().unwrap();
    let head = repo.run(&["rev-parse", "HEAD"]);
    let index = std::fs::read(repo.path.join(".git/index")).unwrap();
    let content = std::fs::read(repo.path.join("tracked.txt")).unwrap();
    let ready = repo.path.join(".git/fetch-ready");
    let helper = repo.path.join(".git/slow-upload-pack");
    std::fs::write(
        &helper,
        format!(
            "#!/bin/sh\nprintf ready > '{}'\nsleep 30 &\nwait\n",
            ready.to_string_lossy().replace('\\', "/"),
        ),
    )
    .unwrap();
    repo.run(&[
        "config",
        "remote.origin.uploadpack",
        &format!("'{}'", helper.to_string_lossy().replace('\\', "/")),
    ]);
    let fetch = OperationProbe::fetch_incoming(repo.path.clone(), target.clone());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() {
        assert!(Instant::now() < deadline, "slow transport did not start");
        thread::sleep(Duration::from_millis(10));
    }
    let stopped = Instant::now();
    fetch.cancel();
    let result = fetch.events.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        result.is_err(),
        "cancelled fetch cannot succeed: {result:?}"
    );
    assert!(stopped.elapsed() < Duration::from_secs(5));
    assert_eq!(repo.run(&["rev-parse", "HEAD"]), head);
    assert_eq!(std::fs::read(repo.path.join(".git/index")).unwrap(), index);
    assert_eq!(
        std::fs::read(repo.path.join("tracked.txt")).unwrap(),
        content
    );
    assert!(!repo.path.join(".git/index.lock").exists());
    repo.run(&["config", "--unset", "remote.origin.uploadpack"]);
    branches::fetch_incoming(&repo.path, &target, &AtomicBool::new(false)).unwrap();
}

#[test]
fn branch_fetch_prunes_remote_refs_and_detached_head_can_create_branch() {
    let _locale = crate::test_support::chinese();
    let repo = seeded_branch_repo();
    let remote = repo.seed_remote();
    repo.run(&["push", "origin", "main:obsolete"]);
    repo.run(&[
        "--git-dir",
        remote.to_str().unwrap(),
        "update-ref",
        "-d",
        "refs/heads/obsolete",
    ]);
    let head = repo.run(&["rev-parse", "HEAD"]);
    assert!(
        repo.metadata()
            .branch_info
            .iter()
            .any(|b| b.name == "origin/obsolete")
    );
    let result = operate(
        &repo.path,
        Operation::Branch(Box::new(BranchRequest {
            expected: repo.metadata().context,
            selected: None,
            action: BranchAction::Fetch,
        })),
        &AtomicBool::new(false),
    );
    assert_branch_ok(result);
    assert!(
        !repo
            .metadata()
            .branch_info
            .iter()
            .any(|b| b.name == "origin/obsolete")
    );
    assert_eq!(head, repo.run(&["rev-parse", "HEAD"]));
    repo.run(&["switch", "--detach"]);
    assert_branch_ok(operate(
        &repo.path,
        Operation::Branch(Box::new(BranchRequest {
            expected: repo.metadata().context,
            selected: None,
            action: BranchAction::Create {
                name: "from-detached".into(),
                checkout: true,
            },
        })),
        &AtomicBool::new(false),
    ));
    assert_eq!(repo.metadata().current, "from-detached");
    assert_eq!(head, repo.run(&["rev-parse", "HEAD"]));
}
