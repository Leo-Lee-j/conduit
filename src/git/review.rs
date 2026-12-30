//! Recheck a review's file scope using fresh status, never the viewer's old status flags.
use super::*;

pub fn review_file_diff(
    workspace: &Path,
    path: &str,
    scope: FileDiffScope,
    cancel: &AtomicBool,
) -> Result<FileDiff> {
    read_review_file(workspace, path, scope, cancel, false)
}

/// An unattended review must never open an untracked file or a rename outside the selected scope.
pub fn automatic_review_diff(
    workspace: &Path,
    path: &str,
    cancel: &AtomicBool,
) -> Result<FileDiff> {
    read_review_file(workspace, path, FileDiffScope::All, cancel, true)
}

fn read_review_file(
    workspace: &Path,
    path: &str,
    scope: FileDiffScope,
    cancel: &AtomicBool,
    tracked_only: bool,
) -> Result<FileDiff> {
    let git =
        resolve_git().ok_or_else(|| anyhow!(conduit::i18n::text("review.evidence_unavailable")))?;
    let root = run_git(&git, workspace, &["rev-parse", "--show-toplevel"], cancel)?;
    let root = Path::new(root.trim());
    let before = branches::context(&git, root, cancel)?;
    let status = || {
        let output = run_git_bounded(
            &git,
            root,
            &[
                "--no-optional-locks",
                "--literal-pathspecs",
                "status",
                "--porcelain=v1",
                "-z",
                "--untracked-files=all",
            ],
            cancel,
            MAX_COMMAND_BYTES,
            COMMAND_TIMEOUT,
            true,
        )?;
        if output.truncated {
            bail!(conduit::i18n::text("review.evidence_unavailable"));
        }
        // A path-filtered status loses the old path of renames and changes patch identity.
        Ok(output.text)
    };
    let initial = status()?;
    let file = parse_status(initial.as_bytes())
        .into_iter()
        .find(|file| file.path == path);
    let diff = if let Some(file) = file {
        if tracked_only
            && (file.untracked()
                || file.original.is_some()
                || file.conflicted()
                || file.index == 'A')
        {
            return Ok(FileDiff {
                patch: String::new(),
                notes: vec![],
            });
        }
        if tracked_only {
            file_diff_with_context(root, &file, scope, cancel, 3)?
        } else {
            load_file_diff_scoped(root, &file, scope, cancel)?
        }
    } else {
        // Clean, deleted-untracked or newly ignored paths no longer have this review's patch.
        FileDiff {
            patch: String::new(),
            notes: vec![],
        }
    };
    if before != branches::context(&git, root, cancel)? || initial != status()? {
        bail!(conduit::i18n::text("review.evidence_unavailable"));
    }
    Ok(diff)
}
