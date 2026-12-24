//! Remove tracked paths from the index while leaving their working-tree files intact.
use super::*;
use std::path::Component;

pub(super) fn untrack_files(
    git: &Path,
    workspace: &Path,
    files: &[ChangedFile],
    target: &CommitTarget,
    cancel: &AtomicBool,
) -> Result<()> {
    if files.is_empty() {
        bail!(conduit::i18n::text("git_ui.no_files_to_untrack"));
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
    let mut pathspecs = Vec::with_capacity(files.len());
    // Validate every path before changing the index. Literal pathspecs prevent
    // filenames beginning with Git's pathspec magic from selecting other files.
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
            || file.index == ' '
            || file.index == '?'
            || file.conflicted()
            || file.original.is_some()
            || !current.contains(file)
        {
            bail!(conduit::i18n::text("git_ui.invalid_untrack_path"));
        }
        let absolute = root.join(path);
        let parent = absolute.parent().unwrap().canonicalize()?;
        let metadata = fs::symlink_metadata(&absolute)?;
        if !parent.starts_with(&root) || metadata.is_dir() {
            bail!(conduit::i18n::text("git_ui.invalid_untrack_path"));
        }
        pathspecs.push(format!(":(literal){}", file.path));
    }
    if cancel.load(Ordering::Acquire) {
        bail!(conduit::i18n::text("git.git_read_cancelled"));
    }
    let mut args = vec!["rm", "--cached", "--force", "--"];
    args.extend(pathspecs.iter().map(String::as_str));
    run_git(git, &root, &args, cancel)?;
    Ok(())
}
