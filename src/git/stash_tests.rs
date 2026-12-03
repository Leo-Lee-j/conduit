fn stash_selected(repo: &TestRepository, paths: &[&str]) -> OperationResult {
    let snapshot = load(&repo.path, &AtomicBool::new(false)).unwrap();
    let files = snapshot
        .files
        .into_iter()
        .filter(|f| paths.contains(&f.path.as_str()))
        .collect();
    operate(
        &repo.path,
        Operation::Stash {
            files,
            target: snapshot.target,
        },
        &AtomicBool::new(false),
    )
}

fn stash_pop(repo: &TestRepository, entry: StashEntry) -> OperationResult {
    operate(
        &repo.path,
        Operation::StashPop {
            entry,
            target: commit_target(&repo.git, &repo.path, &AtomicBool::new(false)).unwrap(),
        },
        &AtomicBool::new(false),
    )
}

#[test]
fn stash_sources_preserve_real_references_and_pop_only_the_selected_user_entry() {
    let _locale = crate::test_support::chinese();
    let Some(repo) = TestRepository::new() else {
        return;
    };
    repo.run(&["config", "core.autocrlf", "false"]);
    repo.stage("base\n");
    assert!(repo.commit("seed", false).committed);
    std::fs::write(repo.path.join("tracked.txt"), "CLI default\n").unwrap();
    repo.run(&["stash", "push"]);

    // The first UI version stored its own message without Git's On <branch> prefix.
    std::fs::write(repo.path.join("tracked.txt"), "legacy UI\n").unwrap();
    let legacy_oid = repo.run(&["stash", "create"]);
    repo.run(&[
        "stash",
        "store",
        "-m",
        "Conduit: tracked.txt (1 files)",
        legacy_oid.trim(),
    ]);
    repo.run(&["checkout", "--", "tracked.txt"]);

    std::fs::write(repo.path.join("tracked.txt"), "current UI\n").unwrap();
    let result = stash_selected(&repo, &["tracked.txt"]);
    assert!(result.error.is_none(), "{result:?}");
    assert!(
        repo.run(&["stash", "list", "--format=%gs"])
            .starts_with("[conduit:user-stash:v1] ")
    );

    // Merely mentioning either UI marker in a terminal stash is not UI provenance.
    for message in [
        "Conduit: terminal backup",
        "[conduit:user-stash:v1] terminal backup",
    ] {
        std::fs::write(repo.path.join("tracked.txt"), message).unwrap();
        repo.run(&["stash", "push", "-m", message]);
    }
    let cancel = AtomicBool::new(false);
    let entries = stash::list(&repo.git, &repo.path, &cancel).unwrap();
    assert_eq!(
        entries
            .iter()
            .map(|e| e.created_by_user)
            .collect::<Vec<_>>(),
        [false, false, true, true, false]
    );
    let users: Vec<_> = entries
        .iter()
        .filter(|entry| entry.created_by_user)
        .collect();
    assert_eq!(users[0].reference, "stash@{2}");
    assert_eq!(users[1].reference, "stash@{3}");
    assert_eq!(users[1].oid, legacy_oid.trim());
    assert!(!users[0].message.contains("[conduit:user-stash:v1]"));
    let selected = users[0].clone();
    let retained: Vec<_> = entries
        .iter()
        .filter(|entry| *entry != &selected)
        .map(|entry| entry.oid.clone())
        .collect();
    let result = stash_pop(&repo, selected);
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
        "current UI\n"
    );
    let remaining = stash::list(&repo.git, &repo.path, &cancel).unwrap();
    assert_eq!(
        remaining
            .into_iter()
            .map(|entry| entry.oid)
            .collect::<Vec<_>>(),
        retained
    );
}

#[test]
fn stash_selected_files_preserves_unrelated_index_and_restores_partial_staging() {
    let _locale = crate::test_support::chinese();
    let Some(repo) = TestRepository::new() else {
        return;
    };
    repo.run(&["config", "core.autocrlf", "false"]);
    repo.stage("base\n");
    std::fs::write(repo.path.join("other.txt"), "other base\n").unwrap();
    repo.run(&["add", "."]);
    assert!(repo.commit("seed", false).committed);
    repo.stage("index\n");
    std::fs::write(repo.path.join("tracked.txt"), "worktree\n").unwrap();
    std::fs::write(repo.path.join("other.txt"), "other staged\n").unwrap();
    repo.run(&["add", "other.txt"]);
    std::fs::write(repo.path.join("other.txt"), "other worktree\n").unwrap();
    std::fs::write(repo.path.join("新 file[1].txt"), "untracked bytes\n").unwrap();
    std::fs::write(repo.path.join("新 file1.txt"), "literal sibling\n").unwrap();
    let result = stash_selected(&repo, &["tracked.txt", "新 file[1].txt"]);
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(
        std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
        "base\n"
    );
    assert!(!repo.path.join("新 file[1].txt").exists());
    assert!(repo.path.join("新 file1.txt").exists());
    assert_eq!(repo.run(&["show", ":other.txt"]).trim(), "other staged");
    assert_eq!(
        std::fs::read_to_string(repo.path.join("other.txt")).unwrap(),
        "other worktree\n"
    );
    let entries = stash::list(&repo.git, &repo.path, &AtomicBool::new(false)).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].message.contains("tracked.txt"));
    let stash_names = repo.run(&["diff", "--name-only", "stash@{0}^1", "stash@{0}"]);
    assert!(!stash_names.contains("other.txt"), "{stash_names}");
    let result = stash_pop(&repo, entries[0].clone());
    assert!(result.error.is_none(), "{result:?}");
    assert!(repo.run(&["stash", "list"]).is_empty());
    assert_eq!(repo.run(&["show", ":tracked.txt"]).trim(), "index");
    assert_eq!(
        std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
        "worktree\n"
    );
    assert_eq!(
        std::fs::read_to_string(repo.path.join("新 file[1].txt")).unwrap(),
        "untracked bytes\n"
    );
    assert_eq!(repo.run(&["show", ":other.txt"]).trim(), "other staged");
}

