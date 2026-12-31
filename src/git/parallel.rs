//! Serialize linked worktree creation under the normal Git operation interlock.
use super::*;

#[derive(Clone, Debug)]
pub struct Created {
    pub id: u64,
    pub paths: [Result<PathBuf, String>; 2],
}

fn changed() -> anyhow::Error {
    anyhow!(conduit::i18n::text("workflow.trial_changed"))
}

fn status(git: &Path, path: &Path, cancel: &AtomicBool) -> Result<String> {
    bounded(
        git,
        path,
        &[
            "--no-optional-locks",
            "-c",
            "core.quotepath=false",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
        ],
        cancel,
    )
}

fn bounded(git: &Path, path: &Path, args: &[&str], cancel: &AtomicBool) -> Result<String> {
    let output = run_git_bounded(
        git,
        path,
        args,
        cancel,
        MAX_COMMAND_BYTES,
        COMMAND_TIMEOUT,
        true,
    )?;
    if output.truncated {
        bail!(conduit::i18n::text("review.evidence_limit"));
    }
    Ok(output.text)
}

fn add(workspace: &Path, request: BranchRequest, cancel: &AtomicBool) -> Result<PathBuf> {
    let BranchAction::Worktree {
        path,
        new_branch: Some(branch),
    } = &request.action
    else {
        return Err(changed());
    };
    if cancel.load(Ordering::Acquire) || path.try_exists()? || path.parent() != workspace.parent() {
        return Err(changed());
    }
    let expected = BranchContext {
        current_ref: Some(format!("refs/heads/{branch}")),
        head: request.expected.head.clone(),
    };
    let result = branches::operate_branch(workspace, request, cancel);
    if let Some(error) = result.error {
        bail!(error);
    }
    let created = result.worktree_created.ok_or_else(changed)?;
    let git = resolve_git().ok_or_else(changed)?;
    if branches::context(&git, &created, cancel)? != expected
        || repository_scope(&created) != repository_scope(workspace)
        || !status(&git, &created, cancel)?.trim().is_empty()
    {
        return Err(changed());
    }
    Ok(created)
}

impl OperationProbe {
    pub fn start_parallel(path: PathBuf, id: u64, requests: [BranchRequest; 2]) -> Self {
        let mut probe = Self::spawn(path, move |workspace, cancel| {
            let paths = requests
                .map(|request| add(workspace, request, cancel).map_err(|e| format!("{e:#}")));
            let error = paths.iter().find_map(|p| p.as_ref().err().cloned());
            Ok(OperationResult {
                parallel: Some(Box::new(Created { id, paths })),
                committed: false,
                retry_completed: false,
                retry_tag: None,
                worktree_created: None,
                message: conduit::i18n::text("workflow.trial_created"),
                error,
            })
        });
        probe.progress_key = "workflow.trial_creating";
        probe
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeBlock {
    BaseChanged,
    Integration,
    Pending,
    NoCommit,
    SourceDirty,
    Diverged,
}

#[derive(Clone, Debug)]
pub struct Comparison {
    pub branch: BranchInfo,
    pub committed: String,
    pub pending: String,
    pub blocked: Option<MergeBlock>,
}

impl Comparison {
    pub fn request(&self, base: &BranchContext, kind: ComparisonKind) -> ComparisonRequest {
        let oid = base.head.clone().unwrap_or_default();
        ComparisonRequest {
            selected: BranchInfo {
                name: oid.chars().take(12).collect(),
                full_ref: base.current_ref.clone().unwrap_or_default(),
                oid,
                remote: false,
                upstream: None,
                upstream_remote: None,
                upstream_ref: None,
                occupied: None,
            },
            expected: BranchContext {
                head: Some(self.branch.oid.clone()),
                current_ref: Some(self.branch.full_ref.clone()),
            },
            kind,
        }
    }
}

/// Compare committed changes to the exact starting commit. Never fold local edits into a merge.
pub fn compare(
    source: &Path,
    base: &BranchContext,
    path: &Path,
    name: &str,
    cancel: &AtomicBool,
) -> Result<Comparison> {
    let git = resolve_git().ok_or_else(changed)?;
    let oid = base
        .head
        .as_deref()
        .filter(|oid| matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(changed)?;
    if !path.join(".git").is_file() || repository_scope(path) != repository_scope(source) {
        return Err(changed());
    }
    let (current, branches, state, _, _) = branches::metadata(&git, source, cancel)?;
    let branch = branches
        .into_iter()
        .find(|b| !b.remote && b.name == name)
        .ok_or_else(changed)?;
    let expected = BranchContext {
        head: Some(branch.oid.clone()),
        current_ref: Some(branch.full_ref.clone()),
    };
    if branches::context(&git, path, cancel)? != expected {
        return Err(changed());
    }
    let committed = bounded(
        &git,
        path,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--stat",
            oid,
            &branch.oid,
            "--",
        ],
        cancel,
    )?;
    let mut pending = status(&git, path, cancel)?;
    if !pending.trim().is_empty() {
        let stat = bounded(
            &git,
            path,
            &[
                "-c",
                "core.quotepath=false",
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--stat",
                &branch.oid,
                "--",
            ],
            cancel,
        )?;
        if !stat.trim().is_empty() {
            pending.push('\n');
            pending.push_str(&stat);
        }
    }
    let blocked = if current != *base {
        Some(MergeBlock::BaseChanged)
    } else if state.is_some() || branches::integration_state(&git, path, cancel)?.is_some() {
        Some(MergeBlock::Integration)
    } else if !pending.trim().is_empty() {
        Some(MergeBlock::Pending)
    } else if branch.oid == oid {
        Some(MergeBlock::NoCommit)
    } else if !status(&git, source, cancel)?.trim().is_empty() {
        Some(MergeBlock::SourceDirty)
    } else if run_git(
        &git,
        source,
        &["merge-base", "--is-ancestor", oid, &branch.oid],
        cancel,
    )
    .is_err()
    {
        Some(MergeBlock::Diverged)
    } else {
        None
    };
    if branches::context(&git, path, cancel)? != expected {
        return Err(changed());
    }
    Ok(Comparison {
        branch,
        committed,
        pending,
        blocked,
    })
}
