//! Restore exactly the reviewed file, including its index entry and rename source.
use super::*;

#[cfg(test)]
pub(super) fn discard_file(
    git: &Path,
    workspace: &Path,
    file: &ChangedFile,
    target: &CommitTarget,
    cancel: &AtomicBool,
) -> Result<()> {
    discard_files(git, workspace, std::slice::from_ref(file), target, cancel)
}

pub(super) fn discard_files(
    git: &Path,
    workspace: &Path,
    files: &[ChangedFile],
    target: &CommitTarget,
    cancel: &AtomicBool,
) -> Result<()> {
    if files.is_empty() {
        bail!(conduit::i18n::text("git_ui.no_files_to_discard"));
    }
    if commit_target(git, workspace, cancel)? != *target {
        bail!(conduit::i18n::text(
            "git.discard.branch_head_or_staging_area_changed_refresh"
        ));
    }
    let root = run_git(git, workspace, &["rev-parse", "--show-toplevel"], cancel)?;
    let root = Path::new(root.trim());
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
    let mut all_paths = std::collections::HashSet::new();
    let mut tracked_paths = Vec::new();
    let mut clean_paths = Vec::new();
    for file in files {
        if !current.contains(file) {
            bail!(conduit::i18n::text(
                "git.discard.file_status_changed_refresh_before_discarding_again"
            ));
        }
        let mut paths = vec![file.path.as_str()];
        if (file.index == 'R' || file.worktree == 'R')
            && let Some(original) = file.original.as_deref()
        {
            paths.push(original);
        }
        for path in &paths {
            if path.is_empty()
                || path.contains(['\0', ':'])
                || Path::new(path)
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
                || path
                    .split(['/', '\\'])
                    .any(|c| c == ".." || c == "." || c.is_empty())
                || !all_paths.insert((*path).to_owned())
            {
                bail!(conduit::i18n::format(
                    "git.discard.discard_path_must_be_a_file_inside",
                    &[("path", path.to_string())]
                ));
            }
            // Never recurse into untracked directories or submodule working trees.
            if fs::symlink_metadata(root.join(path)).is_ok_and(|metadata| metadata.is_dir()) {
                bail!(conduit::i18n::format(
                    "git.discard.cannot_discard_directories_or_submodules_from_the",
                    &[("path", path.to_string())]
                ));
            }
        }
        if file.untracked() {
            clean_paths.push(file.path.as_str());
        } else {
            tracked_paths.push(file.path.as_str());
            if target.head.is_some()
                && (file.index == 'R' || file.worktree == 'R')
                && let Some(original) = file.original.as_deref()
            {
                tracked_paths.push(original);
            }
            if target.head.is_none() {
                clean_paths.push(file.path.as_str());
            }
        }
    }
    if current
        .iter()
        .any(|other| !files.contains(other) && all_paths.contains(other.path.as_str()))
    {
        bail!(conduit::i18n::text(
            "git.discard.the_original_path_of_the_renamed_file"
        ));
    }
    if target.head.is_some() && !tracked_paths.is_empty() {
        if cancel.load(Ordering::Acquire) {
            bail!(conduit::i18n::text("git.git_read_cancelled"));
        }
        let mut args = vec![
            "--literal-pathspecs",
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "--",
        ];
        args.extend(tracked_paths);
        run_git(git, root, &args, cancel)?;
    } else if target.head.is_none() && !tracked_paths.is_empty() {
        // Before the first commit every index entry is an addition.
        if cancel.load(Ordering::Acquire) {
            bail!(conduit::i18n::text("git.git_read_cancelled"));
        }
        let mut args = vec!["--literal-pathspecs", "rm", "--cached", "-f", "--"];
        args.extend(tracked_paths.iter().copied());
        run_git(git, root, &args, cancel)?;
    }
    if !clean_paths.is_empty() {
        if cancel.load(Ordering::Acquire) {
            bail!(conduit::i18n::text("git.git_read_cancelled"));
        }
        let mut args = vec!["--literal-pathspecs", "clean", "-f", "--"];
        args.extend(clean_paths);
        run_git(git, root, &args, cancel)?;
    }
    Ok(())
}
