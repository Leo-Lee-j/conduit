//! Delete reviewed working-tree files without changing the staging area.
use super::*;

pub(super) fn delete_files(
    git: &Path,
    workspace: &Path,
    files: &[ChangedFile],
    target: &CommitTarget,
    cancel: &AtomicBool,
) -> Result<()> {
    if files.is_empty() {
        bail!(conduit::i18n::text("git_ui.no_files_to_delete"));
    }
    if commit_target(git, workspace, cancel)? != *target {
        bail!(conduit::i18n::text(
            "git.discard.branch_head_or_staging_area_changed_refresh"
        ));
    }
    let root = run_git(git, workspace, &["rev-parse", "--show-toplevel"], cancel)?;
    let root = Path::new(root.trim()).canonicalize()?;
    let status = run_git(
        git,
        &root,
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
    let mut paths = std::collections::HashSet::new();
    // Validate the whole batch before deleting anything. Never recurse into
    // directories/submodules or traverse a parent link outside the worktree.
    for file in files {
        let path = Path::new(&file.path);
        if file.path.is_empty()
            || file.path.contains(['\0', ':'])
            || path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
            || file.path.split(['/', '\\']).any(|part| {
                part.is_empty() || part == "." || part == ".." || part.eq_ignore_ascii_case(".git")
            })
            || !paths.insert(file.path.clone())
        {
            bail!(conduit::i18n::text("git_ui.invalid_delete_path"));
        }
        let absolute = root.join(path);
        let parent = absolute.parent().unwrap().canonicalize()?;
        let metadata = match fs::symlink_metadata(&absolute) {
            Ok(metadata) => Some(metadata),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        if !parent.starts_with(&root)
            || metadata.as_ref().is_some_and(|metadata| metadata.is_dir())
            || (metadata.is_none() && file.index != 'D' && file.worktree != 'D')
        {
            bail!(conduit::i18n::text("git_ui.invalid_delete_path"));
        }
        if file.conflicted() || !current.contains(file) {
            bail!(conduit::i18n::text("git_ui.delete_status_changed"));
        }
    }
    for file in files {
        if cancel.load(Ordering::Acquire) {
            bail!(conduit::i18n::text("git.git_read_cancelled"));
        }
        match fs::remove_file(root.join(&file.path)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| {
                    conduit::i18n::format("git_ui.delete_failed", &[("path", file.path.clone())])
                });
            }
        }
    }
    Ok(())
}
