// Included in the real Git fixture module.
#[test]
fn review_snapshots_track_raw_content_index_untracked_deletions_and_head_without_writing() {
    let repo = seeded_branch_repo();
    fs::write(repo.path.join(".gitignore"), "ignored/\n").unwrap();
    repo.run(&["add", ".gitignore"]);
    assert!(repo.commit("ignore generated files", false).committed);
    let index_path = repo.path.join(".git/index");
    let index = fs::read(&index_path).unwrap();
    let original = observation::read(&repo.path, &repo.path).unwrap();
    assert_eq!(fs::read(&index_path).unwrap(), index);
    fs::create_dir(repo.path.join("ignored")).unwrap();
    fs::write(repo.path.join("ignored/out"), "ignored content").unwrap();
    assert_eq!(observation::read(&repo.path, &repo.path).unwrap(), original);
    fs::write(repo.path.join("tracked.txt"), "changed\r\n").unwrap();
    let changed = observation::read(&repo.path, &repo.path).unwrap();
    assert_ne!(changed.fingerprint, original.fingerprint);
    repo.run(&["add", "tracked.txt"]);
    let staged = observation::read(&repo.path, &repo.path).unwrap();
    assert_ne!(staged.fingerprint, changed.fingerprint);
    fs::write(repo.path.join("new 中文.txt"), [0, 255, 10]).unwrap();
    let untracked = observation::read(&repo.path, &repo.path).unwrap();
    assert_ne!(untracked.fingerprint, staged.fingerprint);
    fs::remove_file(repo.path.join("tracked.txt")).unwrap();
    assert_ne!(
        observation::read(&repo.path, &repo.path)
            .unwrap()
            .fingerprint,
        untracked.fingerprint
    );
    assert!(repo.commit("commit staged bytes", false).committed);
    assert_ne!(
        observation::read(&repo.path, &repo.path).unwrap().head,
        original.head
    );
}

#[test]
fn review_snapshots_reject_external_nested_unborn_large_and_submodule_inputs() {
    use observation::Unavailable;
    let repo = seeded_branch_repo();
    let other = TestRepository::new().unwrap();
    assert_eq!(
        observation::read(&repo.path, &other.path),
        Err(Unavailable::OutsideWorkspace)
    );
    assert_eq!(
        observation::read(&repo.path, Path::new(".")),
        Err(Unavailable::OutsideWorkspace)
    );
    assert_eq!(
        observation::read(&other.path, &other.path),
        Err(Unavailable::Git)
    );
    fs::create_dir(repo.path.join("nested")).unwrap();
    let nested = repo.path.join("nested");
    repo.run(&["init", "-q", nested.to_str().unwrap()]);
    assert_eq!(
        observation::read(&repo.path, &nested),
        Err(Unavailable::OutsideWorkspace)
    );
    let large = fs::File::create(repo.path.join("large.bin")).unwrap();
    large.set_len(8 * 1024 * 1024 + 1).unwrap();
    drop(large);
    assert_eq!(
        observation::read(&repo.path, &repo.path),
        Err(Unavailable::Limit)
    );
    fs::remove_file(repo.path.join("large.bin")).unwrap();
    let head = repo.run(&["rev-parse", "HEAD"]);
    repo.run(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("160000,{},submodule", head.trim()),
    ]);
    assert_eq!(
        observation::read(&repo.path, &repo.path),
        Err(Unavailable::Unsupported)
    );
}

#[test]
fn review_snapshots_support_linked_worktrees_and_own_launch_subdirectories() {
    let repo = seeded_branch_repo();
    let linked = repo.path.join("linked workspace");
    repo.run(&[
        "worktree",
        "add",
        "-b",
        "observations",
        linked.to_str().unwrap(),
    ]);
    fs::create_dir(linked.join("subdir")).unwrap();
    let root = observation::read(&linked, &linked).unwrap();
    assert_eq!(
        root,
        observation::read(&linked, &linked.join("subdir")).unwrap()
    );
    assert_eq!(root.root, linked.canonicalize().unwrap());
}

#[test]
fn review_snapshots_refuse_symlink_index_entries_even_when_materialized_as_plain_files() {
    let repo = seeded_branch_repo();
    let blob = repo.run(&["rev-parse", "HEAD:tracked.txt"]);
    repo.run(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("120000,{},link", blob.trim()),
    ]);
    fs::write(repo.path.join("link"), "../../outside").unwrap();
    assert_eq!(
        observation::read(&repo.path, &repo.path),
        Err(observation::Unavailable::Unsupported)
    );
}
