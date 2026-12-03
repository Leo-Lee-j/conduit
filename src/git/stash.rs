//! File-scoped stashes with stable identities and preservation of unrelated index entries.
use super::*;
use std::collections::HashSet;

// Stable, locale-independent provenance recorded in the stash reflog. Ordinary
// `git stash push -m ...` messages start with `On <branch>:` and cannot match it.
const USER_STASH_PREFIX: &str = "[conduit:user-stash:v1] ";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StashEntry {
    pub reference: String,
    pub oid: String,
    pub message: String,
    pub created: i64,
    pub created_by_user: bool,
}

pub type StashProbe = Probe<Vec<StashEntry>>;

impl StashProbe {
    pub fn start(path: PathBuf) -> Self {
        Self::spawn(path, |workspace, cancel| {
            let git = resolve_git()
                .ok_or_else(|| anyhow!(conduit::i18n::text("git.branches.git_exe_not_found")))?;
            list(&git, workspace, cancel)
        })
    }
}

pub(super) fn list(git: &Path, workspace: &Path, cancel: &AtomicBool) -> Result<Vec<StashEntry>> {
    let output = run_git(
        git,
        workspace,
        &["stash", "list", "-z", "--format=%gd%x00%H%x00%ct%x00%gs"],
        cancel,
    )?;
    if output.len() >= MAX_COMMAND_BYTES {
        bail!(conduit::i18n::text("git.stash.list_too_large"));
    }
    let mut fields = output.split_terminator('\0');
    let mut entries = Vec::new();
    while let Some(reference) = fields.next() {
        let (Some(oid), Some(created), Some(message)) =
            (fields.next(), fields.next(), fields.next())
        else {
            bail!(conduit::i18n::text("git.stash.invalid_list"));
        };
        let valid_reference = reference
            .strip_prefix("stash@{")
            .and_then(|s| s.strip_suffix('}'))
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()));
        if !valid_reference
            || !matches!(oid.len(), 40 | 64)
            || !oid.bytes().all(|c| c.is_ascii_hexdigit())
        {
            bail!(conduit::i18n::text("git.stash.invalid_list"));
        }
        let (message, created_by_user) = match message.strip_prefix(USER_STASH_PREFIX) {
            Some(message) => (message, true),
            // Compatibility with the first UI implementation's exact reflog prefix.
            None => (message, message.starts_with("Conduit: ")),
        };
        entries.push(StashEntry {
            reference: reference.into(),
            oid: oid.into(),
            message: message.into(),
            created: created
                .parse()
                .map_err(|_| anyhow!(conduit::i18n::text("git.stash.invalid_list")))?,
            created_by_user,
        });
    }
    Ok(entries)
}

fn validate_target(
    git: &Path,
    root: &Path,
    target: &CommitTarget,
    cancel: &AtomicBool,
) -> Result<()> {
    if commit_target(git, root, cancel)? != *target {
        bail!(conduit::i18n::text(
            "git.branch_head_or_staging_area_changed_refresh"
        ));
    }
    if target.head.is_none() {
        bail!(conduit::i18n::text("git.stash.no_head"));
    }
    Ok(())
}

struct TemporaryIndexes {
    filtered: PathBuf,
    original: PathBuf,
    result: PathBuf,
    untracked: PathBuf,
}

impl Drop for TemporaryIndexes {
    fn drop(&mut self) {
        for path in [
            &self.filtered,
            &self.original,
            &self.result,
            &self.untracked,
        ] {
            let _ = fs::remove_file(path);
            let _ = fs::remove_file(path.with_extension("index.lock"));
        }
    }
}

fn run(
    git: &Path,
    root: &Path,
    args: &[&str],
    index: &Path,
    paths: Option<&[&str]>,
    cancel: &AtomicBool,
) -> Result<String> {
    let input = paths.map(|paths| {
        paths
            .iter()
            .flat_map(|p| p.bytes().chain(std::iter::once(0)))
            .collect()
    });
    run_git_with_environment(
        git,
        root,
        args,
        cancel,
        Some(index),
        CommandLimits {
            limit: MAX_COMMAND_BYTES,
            timeout: Duration::from_secs(120),
            stop_when_full: false,
            background: false,
            input,
        },
    )
    .map(|output| output.text)
}