#[test]
fn stash_pop_rejects_stale_entry_and_keeps_record_on_conflict() {
    let _locale = crate::test_support::chinese();
    let Some(repo) = TestRepository::new() else {
        return;
    };
    repo.run(&["config", "core.autocrlf", "false"]);
    repo.stage("base\n");
    assert!(repo.commit("seed", false).committed);
    std::fs::write(repo.path.join("tracked.txt"), "first\n").unwrap();
    assert!(stash_selected(&repo, &["tracked.txt"]).error.is_none());
    let cancel = AtomicBool::new(false);
    let old = stash::list(&repo.git, &repo.path, &cancel).unwrap()[0].clone();
    std::fs::write(repo.path.join("tracked.txt"), "second\n").unwrap();
    assert!(stash_selected(&repo, &["tracked.txt"]).error.is_none());
    let result = stash_pop(&repo, old);
    assert!(result.error.is_some());
    assert_eq!(
        std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
        "base\n"
    );
    let entries = stash::list(&repo.git, &repo.path, &cancel).unwrap();
    // Restore a non-top entry by its current reference and keep the other entry.
    assert!(stash_pop(&repo, entries[1].clone()).error.is_none());
    assert_eq!(
        stash::list(&repo.git, &repo.path, &cancel).unwrap().len(),
        1
    );
    repo.run(&["add", "tracked.txt"]);
    assert!(repo.commit("conflicting base", false).committed);
    let entry = stash::list(&repo.git, &repo.path, &cancel).unwrap()[0].clone();
    let result = stash_pop(&repo, entry.clone());
    assert!(result.error.is_some(), "{result:?}");
    assert_eq!(
        stash::list(&repo.git, &repo.path, &cancel).unwrap(),
        vec![entry]
    );
    assert!(
        repo.run(&["status", "--porcelain"])
            .contains("UU tracked.txt")
    );
}

#[test]
fn stash_handles_rename_delete_and_untracked_only_without_touching_other_files() {
    let _locale = crate::test_support::chinese();
    let Some(repo) = TestRepository::new() else {
        return;
    };
    repo.run(&["config", "core.autocrlf", "false"]);
    repo.stage("base\n");
    std::fs::write(repo.path.join("delete.txt"), "delete base\n").unwrap();
    repo.run(&["add", "."]);
    assert!(repo.commit("seed", false).committed);
    repo.run(&["mv", "tracked.txt", "renamed.txt"]);
    std::fs::remove_file(repo.path.join("delete.txt")).unwrap();
    let result = stash_selected(&repo, &["renamed.txt", "delete.txt"]);
    assert!(result.error.is_none(), "{result:?}");
    assert!(repo.path.join("tracked.txt").exists());
    assert!(repo.path.join("delete.txt").exists());
    let entry = stash::list(&repo.git, &repo.path, &AtomicBool::new(false))
        .unwrap()
        .remove(0);
    assert!(stash_pop(&repo, entry).error.is_none());
    assert!(!repo.path.join("tracked.txt").exists());
    assert!(!repo.path.join("delete.txt").exists());
    assert!(repo.path.join("renamed.txt").exists());
    std::fs::write(repo.path.join("new.txt"), "new\n").unwrap();
    let before = repo.run(&["diff", "--cached"]);
    let result = stash_selected(&repo, &["new.txt"]);
    assert!(result.error.is_none(), "{result:?}");
    assert_eq!(repo.run(&["diff", "--cached"]), before);
    let entry = stash::list(&repo.git, &repo.path, &AtomicBool::new(false))
        .unwrap()
        .remove(0);
    assert!(stash_pop(&repo, entry).error.is_none());
    assert!(repo.path.join("new.txt").exists());
}

#[test]
fn stash_rejects_stale_targets_empty_selection_and_unsafe_paths() {
    let _locale = crate::test_support::chinese();
    let Some(repo) = TestRepository::new() else {
        return;
    };
    repo.run(&["config", "core.autocrlf", "false"]);
    repo.stage("base\n");
    assert!(repo.commit("seed", false).committed);
    std::fs::write(repo.path.join("tracked.txt"), "worktree\n").unwrap();
    let cancel = AtomicBool::new(false);
    let snapshot = load(&repo.path, &cancel).unwrap();
    repo.run(&["add", "tracked.txt"]);
    assert!(
        operate(
            &repo.path,
            Operation::Stash {
                files: snapshot.files,
                target: snapshot.target
            },
            &cancel
        )
        .error
        .is_some()
    );
    let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
    for path in ["../outside", ".git/config", "src", "C:/outside", ":(glob)*"] {
        let result = operate(
            &repo.path,
            Operation::Stash {
                files: vec![ChangedFile {
                    path: path.into(),
                    index: '?',
                    worktree: '?',
                    original: None,
                }],
                target: target.clone(),
            },
            &cancel,
        );
        assert!(result.error.is_some(), "{path}: {result:?}");
    }
    assert!(
        operate(
            &repo.path,
            Operation::Stash {
                files: vec![],
                target
            },
            &cancel
        )
        .error
        .is_some()
    );
    assert!(repo.run(&["stash", "list"]).is_empty());
    assert_eq!(
        std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
        "worktree\n"
    );
}