fn restore_index(
    git: &Path,
    root: &Path,
    index: &Path,
    paths: &[&str],
    cancel: &AtomicBool,
) -> Result<()> {
    if !paths.is_empty() {
        run(
            git,
            root,
            &[
                "--literal-pathspecs",
                "restore",
                "--source=HEAD",
                "--staged",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ],
            index,
            Some(paths),
            cancel,
        )?;
    }
    Ok(())
}

fn fingerprint(root: &Path, path: &str, cancel: &AtomicBool) -> Result<Option<Vec<u8>>> {
    use sha2::{Digest, Sha256};
    let mut full = root.to_path_buf();
    for part in Path::new(path).components() {
        full.push(part);
        match fs::symlink_metadata(&full) {
            Ok(metadata) => {
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        bail!(conduit::i18n::text("git.stash.invalid_path"));
                    }
                }
                if metadata.file_type().is_symlink() {
                    bail!(conduit::i18n::text("git.stash.invalid_path"));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    let mut file = File::open(full)?;
    let mut hash = Sha256::new();
    let mut bytes = [0; READ_CHUNK];
    loop {
        if cancel.load(Ordering::Acquire) {
            bail!(conduit::i18n::text("git.git_read_cancelled"));
        }
        let count = file.read(&mut bytes)?;
        if count == 0 {
            break;
        }
        hash.update(&bytes[..count]);
    }
    Ok(Some(hash.finalize().to_vec()))
}

pub(super) fn push(
    git: &Path,
    workspace: &Path,
    files: &[ChangedFile],
    target: &CommitTarget,
    cancel: &AtomicBool,
) -> Result<()> {
    validate_target(git, workspace, target, cancel)?;
    if files.is_empty() || files.iter().any(ChangedFile::conflicted) {
        bail!(conduit::i18n::text("git.stash.select_files"));
    }
    let root = run_git(git, workspace, &["rev-parse", "--show-toplevel"], cancel)?;
    let root = Path::new(root.trim());
    let mut paths = Vec::new();
    let mut tracked = Vec::new();
    for file in files {
        let mut names = vec![file.path.as_str()];
        if (file.index == 'R' || file.worktree == 'R')
            && let Some(original) = file.original.as_deref()
        {
            names.push(original);
        }
        for path in names {
            if path.is_empty()
                || path.contains(['\0', ':'])
                || Path::new(path)
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
                || path.split(['/', '\\']).any(|c| {
                    c.is_empty() || c == "." || c == ".." || c.eq_ignore_ascii_case(".git")
                })
                || fs::symlink_metadata(root.join(path)).is_ok_and(|m| m.is_dir())
            {
                bail!(conduit::i18n::text("git.stash.invalid_path"));
            }
            paths.push(path);
            if !file.untracked() {
                tracked.push(path);
            }
        }
    }
    paths.sort_unstable();
    paths.dedup();
    tracked.sort_unstable();
    tracked.dedup();
    let fingerprints = paths
        .iter()
        .map(|path| fingerprint(root, path, cancel))
        .collect::<Result<Vec<_>>>()?;
    let status = run_git(
        git,
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
        cancel,
    )?;
    let current = parse_status(status.as_bytes());
    if status.len() >= MAX_COMMAND_BYTES
        || files.iter().any(|f| !current.contains(f))
        || current
            .iter()
            .any(|f| f.conflicted() || (paths.contains(&f.path.as_str()) && !files.contains(f)))
    {
        bail!(conduit::i18n::text("git.stash.files_changed"));
    }
    let real_index = run_git(
        git,
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        cancel,
    )?;
    let real_index = PathBuf::from(real_index.trim());
    let unique = format!(
        "conduit-stash-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    );
    let temporary = TemporaryIndexes {
        filtered: real_index.with_file_name(format!("{unique}.filtered.index")),
        original: real_index.with_file_name(format!("{unique}.original.index")),
        result: real_index.with_file_name(format!("{unique}.result.index")),
        untracked: real_index.with_file_name(format!("{unique}.untracked.index")),
    };
    fs::copy(&real_index, &temporary.original)?;
    fs::copy(&temporary.original, &temporary.filtered)?;
    fs::copy(&temporary.original, &temporary.result)?;
    let staged = run(
        git,
        root,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
        ],
        &temporary.original,
        None,
        cancel,
    )?;
    if staged.len() >= MAX_COMMAND_BYTES {
        bail!(conduit::i18n::text("git.stash.list_too_large"));
    }
    let selected: HashSet<_> = paths.iter().copied().collect();
    let excluded: Vec<_> = staged
        .split_terminator('\0')
        .filter(|p| !selected.contains(p))
        .collect();
    // Native pathspec stash also captures unrelated staged entries. Build the
    // standard HEAD/index/worktree (+ untracked) stash parents on private indexes.
    restore_index(git, root, &temporary.filtered, &excluded, cancel)?;
    let head = target.head.as_deref().unwrap();
    let index_tree = run(
        git,
        root,
        &["write-tree"],
        &temporary.filtered,
        None,
        cancel,
    )?;
    let index_commit = run_git(
        git,
        root,
        &[
            "commit-tree",
            index_tree.trim(),
            "-p",
            head,
            "-m",
            "Conduit stash index",
        ],
        cancel,
    )?;
    fs::copy(&temporary.filtered, &temporary.result)?;
    let indexed = run(
        git,
        root,
        &["ls-files", "-z"],
        &temporary.filtered,
        None,
        cancel,
    )?;
    if indexed.len() >= MAX_COMMAND_BYTES {
        bail!(conduit::i18n::text("git.stash.list_too_large"));
    }
    let indexed: HashSet<_> = indexed.split_terminator('\0').collect();
    // Staged deletions (including rename sources) are already absent from the
    // private index. Passing those to add would fail after the stash was saved.
    let working_paths: Vec<_> = tracked
        .iter()
        .copied()
        .filter(|path| indexed.contains(path) || fs::symlink_metadata(root.join(path)).is_ok())
        .collect();
    let add = [
        "--literal-pathspecs",
        "add",
        "--all",
        "--pathspec-from-file=-",
        "--pathspec-file-nul",
    ];
    if !working_paths.is_empty() {
        run(
            git,
            root,
            &add,
            &temporary.result,
            Some(&working_paths),
            cancel,
        )?;
    }
    let worktree_tree = run(git, root, &["write-tree"], &temporary.result, None, cancel)?;
    let untracked: Vec<_> = files
        .iter()
        .filter(|file| file.untracked())
        .map(|file| file.path.as_str())
        .collect();
    let untracked_commit = if untracked.is_empty() {
        None
    } else {
        run(
            git,
            root,
            &["read-tree", "--empty"],
            &temporary.untracked,
            None,
            cancel,
        )?;
        run(
            git,
            root,
            &add,
            &temporary.untracked,
            Some(&untracked),
            cancel,
        )?;
        let tree = run(
            git,
            root,
            &["write-tree"],
            &temporary.untracked,
            None,
            cancel,
        )?;
        Some(run_git(
            git,
            root,
            &[
                "commit-tree",
                tree.trim(),
                "-m",
                "Conduit stash untracked files",
            ],
            cancel,
        )?)
    };
    let description = conduit::i18n::format(
        "git.stash.message",
        &[
            ("count", files.len().to_string()),
            ("path", files[0].path.clone()),
        ],
    );
    let message = format!("{USER_STASH_PREFIX}{description}");
    let mut args = vec![
        "commit-tree",
        worktree_tree.trim(),
        "-p",
        head,
        "-p",
        index_commit.trim(),
    ];
    if let Some(commit) = &untracked_commit {
        args.extend(["-p", commit.trim()]);
    }
    args.extend(["-m", &message]);
    let stash_commit = run_git(git, root, &args, cancel)?;
    fs::copy(&temporary.original, &temporary.result)?;
    let mut lock = locks::acquire(&real_index.with_file_name("index.lock"), cancel)?;
    if !locks::same_index(&real_index, &temporary.original)? {
        bail!(conduit::i18n::text("git.stash.files_changed"));
    }
    validate_target(git, root, target, cancel)?;
    for (path, expected) in paths.iter().zip(&fingerprints) {
        if fingerprint(root, path, cancel)? != *expected {
            bail!(conduit::i18n::text("git.stash.files_changed"));
        }
    }
    // Record the recoverable object before changing any user files.
    run_git(
        git,
        root,
        &["stash", "store", "-m", &message, stash_commit.trim()],
        cancel,
    )?;
    let cleanup = (|| -> Result<()> {
        if !tracked.is_empty() {
            run(
                git,
                root,
                &[
                    "--literal-pathspecs",
                    "restore",
                    "--source=HEAD",
                    "--staged",
                    "--worktree",
                    "--pathspec-from-file=-",
                    "--pathspec-file-nul",
                ],
                &temporary.result,
                Some(&tracked),
                cancel,
            )?;
        }
        for batch in untracked.chunks(64) {
            for path in batch {
                if fingerprint(root, path, cancel)?
                    != fingerprints[paths.binary_search(path).unwrap()]
                {
                    bail!(conduit::i18n::text("git.stash.files_changed"));
                }
            }
            let mut args = vec!["--literal-pathspecs", "clean", "-f", "--"];
            args.extend_from_slice(batch);
            run_git(git, root, &args, cancel)?;
        }
        Ok(())
    })();
    // Publish any completed cleanup even if cancellation arrived after saving.
    fs::copy(&temporary.result, &lock.path)?;
    fs::rename(&lock.path, &real_index)?;
    lock.owned = false;
    cleanup.map_err(|error| error.context(conduit::i18n::text("git.stash.cleanup_failed")))?;
    Ok(())
}

pub(super) fn pop(
    git: &Path,
    workspace: &Path,
    entry: &StashEntry,
    target: &CommitTarget,
    cancel: &AtomicBool,
) -> Result<()> {
    validate_target(git, workspace, target, cancel)?;
    let before = list(git, workspace, cancel)?;
    if !before.contains(entry) {
        bail!(conduit::i18n::text("git.stash.changed"));
    }
    let root = run_git(git, workspace, &["rev-parse", "--show-toplevel"], cancel)?;
    let root = Path::new(root.trim());
    let mut paths = HashSet::new();
    let base = format!("{}^1", entry.oid);
    let index_parent = format!("{}^2", entry.oid);
    for tree in [&entry.oid, &index_parent] {
        let names = run_git(
            git,
            root,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                "-z",
                &base,
                tree,
            ],
            cancel,
        )?;
        if names.len() >= MAX_COMMAND_BYTES {
            bail!(conduit::i18n::text("git.stash.list_too_large"));
        }
        paths.extend(names.split_terminator('\0').map(str::to_owned));
    }
    let untracked_parent = format!("{}^3", entry.oid);
    if run_git(
        git,
        root,
        &["rev-parse", "--verify", &untracked_parent],
        cancel,
    )
    .is_ok()
    {
        let names = run_git(
            git,
            root,
            &["ls-tree", "-r", "--name-only", "-z", &untracked_parent],
            cancel,
        )?;
        if names.len() >= MAX_COMMAND_BYTES {
            bail!(conduit::i18n::text("git.stash.list_too_large"));
        }
        paths.extend(names.split_terminator('\0').map(str::to_owned));
    }
    let status = run_git(
        git,
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
        cancel,
    )?;
    if status.len() >= MAX_COMMAND_BYTES
        || parse_status(status.as_bytes()).iter().any(|file| {
            file.conflicted()
                || paths.contains(&file.path)
                || file
                    .original
                    .as_ref()
                    .is_some_and(|path| paths.contains(path))
        })
    {
        bail!(conduit::i18n::text("git.stash.overlapping_changes"));
    }
    let real_index = run_git(
        git,
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        cancel,
    )?;
    let real_index = PathBuf::from(real_index.trim());
    let unique = format!(
        "conduit-pop-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    );
    let temporary = TemporaryIndexes {
        filtered: real_index.with_file_name(format!("{unique}.filtered.index")),
        original: real_index.with_file_name(format!("{unique}.original.index")),
        result: real_index.with_file_name(format!("{unique}.result.index")),
        untracked: real_index.with_file_name(format!("{unique}.untracked.index")),
    };
    fs::copy(&real_index, &temporary.original)?;
    fs::copy(&temporary.original, &temporary.filtered)?;
    fs::copy(&temporary.original, &temporary.result)?;
    let staged = run(
        git,
        root,
        &[
            "diff",
            "--cached",
            "--name-only",
            "--no-renames",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
        ],
        &temporary.original,
        None,
        cancel,
    )?;
    if staged.len() >= MAX_COMMAND_BYTES {
        bail!(conduit::i18n::text("git.stash.list_too_large"));
    }
    let excluded: Vec<_> = staged
        .split_terminator('\0')
        .filter(|p| !paths.contains(*p))
        .collect();
    restore_index(git, root, &temporary.filtered, &excluded, cancel)?;
    let mut lock = locks::acquire(&real_index.with_file_name("index.lock"), cancel)?;
    if !locks::same_index(&real_index, &temporary.original)? {
        bail!(conduit::i18n::text("git.stash.files_changed"));
    }
    validate_target(git, root, target, cancel)?;
    // Apply by object identity so an external push cannot make us restore a
    // different stash. Work in a private index; Git can reset it on failures.
    let applied = run(
        git,
        root,
        &["stash", "apply", "--index", &entry.oid],
        &temporary.filtered,
        None,
        cancel,
    );
    // Preserve all unrelated staged entries, including on conflict/cancellation.
    // Publish conflict stages from the private index so the existing resolver works.
    let finish = AtomicBool::new(false);
    let names: Vec<_> = paths.iter().map(String::as_str).collect();
    let zero = "0".repeat(entry.oid.len());
    let mut records: Vec<_> = names
        .iter()
        .map(|path| format!("0 {zero}\t{path}"))
        .collect();
    for batch in names.chunks(64) {
        let mut args = vec!["--literal-pathspecs", "ls-files", "--stage", "-z", "--"];
        args.extend_from_slice(batch);
        let entries = run(git, root, &args, &temporary.filtered, None, &finish)?;
        if entries.len() >= MAX_COMMAND_BYTES {
            bail!(conduit::i18n::text("git.stash.list_too_large"));
        }
        records.extend(entries.split_terminator('\0').map(str::to_owned));
    }
    if !records.is_empty() {
        let records: Vec<_> = records.iter().map(String::as_str).collect();
        run(
            git,
            root,
            &["update-index", "-z", "--index-info"],
            &temporary.result,
            Some(&records),
            &finish,
        )?;
    }
    fs::copy(&temporary.result, &lock.path)?;
    fs::rename(&lock.path, &real_index)?;
    lock.owned = false;
    applied.map_err(|error| error.context(conduit::i18n::text("git.stash.apply_failed")))?;
    if list(git, root, cancel)
        .map_err(|error| error.context(conduit::i18n::text("git.stash.applied_kept")))?
        != before
    {
        bail!(conduit::i18n::text("git.stash.applied_kept"));
    }
    run_git(git, root, &["stash", "drop", &entry.reference], cancel)
        .map_err(|error| error.context(conduit::i18n::text("git.stash.applied_kept")))?;
    Ok(())
}
