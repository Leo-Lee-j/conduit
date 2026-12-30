//! Git snapshots, bounded comparisons, and explicit repository operations.
//!
//! Snapshot probes only execute non-mutating branch/ref queries, status and diff.
//! `--no-optional-locks` keeps `status`/`diff` from taking the index lock, so
//! viewing the panel never competes with the CLI's own Git commands. Output is
//! bounded and every probe runs on its own thread with a timeout and a killed
//! process tree, mirroring the CLI version probe.
use crate::child::{Child, available};
use anyhow::{Context, Result, anyhow, bail};
mod branches;
mod compare;
pub mod conflicts;
mod delete;
mod discard;
mod ignored;
mod locks;
mod log;
pub mod observation;
pub mod parallel;
mod push_preview;
mod review;
mod selected;
mod stash;
mod untrack;
pub use branches::{
    BranchAction, BranchContext, BranchInfo, BranchRequest, IntegrationState, RunConflict,
    repository_scope, worktree_branch,
};
pub use compare::{
    Comparison, ComparisonKind, ComparisonRequest, load_comparison, load_comparison_diff,
};
pub use ignored::ignored_paths;
pub use log::{
    CommitDetails, CommitDiffRequest, History, HistoryQuery, LogCommit, load_commit_details,
    load_commit_diff, load_history,
};
pub use push_preview::{PushPreview, load_push_preview};
pub use review::{automatic_review_diff, review_file_diff};
pub use stash::{StashEntry, StashProbe};
use std::{
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

/// Files listed in the panel; beyond this only a note is shown.
pub const MAX_FILES: usize = 2_000;
pub const MAX_BRANCHES: usize = 2_000;
/// Bytes of the selected diff kept for commit-message generation.
pub const MAX_DIFF_BYTES: usize = 200 * 1024;
/// Hard cap on the bytes read from one Git command (the rest is drained).
const MAX_COMMAND_BYTES: usize = 512 * 1024;
/// Upper bound for a single file diff shown in the diff window.
const MAX_FILE_DIFF_BYTES: usize = 4 * 1024 * 1024;
/// Context large enough that Git emits the whole file on both sides, so the
/// viewer can reveal unchanged lines instead of merely widening hunk context.
const FULL_FILE_CONTEXT_LINES: usize = 1_000_000;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const READ_CHUNK: usize = 64 * 1024;

/// Resolve a worktree's local scope without starting Git on the UI thread.
/// A `.git` file marks a linked worktree; directories inside one repository
/// share its index, while separate linked worktrees have separate indexes.
pub fn worktree_root(path: &Path) -> PathBuf {
    path.ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
        .unwrap_or(path)
        .to_path_buf()
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChangedFile {
    /// Porcelain v1 index status (`X`).
    pub index: char,
    /// Porcelain v1 worktree status (`Y`).
    pub worktree: char,
    pub path: String,
    /// Previous path for renames/copies.
    pub original: Option<String>,
}

impl ChangedFile {
    /// Status code that best describes the change for display purposes.
    fn code(&self) -> char {
        if self.worktree != ' ' && self.worktree != '?' {
            self.worktree
        } else {
            self.index
        }
    }

    /// Collapsed sidebar group: untracked and added files count as additions,
    /// deletions stay separate, and every other status is a modification.
    pub fn kind(&self) -> ChangeKind {
        ChangeKind::from_code(self.code())
    }

    pub fn staged(&self) -> bool {
        self.index != ' ' && self.index != '?'
    }

    /// A file is ready to commit only when all of its changes are staged.
    pub fn fully_staged(&self) -> bool {
        self.staged() && !self.unstaged() && !self.conflicted()
    }

    pub fn unstaged(&self) -> bool {
        self.worktree != ' ' && self.worktree != '?'
    }

    pub fn untracked(&self) -> bool {
        self.index == '?' && self.worktree == '?'
    }

    pub fn conflicted(&self) -> bool {
        matches!(
            (self.index, self.worktree),
            ('D', 'D')
                | ('A', 'U')
                | ('U', 'D')
                | ('U', 'A')
                | ('D', 'U')
                | ('A', 'A')
                | ('U', 'U')
        )
    }
}

/// Collapsed change groups shown in the Git sidebar, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Added,
    Modified,
    Deleted,
}

impl ChangeKind {
    pub fn from_code(code: char) -> Self {
        match code {
            '?' | 'A' => Self::Added,
            'D' => Self::Deleted,
            _ => Self::Modified,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Added => conduit::i18n::text_static("git_state.added"),
            Self::Modified => conduit::i18n::text_static("git_state.modified"),
            Self::Deleted => conduit::i18n::text_static("git_state.deleted"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub branch: String,
    pub tags: Vec<String>,
    pub files: Vec<ChangedFile>,
    pub notes: Vec<String>,
    pub target: CommitTarget,
}

/// Match the commit panel's whole-file selection without staging anything.
/// Read on demand so a busy workspace can keep editing after the last refresh.
pub fn generation_patch(
    workspace: &Path,
    target: &CommitTarget,
    files: &[ChangedFile],
    cancel: &AtomicBool,
) -> Result<String> {
    let git = resolve_git()
        .ok_or_else(|| anyhow!(conduit::i18n::text("git.git_exe_not_found_install_git_or")))?;
    let root = worktree_root(workspace);
    let check_target = || -> Result<()> {
        if commit_target(&git, &root, cancel)? != *target {
            bail!(conduit::i18n::text(
                "git.branch_or_staging_area_changed_while_reading"
            ));
        }
        Ok(())
    };
    check_target()?;
    let mut patch = String::new();
    if let Some(head) = target.head.as_deref() {
        // Bound the Windows command line and keep both sides of renames together.
        for batch in files.chunks(64) {
            let mut args = vec![
                "--no-optional-locks",
                "--no-pager",
                "--literal-pathspecs",
                "-c",
                "core.quotepath=false",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                head,
                "--",
            ];
            let base = args.len();
            for file in batch.iter().filter(|file| !file.untracked()) {
                args.push(&file.path);
                if (file.index == 'R' || file.worktree == 'R')
                    && let Some(original) = &file.original
                {
                    args.push(original);
                }
            }
            if args.len() == base {
                continue;
            }
            let output = run_git_bounded(
                &git,
                &root,
                &args,
                cancel,
                MAX_DIFF_BYTES + 1,
                COMMAND_TIMEOUT,
                true,
            )?;
            patch.push_str(&output.text);
            if patch.len() > MAX_DIFF_BYTES {
                break;
            }
        }
    }
    // Git diff omits untracked files. Only open explicitly checked regular files.
    for file in files
        .iter()
        .filter(|file| file.untracked() || target.head.is_none())
    {
        if cancel.load(Ordering::Acquire) {
            bail!(conduit::i18n::text("git.git_read_cancelled"));
        }
        if patch.len() > MAX_DIFF_BYTES {
            break;
        }
        if file.worktree == 'D' {
            continue;
        }
        let path = conflicts::checked_path(&root, &file.path)?;
        if !path.is_file() {
            bail!(conduit::i18n::format(
                "git.unable_to_read_file",
                &[("path", file.path.clone())]
            ));
        }
        let content = read_file_content(&root, &file.path)?;
        patch.push_str(&added_file_patch(&file.path, content.text.as_deref()));
    }
    check_target()?;
    if patch.is_empty() {
        bail!(conduit::i18n::text("git.generation_no_changes"));
    }
    Ok(truncate_diff(patch))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FileDiffScope {
    Staged,
    Unstaged,
    #[default]
    All,
}

impl FileDiffScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::Staged => conduit::i18n::text_static("git.staged_to_commit"),
            Self::Unstaged => conduit::i18n::text_static("git.unstaged"),
            Self::All => conduit::i18n::text_static("git.all_changes"),
        }
    }
}

/// Patch for one file in the selected comparison scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub patch: String,
    pub notes: Vec<String>,
}

/// Identity of the index and HEAD the user reviewed before clicking Commit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommitTarget {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub staged: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branch {
    pub name: String,
    pub remote: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub current: String,
    pub detached: bool,
    pub branches: Vec<Branch>,
    pub truncated: bool,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: Option<usize>,
    pub context: BranchContext,
    pub branch_info: Vec<BranchInfo>,
    pub integration: Option<IntegrationState>,
    pub conflicts: Vec<String>,
    pub remotes: Vec<String>,
}

impl Repository {
    pub(crate) fn incoming_fetch_target(&self) -> Option<IncomingFetchTarget> {
        (!self.remotes.is_empty()).then(|| IncomingFetchTarget {
            branch: self.context.current_ref.clone(),
            remotes: self.remotes.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IncomingFetchTarget {
    branch: Option<String>,
    remotes: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum Operation {
    Stage {
        files: Vec<String>,
        target: CommitTarget,
    },
    /// Refresh existing index entries, including manually staged new files.
    StageTracked {
        files: Vec<String>,
        target: CommitTarget,
    },
    Unstage {
        files: Vec<String>,
        target: CommitTarget,
    },
    Stash {
        files: Vec<ChangedFile>,
        target: CommitTarget,
    },
    StashPop {
        entry: StashEntry,
        target: CommitTarget,
    },
    #[cfg(test)]
    Discard {
        file: ChangedFile,
        target: CommitTarget,
    },
    DiscardFiles {
        files: Vec<ChangedFile>,
        target: CommitTarget,
    },
    /// Delete working-tree files while preserving their index entries.
    DeleteFiles {
        files: Vec<ChangedFile>,
        target: CommitTarget,
    },
    /// Remove tracked files from the index while preserving their worktree contents.
    UntrackFiles {
        files: Vec<ChangedFile>,
        target: CommitTarget,
    },
    Branch(Box<BranchRequest>),
    ResolveConflict(Box<conflicts::Resolution>),
    Commit {
        /// Worktree paths to stage right before committing, so a checked file
        /// is committed as it is on disk (changelist-style commits).
        stage: Vec<String>,
        /// None commits the full index; Some commits only these staged paths.
        files: Option<Vec<String>>,
        message: String,
        target: CommitTarget,
        push: bool,
        tag: Option<String>,
    },
    RetryTag(TagRetry),
}

#[derive(Clone, Debug)]
pub struct TagRetry {
    pub branch: String,
    pub remote: String,
    pub remote_url: String,
    pub merge: String,
    pub tag: String,
    pub oid: String,
}

#[derive(Clone, Debug)]
pub struct RemoteTags {
    pub branch: String,
    pub remote: String,
    pub names: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct OperationResult {
    pub parallel: Option<Box<parallel::Created>>,
    pub retry_completed: bool,
    pub retry_tag: Option<TagRetry>,
    pub committed: bool,
    pub message: String,
    pub error: Option<String>,
    pub worktree_created: Option<PathBuf>,
}

impl Snapshot {
    pub fn staged_count(&self) -> usize {
        self.files.iter().filter(|file| file.fully_staged()).count()
    }

    pub fn unstaged_count(&self) -> usize {
        self.files.iter().filter(|file| file.unstaged()).count()
    }

    pub fn untracked_count(&self) -> usize {
        self.files.iter().filter(|file| file.untracked()).count()
    }

    pub fn is_clean(&self) -> bool {
        self.files.is_empty()
    }
}

/// Background probe for one workspace snapshot, modelled on `cli::VersionProbe`.
pub struct Probe<T> {
    pub path: PathBuf,
    pub events: Receiver<Result<T, String>>,
    cancelled: Arc<AtomicBool>,
    progress_key: &'static str,
}

pub type GitProbe = Probe<Snapshot>;
pub type BranchProbe = Probe<Repository>;
pub type OperationProbe = Probe<OperationResult>;
pub type RemoteTagsProbe = Probe<RemoteTags>;

impl<T: Send + 'static> Probe<T> {
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn test_pending(path: PathBuf) -> Self {
        let (_, events) = mpsc::channel();
        Self {
            path,
            events,
            cancelled: Arc::new(AtomicBool::new(false)),
            progress_key: "git.progress.working",
        }
    }
    fn start_with(path: PathBuf, load: fn(&Path, &AtomicBool) -> Result<T>) -> Self {
        Self::spawn(path, load)
    }
    fn spawn(
        path: PathBuf,
        load: impl FnOnce(&Path, &AtomicBool) -> Result<T> + Send + 'static,
    ) -> Self {
        let (sender, events) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel = cancelled.clone();
        let workspace = path.clone();
        thread::spawn(move || {
            let result = load(&workspace, &cancel).map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
        });
        Self {
            path,
            events,
            cancelled,
            progress_key: "git.progress.working",
        }
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub fn cancellation_requested(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

impl GitProbe {
    pub fn start(path: PathBuf, cached_tags: Option<Vec<String>>) -> Self {
        Self::spawn(path, move |path, cancel| match cached_tags {
            Some(tags) => load_with_tags(path, cancel, Some(tags)),
            None => load(path, cancel),
        })
    }
}

impl BranchProbe {
    pub fn start(path: PathBuf) -> Self {
        Self::start_with(path, load_repository)
    }
}

impl RemoteTagsProbe {
    pub fn start(path: PathBuf) -> Self {
        Self::start_with(path, load_remote_tags)
    }
}

impl OperationProbe {
    pub fn start(path: PathBuf, operation: Operation) -> Self {
        let progress_key = match &operation {
            Operation::Stage { .. } | Operation::StageTracked { .. } => "git.progress.stage",
            Operation::Unstage { .. } => "git.progress.unstage",
            Operation::Stash { .. } => "git.stash.saving",
            Operation::StashPop { .. } => "git.stash.popping",
            #[cfg(test)]
            Operation::Discard { .. } => "git.progress.discard",
            Operation::DiscardFiles { .. } => "git.progress.discard",
            Operation::DeleteFiles { .. } => "git_ui.deleting_files",
            Operation::UntrackFiles { .. } => "git_ui.untracking_files",
            Operation::ResolveConflict(_) => "git.progress.resolve",
            Operation::Commit { push: true, .. } => "git.progress.commit_push",
            Operation::Commit { .. } => "git.progress.commit",
            Operation::RetryTag(_) => "git.progress.push",
            Operation::Branch(request) => match request.action {
                BranchAction::Update { .. } | BranchAction::CheckoutUpdate { .. } => {
                    "git.progress.update"
                }
                BranchAction::Push { .. } => "git.progress.push",
                _ => "git.progress.branch",
            },
        };
        let mut probe = Self::spawn(path, move |workspace, cancel| {
            Ok(operate(workspace, operation, cancel))
        });
        probe.progress_key = progress_key;
        probe
    }

    pub fn progress_label(&self) -> &'static str {
        conduit::i18n::text_static(self.progress_key)
    }

    pub(crate) fn fetch_incoming(path: PathBuf, target: IncomingFetchTarget) -> Self {
        let mut probe = Self::spawn(path, move |workspace, cancel| {
            branches::fetch_incoming(workspace, &target, cancel)?;
            Ok(OperationResult {
                parallel: None,
                retry_completed: false,
                retry_tag: None,
                committed: false,
                message: String::new(),
                error: None,
                worktree_created: None,
            })
        });
        probe.progress_key = "git.progress.fetch";
        probe
    }
}

impl<T> Drop for Probe<T> {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// Lightweight branch metadata, also read while the changes drawer is closed.
pub fn load_repository(workspace: &Path, cancel: &AtomicBool) -> Result<Repository> {
    let git = resolve_git()
        .ok_or_else(|| anyhow!(conduit::i18n::text("git.git_exe_not_found_install_git_or")))?;
    let inside = run_git(
        &git,
        workspace,
        &["rev-parse", "--is-inside-work-tree"],
        cancel,
    )?;
    if inside.trim() != "true" {
        bail!(conduit::i18n::text(
            "git.this_workspace_is_not_a_git_repository"
        ));
    }
    let expected_context = branches::context(&git, workspace, cancel)?;
    // symbolic-ref preserves the branch name even before the first commit.
    let symbolic = run_git(
        &git,
        workspace,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        cancel,
    );
    let (current, detached) = match symbolic {
        Ok(name) => (name.trim().to_string(), false),
        Err(_) => (
            run_git(&git, workspace, &["rev-parse", "--short", "HEAD"], cancel)?
                .trim()
                .to_string(),
            true,
        ),
    };
    let refs = run_git(
        &git,
        workspace,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(refname)%00%(symref)",
            "refs/heads",
            "refs/remotes",
        ],
        cancel,
    )?;
    let mut branches = parse_branches(&refs);
    if !detached
        && !branches
            .iter()
            .any(|branch| !branch.remote && branch.name == current)
    {
        branches.insert(
            0,
            Branch {
                name: current.clone(),
                remote: false,
            },
        );
    }
    let truncated = branches.len() > MAX_BRANCHES || refs.len() >= MAX_COMMAND_BYTES;
    // Keep the selected branch visible even in repositories with many refs.
    branches.sort_by_key(|branch| branch.remote || branch.name != current);
    branches.truncate(MAX_BRANCHES);
    let upstream = if detached {
        None
    } else {
        run_git(
            &git,
            workspace,
            &["rev-parse", "--symbolic-full-name", "@{upstream}"],
            cancel,
        )
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    };
    let (ahead, behind) =
        if let Some((head, tracking)) = expected_context.head.as_deref().zip(upstream.as_deref()) {
            run_git(
                &git,
                workspace,
                &[
                    "rev-list",
                    "--left-right",
                    "--count",
                    &format!("{head}...{tracking}"),
                ],
                cancel,
            )
            .ok()
            .and_then(|output| {
                let mut counts = output.split_whitespace();
                Some((
                    counts.next()?.parse().ok()?,
                    Some(counts.next()?.parse().ok()?),
                ))
            })
            .unwrap_or((0, None))
        } else {
            let ahead = run_git(
                &git,
                workspace,
                &["rev-list", "--count", "HEAD", "--not", "--remotes"],
                cancel,
            )
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(0);
            (ahead, None)
        };
    let (context, branch_info, integration, conflicts, remotes) =
        branches::metadata(&git, workspace, cancel)?;
    if context != expected_context {
        bail!(conduit::i18n::text(
            "git.branches.branch_or_head_changed_while_reading_refresh"
        ));
    }
    Ok(Repository {
        current,
        detached,
        branches,
        truncated,
        upstream: upstream.map(|value| {
            value
                .strip_prefix("refs/remotes/")
                .or_else(|| value.strip_prefix("refs/heads/"))
                .unwrap_or(&value)
                .to_string()
        }),
        ahead,
        behind,
        context,
        branch_info,
        integration,
        conflicts,
        remotes,
    })
}

fn parse_branches(refs: &str) -> Vec<Branch> {
    refs.lines()
        .filter_map(|line| {
            let (name, symbolic) = line.split_once('\0')?;
            if !symbolic.is_empty() {
                return None;
            }
            let (name, remote) = if let Some(name) = name.strip_prefix("refs/heads/") {
                (name, false)
            } else {
                (name.strip_prefix("refs/remotes/")?, true)
            };
            Some(Branch {
                name: name.to_string(),
                remote,
            })
        })
        .collect()
}

/// Locate `git.exe` through PATH, then the usual Windows install locations.
pub fn resolve_git() -> Option<PathBuf> {
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            let candidate = directory.join("git.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let mut candidates = vec![];
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(program_files).join("Git/cmd/git.exe"));
    }
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local_app_data).join("Programs/Git/cmd/git.exe"));
    }
    candidates.into_iter().find(|path| path.is_file())
}

/// Read a read-only snapshot for `workspace`. Never writes to the repository.
pub fn load(workspace: &Path, cancel: &AtomicBool) -> Result<Snapshot> {
    load_with_tags(workspace, cancel, None)
}

fn load_with_tags(
    workspace: &Path,
    cancel: &AtomicBool,
    cached_tags: Option<Vec<String>>,
) -> Result<Snapshot> {
    if !workspace.is_dir() {
        bail!(conduit::i18n::format(
            "git.working_directory_does_not_exist",
            &[("arg0", format!("{}", workspace.display()))]
        ));
    }
    let git = resolve_git()
        .ok_or_else(|| anyhow!(conduit::i18n::text("git.git_exe_not_found_install_git_or")))?;
    let inside = match run_git(
        &git,
        workspace,
        &["rev-parse", "--is-inside-work-tree"],
        cancel,
    ) {
        Ok(output) => output,
        Err(error) => {
            let text = format!("{error:#}");
            if (text.contains("超时") || text.to_ascii_lowercase().contains("timed out"))
                || (text.contains("取消") || text.to_ascii_lowercase().contains("cancelled"))
                || (text.contains("未找到") || text.to_ascii_lowercase().contains("not found"))
            {
                return Err(error);
            }
            bail!(conduit::i18n::text(
                "git.this_workspace_is_not_a_git_repository"
            ));
        }
    };
    if inside.trim() != "true" {
        bail!(conduit::i18n::text(
            "git.this_workspace_is_not_a_git_repository"
        ));
    }
    let branch = run_git(
        &git,
        workspace,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        cancel,
    )
    .or_else(|_| {
        run_git(&git, workspace, &["rev-parse", "--short", "HEAD"], cancel)
            .map(|hash| format!("HEAD · {}", hash.trim()))
    })
    .map(|output| output.trim().to_string())
    .ok()
    .filter(|branch| !branch.is_empty())
    .unwrap_or_else(|| conduit::i18n::text_static("git.no_commits_yet").into());

    let target = commit_target(&git, workspace, cancel)?;

    let status_output = run_git(
        &git,
        workspace,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ],
        cancel,
    )?;
    let mut files = parse_status(status_output.as_bytes());
    let mut notes = vec![];
    if status_output.len() >= MAX_COMMAND_BYTES {
        notes.push(conduit::i18n::text_static("git.git_status_output_is_too_large_the").into());
    }
    if files.len() > MAX_FILES {
        files.truncate(MAX_FILES);
        notes.push(conduit::i18n::format(
            "git.too_many_changed_files_showing_the_first",
            &[("MAX_FILES", format!("{}", MAX_FILES))],
        ));
    }

    if files.iter().any(|file| file.untracked()) {
        notes.push(
            conduit::i18n::text_static("git.untracked_files_are_shown_as_added_files").into(),
        );
    }
    if commit_target(&git, workspace, cancel)? != target {
        bail!(conduit::i18n::text(
            "git.branch_or_staging_area_changed_while_reading"
        ));
    }
    let tags = match cached_tags {
        Some(tags) => tags,
        None => list_tags(&git, workspace, cancel)?,
    };
    Ok(Snapshot {
        branch,
        tags,
        files,
        notes,
        target,
    })
}

fn list_tags(git: &Path, workspace: &Path, cancel: &AtomicBool) -> Result<Vec<String>> {
    let output = run_git(
        git,
        workspace,
        &["for-each-ref", "--format=%(refname:strip=2)", "refs/tags"],
        cancel,
    )?;
    if output.len() >= MAX_COMMAND_BYTES {
        bail!(conduit::i18n::text("git.tag_list_is_too_long_to_generate"));
    }
    let mut tags: Vec<String> = output.lines().map(str::to_owned).collect();
    sort_tags(&mut tags);
    Ok(tags)
}

pub fn sort_tags(tags: &mut [String]) {
    tags.sort_by(|a, b| match (stable_tag(a), stable_tag(b)) {
        (Some(a), Some(b)) => b.cmp(&a),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.cmp(b),
    });
}

fn stable_tag(tag: &str) -> Option<semver::Version> {
    let version = semver::Version::parse(tag.strip_prefix('v')?).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

pub fn next_tag(
    tags: &[String],
    increment: crate::store::TagIncrement,
    step: usize,
) -> Result<String> {
    let step = u64::try_from(step)
        .ok()
        .filter(|step| *step > 0)
        .ok_or_else(|| {
            anyhow!(conduit::i18n::text(
                "git.increment_must_be_a_positive_integer"
            ))
        })?;
    use crate::store::TagIncrement;
    let Some(mut version) = tags.iter().filter_map(|tag| stable_tag(tag)).max() else {
        return Ok("v0.1.0".into());
    };
    loop {
        match increment {
            TagIncrement::Patch => {
                version.patch = version.patch.checked_add(step).ok_or_else(|| {
                    anyhow!(conduit::i18n::text("git.version_number_out_of_range"))
                })?
            }
            TagIncrement::Minor => {
                version.minor = version.minor.checked_add(step).ok_or_else(|| {
                    anyhow!(conduit::i18n::text("git.version_number_out_of_range"))
                })?;
                version.patch = 0;
            }
            TagIncrement::Major => {
                version.major = version.major.checked_add(step).ok_or_else(|| {
                    anyhow!(conduit::i18n::text("git.version_number_out_of_range"))
                })?;
                version.minor = 0;
                version.patch = 0;
            }
        }
        let candidate = format!("v{version}");
        if !tags.contains(&candidate) {
            return Ok(candidate);
        }
    }
}

fn validate_tag(git: &Path, workspace: &Path, tag: &str, cancel: &AtomicBool) -> Result<()> {
    if tag.is_empty() || tag.trim() != tag || tag.starts_with('-') {
        bail!(conduit::i18n::text("git.invalid_tag_name"));
    }
    let reference = format!("refs/tags/{tag}");
    run_git(git, workspace, &["check-ref-format", &reference], cancel).map_err(|_| {
        anyhow!(conduit::i18n::format(
            "git.invalid_tag_name_fa4f16",
            &[("tag", tag.to_string())]
        ))
    })?;
    if run_git(
        git,
        workspace,
        &["show-ref", "--verify", "--quiet", &reference],
        cancel,
    )
    .is_ok()
    {
        bail!(conduit::i18n::format(
            "git.tag_already_exists_choose_a_new_tag",
            &[("tag", tag.to_string())]
        ));
    }
    Ok(())
}

// Check only the actual Conduit release workflow in the staged tree, not arbitrary repositories.
fn validate_conduit_release(
    git: &Path,
    workspace: &Path,
    tag: &str,
    tree: &str,
    cancel: &AtomicBool,
) -> Result<()> {
    let workflow_path = format!("{tree}:.github/workflows/release.yml");
    let workflow = match run_git(git, workspace, &["show", &workflow_path], cancel) {
        Ok(value) => value,
        Err(_) => return Ok(()),
    };
    if !tag.starts_with('v')
        || !workflow.contains("Leo-Lee-j/conduit")
        || !workflow.contains("Tag must match Cargo.toml")
    {
        return Ok(());
    }
    let version = conduit::update::manifest::release_version(&tag[1..]).map_err(|_| {
        anyhow!(conduit::i18n::text(
            "git.conduit_release_tags_must_use_supported_version"
        ))
    })?;
    let cargo = run_git(
        git,
        workspace,
        &["show", &format!("{tree}:Cargo.toml")],
        cancel,
    )?;
    let value: toml::Value = toml::from_str(&cargo).context(conduit::i18n::text_static(
        "git.unable_to_parse_staged_cargo_toml",
    ))?;
    let package = value
        .get("package")
        .and_then(|p| p.as_table())
        .ok_or_else(|| {
            anyhow!(conduit::i18n::text(
                "git.staged_cargo_toml_is_missing_package"
            ))
        })?;
    if package.get("name").and_then(|x| x.as_str()) != Some("conduit") {
        return Ok(());
    }
    let actual = package
        .get("version")
        .and_then(|x| x.as_str())
        .ok_or_else(|| {
            anyhow!(conduit::i18n::text(
                "git.staged_cargo_toml_is_missing_version"
            ))
        })?;
    if version.to_string() != actual {
        bail!(conduit::i18n::format(
            "git.release_tag_does_not_match_staged_cargo",
            &[("tag", tag.to_string()), ("actual", actual.to_string())]
        ));
    }
    Ok(())
}

/// Read the patch for one changed file. Tracked files are compared against
/// HEAD, so the result includes both staged and unstaged edits. Untracked and
/// still-uncommitted added files are shown as a new file against an empty side.
pub fn load_file_diff(
    workspace: &Path,
    file: &ChangedFile,
    cancel: &AtomicBool,
) -> Result<FileDiff> {
    load_file_diff_scoped(workspace, file, FileDiffScope::All, cancel)
}

pub fn load_file_diff_scoped(
    workspace: &Path,
    file: &ChangedFile,
    scope: FileDiffScope,
    cancel: &AtomicBool,
) -> Result<FileDiff> {
    file_diff_with_context(workspace, file, scope, cancel, FULL_FILE_CONTEXT_LINES)
}

fn file_diff_with_context(
    workspace: &Path,
    file: &ChangedFile,
    scope: FileDiffScope,
    cancel: &AtomicBool,
    context_lines: usize,
) -> Result<FileDiff> {
    if !workspace.is_dir() {
        bail!(conduit::i18n::format(
            "git.working_directory_does_not_exist",
            &[("arg0", format!("{}", workspace.display()))]
        ));
    }
    let git = resolve_git()
        .ok_or_else(|| anyhow!(conduit::i18n::text("git.git_exe_not_found_install_git_or")))?;
    let root = run_git(&git, workspace, &["rev-parse", "--show-toplevel"], cancel).context(
        conduit::i18n::text_static("git.this_workspace_is_not_a_git_repository"),
    )?;
    let root = PathBuf::from(root.trim());
    let mut notes = vec![];
    let patch = if file.untracked() && scope == FileDiffScope::Staged {
        String::new()
    } else if file.untracked() {
        let content = read_file_content(&root, &file.path)?;
        if content.truncated {
            notes.push(conduit::i18n::format(
                "git.file_exceeds_mib_showing_the_beginning_only",
                &[("arg0", format!("{}", MAX_FILE_DIFF_BYTES / (1024 * 1024)))],
            ));
        }
        added_file_patch(&file.path, content.text.as_deref())
    } else if scope == FileDiffScope::All
        && run_git(&git, &root, &["rev-parse", "--verify", "HEAD"], cancel).is_err()
    {
        if file.kind() != ChangeKind::Added {
            bail!(conduit::i18n::text(
                "git.repository_has_no_commits_unable_to_compare"
            ));
        }
        notes
            .push(conduit::i18n::text_static("git.repository_has_no_commits_showing_as_an").into());
        let content = read_file_content(&root, &file.path)?;
        if content.truncated {
            notes.push(conduit::i18n::format(
                "git.file_exceeds_mib_showing_the_beginning_only",
                &[("arg0", format!("{}", MAX_FILE_DIFF_BYTES / (1024 * 1024)))],
            ));
        }
        added_file_patch(&file.path, content.text.as_deref())
    } else {
        let context = format!("--unified={context_lines}");
        let mut args = vec![
            "--no-optional-locks",
            "--no-pager",
            "--literal-pathspecs",
            "-c",
            "core.quotepath=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            &context,
        ];
        match scope {
            FileDiffScope::Staged => args.push("--cached"),
            FileDiffScope::Unstaged => {}
            FileDiffScope::All => args.push("HEAD"),
        }
        args.extend(["--", &file.path]);
        if let Some(original) = &file.original {
            args.push(original);
        }
        let output = run_git_bounded(
            &git,
            &root,
            &args,
            cancel,
            MAX_FILE_DIFF_BYTES,
            COMMAND_TIMEOUT,
            true,
        )?;
        if output.truncated {
            bail!(conduit::i18n::format(
                "git.file_diff_exceeds_mib_and_cannot_be",
                &[("arg0", format!("{}", MAX_FILE_DIFF_BYTES / (1024 * 1024)))]
            ));
        }
        output.text
    };
    Ok(FileDiff { patch, notes })
}

struct FileContent {
    text: Option<String>,
    truncated: bool,
}

fn read_file_content(root: &Path, path: &str) -> Result<FileContent> {
    if path.chars().any(char::is_control) {
        bail!(conduit::i18n::text(
            "git.git_file_path_contains_unsupported_control_characters"
        ));
    }
    let relative = Path::new(path);
    if relative.is_absolute()
        || relative.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        bail!(conduit::i18n::text(
            "git.git_file_path_is_outside_the_repository"
        ));
    }
    let canonical_root = fs::canonicalize(root)?;
    let absolute = fs::canonicalize(root.join(relative)).with_context(|| {
        conduit::i18n::format("git.unable_to_read_file", &[("path", path.to_string())])
    })?;
    if !absolute.starts_with(&canonical_root) {
        bail!(conduit::i18n::text(
            "git.git_file_path_is_outside_the_repository"
        ));
    }
    let mut file = File::open(&absolute)?;
    let mut bytes = Vec::new();
    file.by_ref()
        .take((MAX_FILE_DIFF_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    let truncated = bytes.len() > MAX_FILE_DIFF_BYTES;
    if truncated {
        bytes.truncate(MAX_FILE_DIFF_BYTES);
    }
    Ok(FileContent {
        text: decode_text(&bytes, truncated),
        truncated,
    })
}

fn decode_text(bytes: &[u8], truncated: bool) -> Option<String> {
    if bytes[..bytes.len().min(8 * 1024)].contains(&0) {
        return None;
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text.to_owned()),
        // A read cut through the last glyph is still text; a genuinely invalid
        // sequence is treated as binary, matching Git's own preview behavior.
        Err(error) if truncated && error.error_len().is_none() => {
            Some(String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned())
        }
        Err(_) => None,
    }
}

fn added_file_patch(path: &str, text: Option<&str>) -> String {
    let mut patch = format!("--- /dev/null\n+++ b/{path}\n");
    let Some(text) = text else {
        patch.push_str(&format!("Binary files /dev/null and b/{path} differ\n"));
        return patch;
    };
    if text.is_empty() {
        return patch;
    }
    let final_newline = text.ends_with('\n');
    let mut lines: Vec<&str> = text.split('\n').collect();
    if final_newline {
        lines.pop();
    }
    patch.push_str(&format!("@@ -0,0 +1,{} @@\n", lines.len()));
    for (index, line) in lines.iter().enumerate() {
        patch.push('+');
        patch.push_str(line);
        patch.push('\n');
        if index + 1 == lines.len() && !final_newline {
            patch.push_str("\\ No newline at end of file\n");
        }
    }
    patch
}

fn commit_target(git: &Path, workspace: &Path, cancel: &AtomicBool) -> Result<CommitTarget> {
    let branch = run_git(
        git,
        workspace,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        cancel,
    )
    .ok()
    .map(|value| value.trim().to_string());
    let head = run_git(git, workspace, &["rev-parse", "--verify", "HEAD"], cancel)
        .ok()
        .map(|value| value.trim().to_string());
    let staged = run_git(
        git,
        workspace,
        &[
            "--no-optional-locks",
            "diff",
            "--cached",
            "--raw",
            "--no-abbrev",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
        ],
        cancel,
    )?;
    if staged.len() >= MAX_COMMAND_BYTES {
        bail!(conduit::i18n::text(
            "git.selected.staged_file_list_exceeds_the_limit_commit"
        ));
    }
    Ok(CommitTarget {
        branch,
        head,
        staged,
    })
}

#[derive(Clone, Copy)]
enum IndexAction {
    Stage,
    StageTracked,
    Unstage,
}

fn update_index(
    git: &Path,
    workspace: &Path,
    files: &[String],
    target: &CommitTarget,
    action: IndexAction,
    cancel: &AtomicBool,
) -> Result<usize> {
    if files.is_empty() {
        bail!(conduit::i18n::text("git.select_files_to_operate_on"));
    }
    if commit_target(git, workspace, cancel)? != *target {
        bail!(conduit::i18n::text(
            "git.branch_head_or_staging_area_changed_refresh"
        ));
    }
    for path in files {
        if path.is_empty()
            || path.contains('\0')
            || path.contains(':')
            || Path::new(path)
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            || path
                .split(['/', '\\'])
                .any(|c| c == ".." || c == "." || c.is_empty())
        {
            bail!(conduit::i18n::format(
                "git.staging_path_must_be_a_file_inside",
                &[("path", path.to_string())]
            ));
        }
    }
    let root = run_git(git, workspace, &["rev-parse", "--show-toplevel"], cancel)?;
    let root = Path::new(root.trim());
    let mut files: Vec<_> = files.iter().collect();
    if matches!(action, IndexAction::StageTracked) {
        // Require exact index entries so directory pathspecs cannot sweep in
        // children. Manually staged additions qualify even before the first
        // commit; intent-to-add entries still need their first explicit stage.
        let mut indexed = std::collections::HashSet::new();
        let mut intent_to_add = std::collections::HashSet::new();
        for batch in files.chunks(64) {
            let mut args = vec!["--literal-pathspecs", "ls-files", "-z", "--"];
            args.extend(batch.iter().map(|path| path.as_str()));
            let entries = run_git(git, root, &args, cancel)?;
            if entries.len() >= MAX_COMMAND_BYTES {
                bail!(conduit::i18n::text(
                    "git.selected.staged_file_list_exceeds_the_limit_commit"
                ));
            }
            indexed.extend(
                entries
                    .split('\0')
                    .filter(|path| !path.is_empty())
                    .map(str::to_string),
            );
            let mut args = vec![
                "--literal-pathspecs",
                "diff-files",
                "--name-only",
                "--diff-filter=A",
                "-z",
                "--",
            ];
            args.extend(batch.iter().map(|path| path.as_str()));
            let entries = run_git(git, root, &args, cancel)?;
            if entries.len() >= MAX_COMMAND_BYTES {
                bail!(conduit::i18n::text(
                    "git.selected.staged_file_list_exceeds_the_limit_commit"
                ));
            }
            intent_to_add.extend(
                entries
                    .split('\0')
                    .filter(|path| !path.is_empty())
                    .map(str::to_string),
            );
        }
        files.retain(|path| {
            indexed.contains(path.as_str()) && !intent_to_add.contains(path.as_str())
        });
        if files.is_empty() {
            return Ok(0);
        }
    }
    let spec = std::env::temp_dir().join(format!(
        "conduit-index-{}-{}.paths",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    let result = (|| -> Result<usize> {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&spec)?;
        for path in &files {
            file.write_all(path.as_bytes())?;
            file.write_all(&[0])?;
        }
        drop(file);
        let from = format!("--pathspec-from-file={}", spec.display());
        let mut args = vec!["--literal-pathspecs"];
        match action {
            IndexAction::Stage => args.push("add"),
            IndexAction::StageTracked => args.extend(["add", "--update"]),
            IndexAction::Unstage => args.extend(["restore", "--staged"]),
        }
        args.extend([from.as_str(), "--pathspec-file-nul"]);
        let started = Instant::now();
        loop {
            if commit_target(git, root, cancel)? != *target {
                bail!(conduit::i18n::text(
                    "git.branch_head_or_staging_area_changed_refresh"
                ));
            }
            match run_git_with_timeout(git, root, &args, cancel, Duration::from_secs(120)) {
                Ok(_) => break,
                // add/restore --staged fail before changing the index when its
                // lock cannot be acquired. Revalidate before each retry. Never
                // replay a commit, push, merge or rebase after partial success.
                Err(error)
                    if locks::is_contention(&error)
                        && started.elapsed() < Duration::from_millis(300) =>
                {
                    thread::sleep(Duration::from_millis(20));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(files.len())
    })();
    let _ = std::fs::remove_file(spec);
    result
}

fn operate(workspace: &Path, operation: Operation, cancel: &AtomicBool) -> OperationResult {
    if let Operation::Branch(request) = operation {
        return branches::operate_branch(workspace, *request, cancel);
    }
    let mut committed = false;
    let mut commit_summary = None;
    let mut retry_tag = None;
    let mut retry_completed = false;
    let mut pushing = false;
    let mut failure_stage = conduit::i18n::text_static("git.commit_succeeded_push_failed");
    let result = (|| -> Result<String> {
        let git = resolve_git()
            .ok_or_else(|| anyhow!(conduit::i18n::text("git.branches.git_exe_not_found")))?;
        if !matches!(
            &operation,
            Operation::Stage { .. } | Operation::Unstage { .. } | Operation::ResolveConflict(_)
        ) && let Some(state) = branches::integration_state(&git, workspace, cancel)?
        {
            bail!(conduit::i18n::format(
                "git.branches.repository_has_an_ongoing_continue_or_abort",
                &[("arg0", state.label().to_string())]
            ));
        }
        match operation {
            Operation::Branch(_) => unreachable!(),
            Operation::Stash { files, target } => {
                stash::push(&git, workspace, &files, &target, cancel)?;
                Ok(conduit::i18n::format(
                    "git.stash.saved",
                    &[("count", files.len().to_string())],
                ))
            }
            Operation::StashPop { entry, target } => {
                stash::pop(&git, workspace, &entry, &target, cancel)?;
                Ok(conduit::i18n::format(
                    "git.stash.popped",
                    &[("name", entry.reference)],
                ))
            }
            Operation::ResolveConflict(resolution) => {
                conflicts::resolve(&git, workspace, *resolution, cancel)?;
                Ok(conduit::i18n::text("git_conflicts.saved"))
            }
            #[cfg(test)]
            Operation::Discard { file, target } => {
                discard::discard_file(&git, workspace, &file, &target, cancel)?;
                Ok(conduit::i18n::format(
                    "git.discarded_changes_to",
                    &[("arg0", file.path.to_string())],
                ))
            }
            Operation::DiscardFiles { files, target } => {
                discard::discard_files(&git, workspace, &files, &target, cancel)?;
                Ok(conduit::i18n::format(
                    "git_ui.discarded_files",
                    &[("count", files.len().to_string())],
                ))
            }
            Operation::DeleteFiles { files, target } => {
                delete::delete_files(&git, workspace, &files, &target, cancel)?;
                Ok(conduit::i18n::format(
                    "git_ui.deleted_files",
                    &[("count", files.len().to_string())],
                ))
            }
            Operation::UntrackFiles { files, target } => {
                untrack::untrack_files(&git, workspace, &files, &target, cancel)?;
                Ok(conduit::i18n::format(
                    "git_ui.untracked_files",
                    &[("count", files.len().to_string())],
                ))
            }
            Operation::Stage { files, target } => {
                update_index(&git, workspace, &files, &target, IndexAction::Stage, cancel)?;
                Ok(conduit::i18n::format(
                    "git.staged_files",
                    &[("arg0", format!("{}", files.len()))],
                ))
            }
            Operation::StageTracked { files, target } => {
                let conflicts = run_git(
                    &git,
                    workspace,
                    &["diff", "--name-only", "--diff-filter=U", "-z"],
                    cancel,
                )?;
                if !conflicts.is_empty() {
                    bail!(conduit::i18n::text(
                        "git.unresolved_conflicts_found_automatic_staging_paused"
                    ));
                }
                let staged = update_index(
                    &git,
                    workspace,
                    &files,
                    &target,
                    IndexAction::StageTracked,
                    cancel,
                )?;
                Ok(conduit::i18n::format(
                    "git.automatically_staged_tracked_files",
                    &[("arg0", format!("{}", staged))],
                ))
            }
            Operation::Unstage { files, target } => {
                update_index(
                    &git,
                    workspace,
                    &files,
                    &target,
                    IndexAction::Unstage,
                    cancel,
                )?;
                Ok(conduit::i18n::format(
                    "git.unstaged_files",
                    &[("arg0", format!("{}", files.len()))],
                ))
            }
            Operation::Commit {
                stage,
                files,
                message,
                target,
                push,
                tag,
            } => {
                if message.trim().is_empty() {
                    bail!(conduit::i18n::text("git.enter_a_commit_message"));
                }
                if message.len() > 16 * 1024 {
                    bail!(conduit::i18n::text(
                        "git.commit_message_may_be_no_larger_than"
                    ));
                }
                if target.branch.is_none() {
                    bail!(conduit::i18n::text(
                        "git.cannot_commit_from_this_panel_with_detached"
                    ));
                }
                // Stage checked worktree changes against the reviewed target,
                // then commit against the index that staging produced.
                let target = if stage.is_empty() {
                    target
                } else {
                    update_index(&git, workspace, &stage, &target, IndexAction::Stage, cancel)?;
                    commit_target(&git, workspace, cancel)?
                };
                if target.staged.is_empty() {
                    bail!(conduit::i18n::text(
                        "git.no_staged_changes_stage_files_in_git"
                    ));
                }
                if commit_target(&git, workspace, cancel)? != target {
                    bail!(conduit::i18n::text(
                        "git.selected.branch_head_or_staging_area_changed_refresh"
                    ));
                }
                if let Some(tag) = tag.as_deref() {
                    validate_tag(&git, workspace, tag, cancel)?;
                    if push && files.is_none() {
                        validate_conduit_release(&git, workspace, tag, "", cancel)?;
                    }
                }
                // An alternate index limits the commit without touching working files
                // or removing unchecked changes from the real index.
                if let Some(files) = files {
                    selected::commit(
                        &git,
                        workspace,
                        &target,
                        &files,
                        message.trim(),
                        if push { tag.as_deref() } else { None },
                        cancel,
                    )?;
                } else {
                    run_git_with_timeout(
                        &git,
                        workspace,
                        &["commit", "-m", message.trim()],
                        cancel,
                        Duration::from_secs(120),
                    )?;
                }
                committed = true;
                failure_stage = conduit::i18n::text_static(
                    "git.commit_succeeded_unable_to_confirm_commit_object",
                );
                let oid = run_git(&git, workspace, &["rev-parse", "--verify", "HEAD"], cancel)?;
                commit_summary = Some(conduit::i18n::format(
                    "git.commit_summary",
                    &[
                        ("branch", target.branch.clone().unwrap_or_default()),
                        ("oid", oid.trim().chars().take(7).collect()),
                        (
                            "subject",
                            message.trim().lines().next().unwrap_or_default().into(),
                        ),
                    ],
                ));
                if let Some(tag) = tag.as_deref() {
                    if push {
                        failure_stage = conduit::i18n::text_static(
                            "git.commit_succeeded_release_version_validation_failed",
                        );
                        validate_conduit_release(&git, workspace, tag, oid.trim(), cancel)?;
                    }
                    failure_stage =
                        conduit::i18n::text_static("git.commit_succeeded_tag_creation_failed");
                    run_git(
                        &git,
                        workspace,
                        &["-c", "tag.gpgSign=false", "tag", "--", tag, oid.trim()],
                        cancel,
                    )?;
                }
                failure_stage = if tag.is_some() {
                    conduit::i18n::text_static("git.commit_and_local_tag_created_push_failed")
                } else {
                    conduit::i18n::text_static("git.commit_succeeded_push_failed")
                };
                if push {
                    let destination = resolve_push_destination(
                        &git,
                        workspace,
                        target.branch.as_deref().unwrap(),
                        cancel,
                    );
                    if let Some(tag) = tag.as_deref() {
                        let mut pending = TagRetry {
                            branch: target.branch.clone().unwrap(),
                            remote: String::new(),
                            remote_url: String::new(),
                            merge: String::new(),
                            tag: tag.into(),
                            oid: oid.trim().into(),
                        };
                        if let Ok(destination) = &destination
                            && let Ok(url) =
                                single_push_url(&git, workspace, &destination.remote, cancel)
                        {
                            pending.remote = destination.remote.clone();
                            pending.remote_url = url;
                            pending.merge = destination.merge.clone();
                        }
                        retry_tag = Some(pending);
                    }
                    pushing = true;
                    push_branch(
                        &git,
                        workspace,
                        target.branch.as_deref().unwrap(),
                        &destination?,
                        tag.as_deref().map(|tag| (tag, oid.trim())),
                        cancel,
                    )?;
                    retry_tag = None;
                    Ok(if tag.is_some() {
                        conduit::i18n::text_static("git.commit_tag_and_push_succeeded")
                    } else {
                        conduit::i18n::text_static("git.commit_and_push_succeeded")
                    }
                    .into())
                } else {
                    Ok(if tag.is_some() {
                        conduit::i18n::text_static("git.commit_and_local_tag_created")
                    } else {
                        conduit::i18n::text_static("git.commit_succeeded")
                    }
                    .into())
                }
            }
            Operation::RetryTag(retry) => {
                retry_tag = Some(retry.clone());
                retry_tag_push(&git, workspace, &retry, cancel)?;
                retry_tag = None;
                retry_completed = true;
                Ok(conduit::i18n::text_static("git.tag_pushed_branch_was_not_pushed_in").into())
            }
        }
    })();
    let mut result = match result {
        Ok(message) => OperationResult {
            parallel: None,
            retry_completed,
            retry_tag: None,
            worktree_created: None,
            committed,
            message,
            error: None,
        },
        Err(error) => OperationResult {
            parallel: None,
            retry_completed,
            retry_tag,
            worktree_created: None,
            committed,
            message: if committed {
                if pushing && {
                    let detail = format!("{error:#}").to_ascii_lowercase();
                    detail.contains("超时")
                        || detail.contains("取消")
                        || detail.contains("timed out")
                        || detail.contains("cancelled")
                } {
                    conduit::i18n::format(
                        "git.remote_state_may_be_unknown_check_the",
                        &[("failure_stage", failure_stage.to_string())],
                    )
                } else {
                    failure_stage.into()
                }
            } else {
                conduit::i18n::text_static("git_ui.git_operation_failed").into()
            },
            error: Some(format!("{error:#}")),
        },
    };
    if let Some(summary) = commit_summary {
        result.message.push('\n');
        result.message.push_str(&summary);
    }
    result
}

struct PushDestination {
    remote: String,
    merge: String,
    set_upstream: bool,
}

fn resolve_push_destination(
    git: &Path,
    workspace: &Path,
    branch: &str,
    cancel: &AtomicBool,
) -> Result<PushDestination> {
    let current = run_git(
        git,
        workspace,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        cancel,
    )?;
    if current.trim() != branch {
        bail!(conduit::i18n::text(
            "git.current_branch_changed_refresh_before_retrying_the"
        ));
    }
    // A missing key has an empty default; command failures must still propagate.
    let config = |key: &str| -> Result<String> {
        run_git(
            git,
            workspace,
            &["config", "--default", "", "--get", key],
            cancel,
        )
        .map(|value| value.trim().to_owned())
    };
    let configured_remote = config(&format!("branch.{branch}.remote"))?;
    let merge = config(&format!("branch.{branch}.merge"))?;
    if !merge.is_empty() {
        if configured_remote.is_empty() || !merge.starts_with("refs/heads/") {
            bail!(conduit::i18n::text(
                "git.incomplete_upstream_configuration_choose_push_in_the"
            ));
        }
        // The tracking ref may be missing locally; keep the configured destination.
        return Ok(PushDestination {
            remote: configured_remote,
            merge,
            set_upstream: false,
        });
    }
    let remotes = run_git(git, workspace, &["remote"], cancel)?;
    let remotes: Vec<_> = remotes
        .lines()
        .filter(|remote| !remote.is_empty())
        .collect();
    let mut remote = config(&format!("branch.{branch}.pushRemote"))?;
    if remote.is_empty() {
        remote = config("remote.pushDefault")?;
    }
    if remote.is_empty() {
        remote = configured_remote;
    }
    if remote.is_empty() {
        remote = if remotes.contains(&"origin") {
            "origin"
        } else if remotes.len() == 1 {
            remotes[0]
        } else if remotes.is_empty() {
            bail!(conduit::i18n::text(
                "git.no_remote_configured_unable_to_push_a"
            ));
        } else {
            bail!(conduit::i18n::text(
                "git.multiple_remotes_and_no_default_push_target"
            ));
        }
        .to_owned();
    }
    if remote != "." && !remotes.contains(&remote.as_str()) {
        bail!(conduit::i18n::format(
            "git.push_remote_does_not_exist_choose_push",
            &[("remote", remote.to_string())]
        ));
    }
    Ok(PushDestination {
        remote,
        merge: format!("refs/heads/{branch}"),
        set_upstream: true,
    })
}

fn resolve_upstream(
    git: &Path,
    workspace: &Path,
    branch: &str,
    expected: Option<&str>,
    cancel: &AtomicBool,
) -> Result<(String, String)> {
    let current = run_git(
        git,
        workspace,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        cancel,
    )?;
    if current.trim() != branch {
        bail!(conduit::i18n::text(
            "git.current_branch_changed_refresh_before_retrying_the"
        ));
    }
    let upstream = run_git(
        git,
        workspace,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
        cancel,
    )
    .map_err(|_| {
        anyhow!(conduit::i18n::text(
            "git.current_branch_has_no_valid_upstream_choose"
        ))
    })?;
    if expected.is_some_and(|expected| expected != upstream.trim()) {
        bail!(conduit::i18n::text(
            "git.upstream_branch_changed_refresh_before_retrying_the"
        ));
    }
    // Resolve the configured upstream explicitly; never force or push unrelated refs.
    let remote = run_git(
        git,
        workspace,
        &["config", "--get", &format!("branch.{branch}.remote")],
        cancel,
    )?;
    let merge = run_git(
        git,
        workspace,
        &["config", "--get", &format!("branch.{branch}.merge")],
        cancel,
    )?;
    let remote = remote.trim().to_owned();
    let merge = merge.trim().to_owned();
    if remote.is_empty() || !merge.starts_with("refs/heads/") {
        bail!(conduit::i18n::text(
            "git.incomplete_upstream_configuration_check_git_branch_settings"
        ));
    }
    Ok((remote, merge))
}

fn single_push_url(
    git: &Path,
    workspace: &Path,
    remote: &str,
    cancel: &AtomicBool,
) -> Result<String> {
    let urls = run_git(
        git,
        workspace,
        &["remote", "get-url", "--push", "--all", remote],
        cancel,
    )?;
    let mut urls = urls.lines();
    let url = urls
        .next()
        .filter(|url| !url.is_empty())
        .ok_or_else(|| anyhow!(conduit::i18n::text("git.remote_push_url_is_empty")))?;
    if urls.next().is_some() {
        bail!(conduit::i18n::text(
            "git.remote_has_multiple_push_urls_atomic_branch"
        ));
    }
    Ok(url.to_owned())
}

fn load_remote_tags(workspace: &Path, cancel: &AtomicBool) -> Result<RemoteTags> {
    let git = resolve_git()
        .ok_or_else(|| anyhow!(conduit::i18n::text("git.branches.git_exe_not_found")))?;
    let branch = run_git(
        &git,
        workspace,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        cancel,
    )
    .map(|branch| branch.trim().to_owned())
    .unwrap_or_else(|_| "HEAD".into());
    // Reading tags does not require a tracking branch (or even an attached HEAD).
    let configured = run_git(
        &git,
        workspace,
        &["config", "--get", &format!("branch.{branch}.remote")],
        cancel,
    )
    .ok();
    let remotes = run_git(&git, workspace, &["remote"], cancel)?;
    let remotes: Vec<_> = remotes.lines().collect();
    let remote = configured
        .as_deref()
        .map(str::trim)
        .filter(|remote| remotes.contains(remote))
        .or_else(|| remotes.iter().copied().find(|remote| *remote == "origin"))
        .or_else(|| (remotes.len() == 1).then(|| remotes[0]))
        .ok_or_else(|| {
            anyhow!(conduit::i18n::text(
                "git.no_queryable_remote_found_configure_origin_or"
            ))
        })?
        .to_owned();
    let push_url = single_push_url(&git, workspace, &remote, cancel)?;
    let output = run_git_with_timeout(
        &git,
        workspace,
        &[
            "-c",
            "credential.interactive=false",
            "ls-remote",
            "--refs",
            "--tags",
            "--",
            &push_url,
        ],
        cancel,
        Duration::from_secs(120),
    )?;
    if output.len() >= MAX_COMMAND_BYTES {
        bail!(conduit::i18n::text(
            "git.remote_tag_list_is_too_long_narrow"
        ));
    }
    let mut names = Vec::new();
    for line in output.lines() {
        let (_, reference) = line
            .split_once('\t')
            .ok_or_else(|| anyhow!(conduit::i18n::text("git.invalid_remote_tag_response")))?;
        if let Some(name) = reference.strip_prefix("refs/tags/") {
            names.push(name.to_owned());
        }
    }
    names.sort();
    names.dedup();
    Ok(RemoteTags {
        branch,
        remote,
        names,
    })
}

fn retry_tag_push(
    git: &Path,
    workspace: &Path,
    retry: &TagRetry,
    cancel: &AtomicBool,
) -> Result<()> {
    let (remote, merge) = resolve_upstream(git, workspace, &retry.branch, None, cancel)?;
    let url = single_push_url(git, workspace, &remote, cancel)?;
    if !retry.remote.is_empty()
        && (remote != retry.remote || merge != retry.merge || url != retry.remote_url)
    {
        bail!(conduit::i18n::text(
            "git.upstream_or_remote_url_changed_check_before"
        ));
    }
    let head = run_git(git, workspace, &["rev-parse", "--verify", "HEAD"], cancel)?;
    if head.trim() != retry.oid {
        bail!(conduit::i18n::text(
            "git.head_changed_check_before_retrying"
        ));
    }
    let reference = format!("refs/tags/{}", retry.tag);
    let local = run_git(
        git,
        workspace,
        &["rev-parse", "--verify", &reference],
        cancel,
    )?;
    if local.trim() != retry.oid {
        bail!(conduit::i18n::text(
            "git.local_tag_target_changed_check_before_retrying"
        ));
    }
    // Query the push endpoint: a remote may have a separate fetch URL.
    let output = run_git_with_timeout(
        git,
        workspace,
        &[
            "-c",
            "credential.interactive=false",
            "ls-remote",
            "--refs",
            "--",
            &url,
            &reference,
            &merge,
        ],
        cancel,
        Duration::from_secs(120),
    )?;
    if output.len() >= MAX_COMMAND_BYTES {
        bail!(conduit::i18n::text(
            "git.remote_reference_result_is_too_large"
        ));
    }
    let mut branch_oid = None;
    for line in output.lines() {
        let (oid, name) = line
            .split_once('\t')
            .ok_or_else(|| anyhow!(conduit::i18n::text("git.invalid_remote_reference_response")))?;
        if name == reference {
            if oid == retry.oid {
                return Ok(());
            }
            bail!(conduit::i18n::text("git.remote_has_a_tag_with_this_name"));
        }
        if name == merge {
            branch_oid = Some(oid);
        }
    }
    let remote_head = branch_oid.ok_or_else(|| {
        anyhow!(conduit::i18n::text(
            "git.remote_upstream_branch_does_not_exist_push"
        ))
    })?;
    if remote_head != retry.oid
        && run_git(
            git,
            workspace,
            &["merge-base", "--is-ancestor", &retry.oid, remote_head],
            cancel,
        )
        .is_err()
    {
        bail!(conduit::i18n::text(
            "git.remote_upstream_does_not_contain_this_commit"
        ));
    }
    let refspec = format!("{}:{}", retry.oid, reference);
    run_git_with_timeout(
        git,
        workspace,
        &[
            "-c",
            "credential.interactive=false",
            "push",
            "--porcelain",
            "--no-follow-tags",
            "--",
            &remote,
            &refspec,
        ],
        cancel,
        Duration::from_secs(120),
    )?;
    Ok(())
}

fn push_branch(
    git: &Path,
    workspace: &Path,
    branch: &str,
    destination: &PushDestination,
    tag: Option<(&str, &str)>,
    cancel: &AtomicBool,
) -> Result<()> {
    let PushDestination {
        remote,
        merge,
        set_upstream,
    } = destination;
    if let Some((_, oid)) = tag {
        single_push_url(git, workspace, remote, cancel)?;
        let head = run_git(git, workspace, &["rev-parse", "--verify", "HEAD"], cancel)?;
        if head.trim() != oid {
            bail!(conduit::i18n::text(
                "git.head_changed_after_committing_check_the_branch"
            ));
        }
    }
    let local_ref = format!("refs/heads/{branch}");
    let branch_ref = format!("{}:{merge}", tag.map_or(local_ref.as_str(), |(_, oid)| oid));
    let tag_ref = tag.map(|(name, oid)| format!("{oid}:refs/tags/{name}"));
    let mut args = vec![
        "-c",
        "credential.interactive=false",
        "push",
        "--porcelain",
        "--no-follow-tags",
    ];
    if tag_ref.is_some() {
        args.push("--atomic");
    } else if *set_upstream {
        args.push("--set-upstream");
    }
    args.extend(["--", remote.as_str(), branch_ref.as_str()]);
    if let Some(ref tag_ref) = tag_ref {
        args.push(tag_ref);
    }
    run_git_with_timeout(git, workspace, &args, cancel, Duration::from_secs(120))?;
    if *set_upstream && tag.is_some() {
        // Tagged pushes pin both refs to the commit OID. Git cannot infer a local
        // branch from that source, so record tracking only after atomic success.
        for (key, value) in [("remote", remote), ("merge", merge)] {
            run_git(
                git,
                workspace,
                &[
                    "config",
                    "--local",
                    &format!("branch.{branch}.{key}"),
                    value,
                ],
                cancel,
            )
            .context(conduit::i18n::text_static(
                "git.branch_and_tag_pushed_but_saving_upstream",
            ))?;
        }
    }
    Ok(())
}

/// Parse `git status --porcelain=v1 -z` output (NUL-separated records).
pub fn parse_status(bytes: &[u8]) -> Vec<ChangedFile> {
    let mut fields = bytes.split(|byte| *byte == 0);
    let mut files = vec![];
    while let Some(field) = fields.next() {
        // `XY<space>path`; skip malformed/empty trailing records.
        if field.len() <= 3 || field[2] != b' ' {
            continue;
        }
        let index = field[0] as char;
        let worktree = field[1] as char;
        let path = String::from_utf8_lossy(&field[3..]).into_owned();
        let original = if matches!(index, 'R' | 'C') || matches!(worktree, 'R' | 'C') {
            fields
                .next()
                .map(|value| String::from_utf8_lossy(value).into_owned())
        } else {
            None
        };
        files.push(ChangedFile {
            index,
            worktree,
            path,
            original,
        });
    }
    files
}

fn truncate_diff(mut diff: String) -> String {
    if diff.len() > MAX_DIFF_BYTES {
        diff.truncate(diff.floor_char_boundary(MAX_DIFF_BYTES));
        diff.push_str(conduit::i18n::text_static("git.truncated"));
    }
    diff
}

fn read_available(
    file: &mut File,
    output: &mut Vec<u8>,
    truncated: &mut bool,
    limit: usize,
) -> Result<usize> {
    let Ok(available) = available(file) else {
        return Ok(0);
    };
    if available == 0 {
        return Ok(0);
    }
    let mut buffer = [0; READ_CHUNK];
    let count = file.read(&mut buffer[..(available as usize).min(READ_CHUNK)])?;
    let room = limit.saturating_sub(output.len());
    if room == 0 {
        *truncated = true;
    } else {
        let keep = count.min(room);
        output.extend_from_slice(&buffer[..keep]);
        if keep < count {
            *truncated = true;
        }
    }
    Ok(count)
}

/// Run one Git command in `workspace`, bounded in time and output size.
fn run_git(git: &Path, workspace: &Path, args: &[&str], cancel: &AtomicBool) -> Result<String> {
    run_git_with_timeout(git, workspace, args, cancel, COMMAND_TIMEOUT)
}

fn run_git_with_timeout(
    git: &Path,
    workspace: &Path,
    args: &[&str],
    cancel: &AtomicBool,
    timeout: Duration,
) -> Result<String> {
    run_git_bounded(
        git,
        workspace,
        args,
        cancel,
        MAX_COMMAND_BYTES,
        timeout,
        false,
    )
    .map(|output| output.text)
}

struct CommandOutput {
    text: String,
    bytes: Vec<u8>,
    truncated: bool,
}

fn run_git_bounded(
    git: &Path,
    workspace: &Path,
    args: &[&str],
    cancel: &AtomicBool,
    limit: usize,
    timeout: Duration,
    stop_when_full: bool,
) -> Result<CommandOutput> {
    run_git_with_environment(
        git,
        workspace,
        args,
        cancel,
        None,
        CommandLimits {
            limit,
            timeout,
            stop_when_full,
            background: false,
            input: None,
        },
    )
}

struct CommandLimits {
    limit: usize,
    timeout: Duration,
    stop_when_full: bool,
    background: bool,
    input: Option<Vec<u8>>,
}

fn run_git_with_environment(
    git: &Path,
    workspace: &Path,
    args: &[&str],
    cancel: &AtomicBool,
    index: Option<&Path>,
    limits: CommandLimits,
) -> Result<CommandOutput> {
    let CommandLimits {
        limit,
        timeout,
        stop_when_full,
        background,
        input,
    } = limits;
    if cancel.load(Ordering::Acquire) {
        bail!(conduit::i18n::text("git.git_read_cancelled"));
    }
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
    let mut environment = std::collections::BTreeMap::from([
        ("GIT_EDITOR".into(), "true".into()),
        ("GIT_SEQUENCE_EDITOR".into(), "true".into()),
        ("GIT_TERMINAL_PROMPT".into(), "0".into()),
        ("GCM_INTERACTIVE".into(), "Never".into()),
    ]);
    if background {
        environment.extend([
            ("GIT_ASKPASS".into(), String::new()),
            ("SSH_ASKPASS".into(), String::new()),
            ("SSH_ASKPASS_REQUIRE".into(), "never".into()),
        ]);
    }
    if let Some(index) = index {
        environment.insert(
            "GIT_INDEX_FILE".into(),
            index.to_string_lossy().into_owned(),
        );
    }
    let (child, mut pipes) = Child::spawn_with_env(git, &args, workspace, &environment)
        .with_context(|| {
            conduit::i18n::format(
                "git.failed_to_start",
                &[("arg0", format!("{}", git.display()))],
            )
        })?;
    // Feed potentially large path lists concurrently while draining stdout, so
    // neither pipe can block the other. The job timeout also bounds the writer.
    let writer = if let Some(input) = input {
        Some(thread::spawn(move || {
            std::io::Write::write_all(&mut pipes.stdin, &input)
        }))
    } else {
        drop(pipes.stdin);
        None
    };
    let result = (|| {
        let started = Instant::now();
        let mut stdout = vec![];
        let mut stderr = vec![];
        let mut truncated = false;
        loop {
            let mut progressed = false;
            progressed |=
                read_available(&mut pipes.stdout, &mut stdout, &mut truncated, limit)? > 0;
            progressed |=
                read_available(&mut pipes.stderr, &mut stderr, &mut truncated, limit)? > 0;
            if stop_when_full && truncated {
                return Ok(CommandOutput {
                    text: String::from_utf8_lossy(&stdout).into_owned(),
                    bytes: stdout,
                    truncated,
                });
            }
            if let Some(code) = child.exit_code()? {
                while read_available(&mut pipes.stdout, &mut stdout, &mut truncated, limit)? > 0 {}
                while read_available(&mut pipes.stderr, &mut stderr, &mut truncated, limit)? > 0 {}
                // --no-index uses exit code 1 to report a successful comparison
                // with differences, like diff(1).
                if code != 0
                    // merge-file returns the number of conflicts (capped at
                    // 127); those are valid merge output, not command errors.
                    && !(args.first().is_some_and(|arg| arg == "merge-file")
                        && (1..=127).contains(&code))
                    && !(code == 1
                        && args
                            .windows(2)
                            .any(|pair| pair[0] == "diff" && pair[1] == "--no-index"))
                    // check-ignore returns 1 when none of the input paths are ignored.
                    && !(code == 1 && args.first().is_some_and(|arg| arg == "check-ignore"))
                {
                    let stderr = String::from_utf8_lossy(&stderr);
                    let stdout = String::from_utf8_lossy(&stdout);
                    let error = anyhow!(conduit::i18n::format(
                        "git.git_command_failed_exit_code",
                        &[
                            ("code", format!("{}", code)),
                            ("arg0", stderr.trim().to_string()),
                            ("arg1", stdout.trim().to_string())
                        ]
                    ));
                    return Err(locks::explain_command_error(error, &stderr, workspace));
                }
                return Ok(CommandOutput {
                    text: String::from_utf8_lossy(&stdout).into_owned(),
                    bytes: stdout,
                    truncated,
                });
            }
            // Consume a completed command before honoring a late stop request.
            // In particular, do not report a successful commit as never created.
            if cancel.load(Ordering::Acquire) {
                bail!(conduit::i18n::text("git.operation_interrupted"));
            }
            if started.elapsed() > timeout {
                bail!(conduit::i18n::text(
                    "git.git_command_timed_out_process_tree_stopped"
                ));
            }
            if !progressed {
                thread::sleep(Duration::from_millis(10));
            }
        }
    })();
    child.terminate()?;
    while child.active_processes()? > 0 || child.exit_code()?.is_none() {
        thread::sleep(Duration::from_millis(10));
    }
    if let Some(writer) = writer {
        let written = writer
            .join()
            .unwrap_or_else(|_| Err(std::io::Error::other("Git input writer failed")));
        if result.is_ok() {
            written?;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    include!("git/branch_tests.rs");
    include!("git/lock_tests.rs");
    include!("git/observation_tests.rs");
    include!("git/push_tests.rs");
    include!("git/stash_tests.rs");
    use super::*;

    #[test]
    fn worktree_scope_groups_subdirectories_and_separates_linked_worktrees() {
        let _locale = crate::test_support::chinese();
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("conduit-worktree-scope-{unique}"));
        let repo = root.join("repository");
        let child = repo.join("src/nested");
        let linked = repo.join("linked");
        let separate = root.join("separate");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(linked.join("src")).unwrap();
        std::fs::write(linked.join(".git"), "gitdir: ../.git/worktrees/linked\n").unwrap();
        std::fs::create_dir_all(&separate).unwrap();
        assert_eq!(worktree_root(&repo), repo);
        assert_eq!(worktree_root(&child), repo);
        assert_eq!(worktree_root(&linked.join("src")), linked);
        assert_eq!(worktree_root(&separate), separate);
        assert_ne!(worktree_root(&linked), worktree_root(&child));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn index_operations_treat_selected_paths_literally() {
        let _locale = crate::test_support::chinese();
        let repo = TestRepository::new().expect("Git required for index regression");
        for name in ["file[1].txt", "file1.txt"] {
            std::fs::write(repo.path.join(name), "before\n").unwrap();
        }
        repo.run(&["add", "--all"]);
        repo.run(&["commit", "-qm", "fixture"]);
        for name in ["file[1].txt", "file1.txt"] {
            std::fs::write(repo.path.join(name), "after\n").unwrap();
        }
        let cancel = AtomicBool::new(false);
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let staged = operate(
            &repo.path,
            Operation::Stage {
                files: vec!["file[1].txt".into()],
                target,
            },
            &cancel,
        );
        assert!(staged.error.is_none(), "{:?}", staged.error);
        assert_eq!(
            repo.run(&["diff", "--cached", "--name-only"]).trim(),
            "file[1].txt"
        );
        repo.run(&["add", "--all"]);
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let unstaged = operate(
            &repo.path,
            Operation::Unstage {
                files: vec!["file[1].txt".into()],
                target,
            },
            &cancel,
        );
        assert!(unstaged.error.is_none(), "{:?}", unstaged.error);
        assert_eq!(
            repo.run(&["diff", "--cached", "--name-only"]).trim(),
            "file1.txt"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("file[1].txt")).unwrap(),
            "after\n"
        );
    }

    fn commit_selection(repo: &TestRepository, files: &[&str]) -> OperationResult {
        let cancel = AtomicBool::new(false);
        operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: Some(files.iter().map(|s| s.to_string()).collect()),
                message: "selected changes".into(),
                target: commit_target(&repo.git, &repo.path, &cancel).unwrap(),
                push: false,
                tag: None,
            },
            &cancel,
        )
    }

    #[test]
    fn selected_commit_requires_whole_files_and_preserves_unchecked_changes() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        assert!(repo.commit("initial", false).committed);
        repo.stage("staged version\n");
        std::fs::write(repo.path.join("tracked.txt"), "unstaged version\n").unwrap();
        std::fs::write(repo.path.join("other.txt"), "unchecked\n").unwrap();
        repo.run(&["add", "other.txt"]);
        std::fs::write(repo.path.join("other.txt"), "unchecked later edit\n").unwrap();
        let index = std::fs::read(repo.path.join(".git/index")).unwrap();
        let head = repo.run(&["rev-parse", "HEAD"]);
        let result = commit_selection(&repo, &["tracked.txt"]);
        assert!(!result.committed);
        assert!(result.error.unwrap().contains("未暂存"));
        assert_eq!(repo.run(&["rev-parse", "HEAD"]), head);
        assert_eq!(std::fs::read(repo.path.join(".git/index")).unwrap(), index);
        assert!(!repo.path.join(".git/index.lock").exists());
        repo.run(&["add", "tracked.txt"]);
        let index = std::fs::read(repo.path.join(".git/index")).unwrap();
        let result = commit_selection(&repo, &["tracked.txt"]);
        assert!(result.committed, "{:?}", result.error);
        let oid = repo.run(&["rev-parse", "HEAD"]);
        assert_eq!(
            result.message,
            format!("提交成功\n[main {}] selected changes", &oid[..7])
        );
        assert_eq!(
            repo.run(&["show", "HEAD:tracked.txt"]),
            "unstaged version\n"
        );
        assert_eq!(
            repo.run(&["diff", "--cached", "--name-only"]).trim(),
            "other.txt"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
            "unstaged version\n"
        );
        assert_eq!(std::fs::read(repo.path.join(".git/index")).unwrap(), index);
        assert_eq!(
            std::fs::read_to_string(repo.path.join("other.txt")).unwrap(),
            "unchecked later edit\n"
        );
        assert!(!repo.path.join(".git/index.lock").exists());
    }

    #[test]
    fn selected_release_validates_the_selected_tree_before_creating_commit() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        std::fs::create_dir_all(repo.path.join(".github/workflows")).unwrap();
        std::fs::write(
            repo.path.join(".github/workflows/release.yml"),
            "Leo-Lee-j/conduit\nTag must match Cargo.toml\n",
        )
        .unwrap();
        std::fs::write(
            repo.path.join("Cargo.toml"),
            "[package]\nname = \"conduit\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        repo.stage("initial\n");
        repo.run(&["add", "."]);
        assert!(repo.commit("initial", false).committed);
        let head = repo.run(&["rev-parse", "HEAD"]);
        std::fs::write(
            repo.path.join("Cargo.toml"),
            "[package]\nname = \"conduit\"\nversion = \"2.0.0\"\n",
        )
        .unwrap();
        repo.stage("selected\n");
        repo.run(&["add", "Cargo.toml"]);
        let cancel = AtomicBool::new(false);
        let result = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: Some(vec!["tracked.txt".into()]),
                message: "release".into(),
                target: commit_target(&repo.git, &repo.path, &cancel).unwrap(),
                push: true,
                tag: Some("v2.0.0".into()),
            },
            &cancel,
        );
        assert!(!result.committed);
        assert!(result.error.unwrap().contains("不一致"));
        assert_eq!(repo.run(&["rev-parse", "HEAD"]), head);
        assert!(!repo.path.join(".git/index.lock").exists());
    }

    #[test]
    fn selected_initial_commit_and_literal_paths() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        for name in ["file[1].txt", "file1.txt", "中文 空格.txt"] {
            std::fs::write(repo.path.join(name), name).unwrap();
        }
        repo.run(&["add", "."]);
        let result = commit_selection(&repo, &["file[1].txt", "中文 空格.txt"]);
        assert!(result.committed, "{:?}", result.error);
        assert_eq!(
            repo.run(&["diff", "--cached", "--name-only"]).trim(),
            "file1.txt"
        );
        assert_eq!(repo.run(&["show", "HEAD:file[1].txt"]), "file[1].txt");
        assert_eq!(repo.run(&["show", "HEAD:中文 空格.txt"]), "中文 空格.txt");
    }

    #[test]
    fn selected_commit_renames_deletes_and_failure_keep_index() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("rename me\n");
        std::fs::write(repo.path.join("delete.txt"), "delete me\n").unwrap();
        repo.run(&["add", "."]);
        assert!(repo.commit("initial", false).committed);
        repo.run(&["mv", "tracked.txt", "renamed.txt"]);
        repo.run(&["rm", "delete.txt"]);
        std::fs::write(repo.path.join("other.txt"), "unchecked\n").unwrap();
        repo.run(&["add", "other.txt"]);
        let index = std::fs::read(repo.path.join(".git/index")).unwrap();
        assert!(!commit_selection(&repo, &[]).committed);
        assert!(!commit_selection(&repo, &["missing.txt"]).committed);
        std::fs::write(
            repo.path.join("empty-hooks/pre-commit"),
            "#!/bin/sh\nexit 1\n",
        )
        .unwrap();
        let failed = commit_selection(&repo, &["tracked.txt", "renamed.txt", "delete.txt"]);
        assert!(!failed.committed);
        assert_eq!(std::fs::read(repo.path.join(".git/index")).unwrap(), index);
        assert!(!repo.path.join(".git/index.lock").exists());
        std::fs::remove_file(repo.path.join("empty-hooks/pre-commit")).unwrap();
        let result = commit_selection(&repo, &["tracked.txt", "renamed.txt", "delete.txt"]);
        assert!(result.committed, "{:?}", result.error);
        assert_eq!(
            repo.run(&["ls-tree", "--name-only", "HEAD"]).trim(),
            "renamed.txt"
        );
        assert_eq!(
            repo.run(&["diff", "--cached", "--name-only"]).trim(),
            "other.txt"
        );
    }

    #[test]
    fn selected_generation_patch_uses_exact_names_and_handles_git_quoting() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        for name in ["file[1].txt", "file1.txt", "中文 空格.txt"] {
            std::fs::write(repo.path.join(name), format!("{name} content\n")).unwrap();
        }
        repo.run(&["add", "."]);
        for quote in ["true", "false"] {
            repo.run(&["config", "core.quotePath", quote]);
            let snapshot = load(&repo.path, &AtomicBool::new(false)).unwrap();
            let selected: Vec<_> = snapshot
                .files
                .into_iter()
                .filter(|f| f.path != "file1.txt")
                .collect();
            let patch = generation_patch(
                &repo.path,
                &snapshot.target,
                &selected,
                &AtomicBool::new(false),
            )
            .unwrap();
            assert!(patch.contains("+file[1].txt content"), "{patch}");
            assert!(patch.contains("+中文 空格.txt content"), "{patch}");
            assert!(!patch.contains("+file1.txt content"), "{patch}");
            assert!(
                generation_patch(&repo.path, &snapshot.target, &[], &AtomicBool::new(false))
                    .is_err()
            );
        }
        fs::write(repo.path.join("file[1].txt"), "edited after staging\n").unwrap();
        let snapshot = load(&repo.path, &AtomicBool::new(false)).unwrap();
        let patch = generation_patch(
            &repo.path,
            &snapshot.target,
            &snapshot.files,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(patch.contains("+edited after staging"));
    }

    #[test]
    fn generation_patch_reads_checked_worktree_changes_without_touching_index() {
        let Some(repo) = TestRepository::new() else {
            return;
        };
        for name in ["file[1].txt", "file1.txt", "tracked.txt", "staged.txt"] {
            fs::write(repo.path.join(name), "before\n").unwrap();
        }
        repo.run(&["add", "."]);
        repo.run(&["commit", "-qm", "base"]);
        fs::write(repo.path.join("file[1].txt"), "partial\n").unwrap();
        fs::write(repo.path.join("file1.txt"), "unchecked\n").unwrap();
        fs::write(repo.path.join("staged.txt"), "staged edit\n").unwrap();
        repo.run(&["add", "."]);
        fs::write(repo.path.join("file[1].txt"), "latest edit\n").unwrap();
        fs::write(repo.path.join("tracked.txt"), "unstaged edit\n").unwrap();
        fs::write(repo.path.join("new.txt"), "new file\n").unwrap();
        fs::write(repo.path.join("secret.txt"), "unchecked\n").unwrap();
        let cancel = AtomicBool::new(false);
        let snapshot = load(&repo.path, &cancel).unwrap();
        let selected: Vec<_> = snapshot
            .files
            .into_iter()
            .filter(|f| !matches!(f.path.as_str(), "file1.txt" | "secret.txt"))
            .collect();
        let index = fs::read(repo.path.join(".git/index")).unwrap();
        let patch = generation_patch(
            &repo.path.join("empty-hooks"),
            &snapshot.target,
            &selected,
            &cancel,
        )
        .unwrap();
        for expected in [
            "+latest edit",
            "+unstaged edit",
            "+staged edit",
            "+new file",
        ] {
            assert!(patch.contains(expected), "{patch}");
        }
        assert!(
            !patch.contains("unchecked") && !patch.contains("partial"),
            "{patch}"
        );
        assert_eq!(fs::read(repo.path.join(".git/index")).unwrap(), index);
        assert!(
            generation_patch(
                &repo.path,
                &snapshot.target,
                &selected,
                &AtomicBool::new(true)
            )
            .is_err()
        );
        repo.run(&["add", "new.txt"]);
        assert!(generation_patch(&repo.path, &snapshot.target, &selected, &cancel).is_err());
    }

    struct TestRepository {
        path: PathBuf,
        git: PathBuf,
    }
    impl TestRepository {
        fn new() -> Option<Self> {
            let git = resolve_git()?;
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("conduit-commit-{}-{unique}", std::process::id()));
            std::fs::create_dir_all(path.join("empty-hooks")).unwrap();
            let repository = Self { path, git };
            repository.run(&["init", "-q", "--initial-branch=main"]);
            repository.run(&["config", "user.name", "Conduit Test"]);
            repository.run(&["config", "user.email", "conduit@example.invalid"]);
            repository.run(&["config", "commit.gpgSign", "false"]);
            repository.run(&[
                "config",
                "core.hooksPath",
                repository.path.join("empty-hooks").to_str().unwrap(),
            ]);
            Some(repository)
        }
        fn run(&self, args: &[&str]) -> String {
            let output = std::process::Command::new(&self.git)
                .args(args)
                .current_dir(&self.path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).into_owned()
        }
        fn stage(&self, content: &str) {
            std::fs::write(self.path.join("tracked.txt"), content).unwrap();
            self.run(&["add", "tracked.txt"]);
        }
        fn commit(&self, message: &str, push: bool) -> OperationResult {
            let target = commit_target(&self.git, &self.path, &AtomicBool::new(false)).unwrap();
            operate(
                &self.path,
                Operation::Commit {
                    stage: Vec::new(),
                    files: None,
                    message: message.into(),
                    target,
                    push,
                    tag: None,
                },
                &AtomicBool::new(false),
            )
        }
        fn metadata(&self) -> Repository {
            load_repository(&self.path, &AtomicBool::new(false)).unwrap()
        }
        fn seed_remote(&self) -> PathBuf {
            let remote = self.path.join("remote.git");
            self.run(&[
                "init",
                "--bare",
                "-q",
                "--initial-branch=main",
                remote.to_str().unwrap(),
            ]);
            self.run(&["remote", "add", "origin", remote.to_str().unwrap()]);
            self.run(&["push", "-u", "origin", "main"]);
            remote
        }
    }
    impl Drop for TestRepository {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn delete_files_preserves_index_and_unselected_files() {
        let repo = TestRepository::new().expect("Git is required");
        repo.stage("committed\n");
        assert!(repo.commit("initial", false).error.is_none());
        repo.stage("staged snapshot\n");
        fs::write(repo.path.join("tracked.txt"), "unstaged content\n").unwrap();
        fs::write(repo.path.join("new [1] 中文.txt"), "new\n").unwrap();
        fs::write(repo.path.join("keep.txt"), "keep\n").unwrap();
        let cancel = AtomicBool::new(false);
        let snapshot = load(&repo.path, &cancel).unwrap();
        let files = snapshot
            .files
            .iter()
            .filter(|file| file.path != "keep.txt")
            .cloned()
            .collect();
        let result = operate(
            &repo.path,
            Operation::DeleteFiles {
                files,
                target: snapshot.target.clone(),
            },
            &cancel,
        );
        assert!(result.error.is_none(), "{:?}", result.error);
        assert!(!repo.path.join("tracked.txt").exists());
        assert!(!repo.path.join("new [1] 中文.txt").exists());
        assert_eq!(
            fs::read_to_string(repo.path.join("keep.txt")).unwrap(),
            "keep\n"
        );
        assert_eq!(repo.run(&["show", ":tracked.txt"]), "staged snapshot\n");
        assert_eq!(
            commit_target(&repo.git, &repo.path, &cancel).unwrap(),
            snapshot.target
        );
    }

    #[test]
    fn untrack_files_keeps_local_contents_and_removes_index_entries() {
        let repo = TestRepository::new().expect("Git is required");
        repo.stage("original\n");
        assert!(repo.commit("initial", false).error.is_none());
        repo.stage("staged content\n");
        fs::write(repo.path.join("tracked.txt"), "local content\n").unwrap();
        let cancel = AtomicBool::new(false);
        let snapshot = load(&repo.path, &cancel).unwrap();
        let file = snapshot
            .files
            .iter()
            .find(|file| file.path == "tracked.txt")
            .unwrap()
            .clone();
        let result = operate(
            &repo.path,
            Operation::UntrackFiles {
                files: vec![file],
                target: snapshot.target,
            },
            &cancel,
        );
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(
            fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
            "local content\n"
        );
        assert!(
            repo.run(&["ls-files", "--error-unmatch", "tracked.txt"])
                .is_empty()
        );
    }

    #[test]
    fn delete_files_rejects_stale_status_index_and_cancellation_before_deleting() {
        let repo = TestRepository::new().expect("Git is required");
        repo.stage("initial\n");
        assert!(repo.commit("initial", false).error.is_none());
        fs::write(repo.path.join("first.txt"), "first\n").unwrap();
        fs::write(repo.path.join("second.txt"), "second\n").unwrap();
        let cancel = AtomicBool::new(false);
        let snapshot = load(&repo.path, &cancel).unwrap();
        let mut stale = snapshot.files.clone();
        stale.last_mut().unwrap().index = 'M';
        assert!(
            delete::delete_files(&repo.git, &repo.path, &stale, &snapshot.target, &cancel).is_err()
        );
        assert!(repo.path.join("first.txt").exists());
        assert!(repo.path.join("second.txt").exists());
        assert!(
            delete::delete_files(
                &repo.git,
                &repo.path,
                &snapshot.files,
                &snapshot.target,
                &AtomicBool::new(true)
            )
            .is_err()
        );
        repo.stage("changed index\n");
        assert!(
            delete::delete_files(
                &repo.git,
                &repo.path,
                &snapshot.files,
                &snapshot.target,
                &cancel
            )
            .is_err()
        );
        assert!(repo.path.join("first.txt").exists());
        assert!(repo.path.join("second.txt").exists());
    }

    #[test]
    fn delete_files_rejects_directories_metadata_and_paths_outside_repository() {
        let repo = TestRepository::new().expect("Git is required");
        fs::write(repo.path.join("keep.txt"), "keep").unwrap();
        let cancel = AtomicBool::new(false);
        let snapshot = load(&repo.path, &cancel).unwrap();
        for path in [
            "../outside.txt",
            "nested/../../outside.txt",
            ".git/config",
            "C:/outside.txt",
            "empty-hooks",
        ] {
            let mut files = snapshot.files.clone();
            files.push(ChangedFile {
                index: '?',
                worktree: '?',
                path: path.into(),
                original: None,
            });
            assert!(
                delete::delete_files(&repo.git, &repo.path, &files, &snapshot.target, &cancel)
                    .is_err(),
                "{path}"
            );
            assert!(repo.path.join("keep.txt").exists(), "{path}");
            assert!(repo.path.join(".git/config").exists(), "{path}");
        }
    }

    fn discard_test_file(repo: &TestRepository, path: &str) -> OperationResult {
        let snapshot = load(&repo.path, &AtomicBool::new(false)).unwrap();
        let file = snapshot
            .files
            .iter()
            .find(|file| file.path == path)
            .unwrap()
            .clone();
        operate(
            &repo.path,
            Operation::Discard {
                file,
                target: snapshot.target,
            },
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn task_worktree_cleanup_refuses_dirty_or_primary_worktrees_and_retains_branch() {
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("baseline\n");
        assert!(repo.commit("baseline", false).error.is_none());
        let path = repo.path.join("task-worktree");
        repo.run(&["worktree", "add", "-b", "task-one", path.to_str().unwrap()]);
        let cancel = AtomicBool::new(false);
        let request = || BranchRequest {
            expected: load_repository(&path, &cancel).unwrap().context,
            selected: None,
            action: BranchAction::RemoveWorktree {
                parent: repo.path.clone(),
            },
        };
        fs::write(path.join("untracked"), "keep me").unwrap();
        let result = branches::operate_branch(&path, request(), &cancel);
        assert!(result.error.is_some());
        assert!(path.join("untracked").exists());
        fs::remove_file(path.join("untracked")).unwrap();
        let result = branches::operate_branch(&path, request(), &cancel);
        assert!(result.error.is_none(), "{:?}", result.error);
        assert!(!path.exists());
        assert!(
            !repo
                .run(&["rev-parse", "refs/heads/task-one"])
                .trim()
                .is_empty()
        );
        let result = branches::operate_branch(
            &repo.path,
            BranchRequest {
                expected: repo.metadata().context,
                selected: None,
                action: BranchAction::RemoveWorktree {
                    parent: repo.path.clone(),
                },
            },
            &cancel,
        );
        assert!(result.error.is_some());
        assert!(repo.path.join("tracked.txt").exists());
    }

    #[test]
    fn discard_restores_only_the_selected_file_and_handles_renames_and_deletions() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.run(&["config", "core.autocrlf", "false"]);
        repo.stage("original\n");
        fs::write(repo.path.join("file[1].txt"), "literal original\n").unwrap();
        fs::write(repo.path.join("file1.txt"), "other original\n").unwrap();
        repo.run(&["add", "."]);
        assert!(repo.commit("seed", false).committed);
        repo.stage("staged edit\n");
        fs::write(repo.path.join("tracked.txt"), "unstaged edit\n").unwrap();
        fs::write(repo.path.join("file[1].txt"), "literal change\n").unwrap();
        fs::write(repo.path.join("file1.txt"), "keep this edit\n").unwrap();
        repo.run(&["add", "file1.txt"]);
        let result = discard_test_file(&repo, "file[1].txt");
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(
            fs::read_to_string(repo.path.join("file[1].txt")).unwrap(),
            "literal original\n"
        );
        let result = discard_test_file(&repo, "tracked.txt");
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(
            fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
            "original\n"
        );
        assert_eq!(repo.run(&["show", ":file1.txt"]), "keep this edit\n");
        assert_eq!(
            fs::read_to_string(repo.path.join("file1.txt")).unwrap(),
            "keep this edit\n"
        );
        repo.run(&["mv", "tracked.txt", "renamed.txt"]);
        fs::write(repo.path.join("tracked.txt"), "new file at the old path\n").unwrap();
        let result = discard_test_file(&repo, "renamed.txt");
        assert!(result.error.is_some());
        assert_eq!(
            fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
            "new file at the old path\n"
        );
        assert!(repo.path.join("renamed.txt").exists());
        fs::remove_file(repo.path.join("tracked.txt")).unwrap();
        let result = discard_test_file(&repo, "renamed.txt");
        assert!(result.error.is_none(), "{:?}", result.error);
        assert!(repo.path.join("tracked.txt").exists());
        assert!(!repo.path.join("renamed.txt").exists());
        repo.run(&["rm", "tracked.txt"]);
        let result = discard_test_file(&repo, "tracked.txt");
        assert!(result.error.is_none(), "{:?}", result.error);
        assert_eq!(
            fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
            "original\n"
        );
        assert_eq!(
            repo.run(&["diff", "--cached", "--name-only"]).trim(),
            "file1.txt"
        );
    }

    #[test]
    fn discard_removes_only_selected_new_files_even_before_the_first_commit() {
        let _locale = crate::test_support::chinese();
        for initial_commit in [false, true] {
            let Some(repo) = TestRepository::new() else {
                return;
            };
            repo.stage("keep\n");
            if initial_commit {
                assert!(repo.commit("seed", false).committed);
            }
            for path in ["new [1].txt", "untracked.txt", "keep.txt"] {
                fs::write(repo.path.join(path), "new\n").unwrap();
            }
            repo.run(&["add", "--", "new [1].txt"]);
            for path in ["new [1].txt", "untracked.txt"] {
                let result = discard_test_file(&repo, path);
                assert!(result.error.is_none(), "{:?}", result.error);
                assert!(!repo.path.join(path).exists());
            }
            assert_eq!(
                fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
                "keep\n"
            );
            assert!(repo.path.join("keep.txt").exists());
            if !initial_commit {
                assert_eq!(
                    repo.run(&["diff", "--cached", "--name-only"]).trim(),
                    "tracked.txt"
                );
            }
        }
    }

    #[test]
    fn discard_rejects_stale_state_unsafe_paths_and_directories() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("original\n");
        assert!(repo.commit("seed", false).committed);
        fs::write(repo.path.join("tracked.txt"), "keep\n").unwrap();
        let snapshot = load(&repo.path, &AtomicBool::new(false)).unwrap();
        let file = snapshot.files[0].clone();
        repo.run(&["add", "tracked.txt"]);
        let result = operate(
            &repo.path,
            Operation::Discard {
                file: file.clone(),
                target: snapshot.target,
            },
            &AtomicBool::new(false),
        );
        assert!(result.error.is_some());
        let target = commit_target(&repo.git, &repo.path, &AtomicBool::new(false)).unwrap();
        // A fresh target must not make an outdated worktree status acceptable.
        let result = operate(
            &repo.path,
            Operation::Discard {
                file: file.clone(),
                target: target.clone(),
            },
            &AtomicBool::new(false),
        );
        assert!(result.error.is_some());
        fs::create_dir(repo.path.join("directory")).unwrap();
        fs::write(repo.path.join("directory/keep.txt"), "keep\n").unwrap();
        for path in ["../outside.txt", ":(glob)*", "directory", "missing.txt"] {
            let file = ChangedFile {
                path: path.into(),
                ..file.clone()
            };
            let result = operate(
                &repo.path,
                Operation::Discard {
                    file,
                    target: target.clone(),
                },
                &AtomicBool::new(false),
            );
            assert!(result.error.is_some(), "accepted {path}");
        }
        assert_eq!(
            fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
            "keep\n"
        );
        assert!(repo.path.join("directory/keep.txt").exists());
    }

    #[test]
    fn cached_tags_survive_status_refresh_until_explicitly_reloaded() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("seed\n");
        assert!(repo.commit("seed", false).committed);
        repo.run(&["tag", "v1.0.0"]);
        let cancel = AtomicBool::new(false);
        let snapshot = load(&repo.path, &cancel).unwrap();
        repo.run(&["tag", "v1.0.1"]);
        fs::write(repo.path.join("tracked.txt"), "modified\n").unwrap();
        let cached = load_with_tags(&repo.path, &cancel, Some(snapshot.tags)).unwrap();
        assert_eq!(cached.tags, vec!["v1.0.0"]);
        assert!(
            cached
                .files
                .iter()
                .any(|file| file.path == "tracked.txt" && file.unstaged())
        );
        assert_eq!(
            load(&repo.path, &cancel).unwrap().tags,
            vec!["v1.0.1", "v1.0.0"]
        );
    }

    #[test]
    fn auto_stage_tracked_updates_versioned_and_manually_added_files() {
        let _locale = crate::test_support::chinese();
        let repo = TestRepository::new().expect("Git required for automatic staging");
        repo.stage("initial\n");
        fs::create_dir(repo.path.join("nested")).unwrap();
        for name in [
            "deleted.txt",
            "literal[1].txt",
            "literal1.txt",
            "中文 文件.txt",
            "nested/versioned.txt",
        ] {
            fs::write(repo.path.join(name), "before\n").unwrap();
        }
        repo.run(&["add", "."]);
        repo.run(&["commit", "-qm", "initial"]);
        repo.stage("partially staged\n");
        fs::write(repo.path.join("tracked.txt"), "latest\n").unwrap();
        fs::remove_file(repo.path.join("deleted.txt")).unwrap();
        for name in [
            "literal[1].txt",
            "literal1.txt",
            "中文 文件.txt",
            "nested/versioned.txt",
        ] {
            fs::write(repo.path.join(name), "after\n").unwrap();
        }
        fs::write(repo.path.join("added.txt"), "added\n").unwrap();
        repo.run(&["add", "added.txt"]);
        fs::write(repo.path.join("added.txt"), "edited after adding\n").unwrap();
        fs::write(repo.path.join("untracked.txt"), "manual only\n").unwrap();
        let cancel = AtomicBool::new(false);
        let result = operate(
            &repo.path.join("nested"),
            Operation::StageTracked {
                files: [
                    "tracked.txt",
                    "deleted.txt",
                    "literal[1].txt",
                    "中文 文件.txt",
                    "nested/versioned.txt",
                    "added.txt",
                ]
                .map(str::to_string)
                .to_vec(),
                target: load(&repo.path, &cancel).unwrap().target,
            },
            &cancel,
        );
        assert_eq!(result.error, None, "{result:?}");
        let snapshot = load(&repo.path, &cancel).unwrap();
        assert_eq!(snapshot.staged_count(), 6);
        assert_eq!(snapshot.untracked_count(), 1);
        assert_eq!(snapshot.unstaged_count(), 1);
        assert!(
            snapshot
                .files
                .iter()
                .any(|f| f.path == "literal1.txt" && f.unstaged())
        );
        assert_eq!(repo.run(&["show", ":tracked.txt"]), "latest\n");
        assert_eq!(repo.run(&["show", ":nested/versioned.txt"]), "after\n");
        assert_eq!(repo.run(&["show", ":added.txt"]), "edited after adding\n");
        assert!(repo.run(&["ls-files", "--", "untracked.txt"]).is_empty());
    }

    #[test]
    fn auto_stage_tracked_respects_excludes_and_preserves_intent_to_add() {
        let _locale = crate::test_support::chinese();
        let repo = TestRepository::new().expect("Git required for automatic staging");
        repo.run(&["config", "core.autocrlf", "false"]);
        repo.stage("initial\n");
        repo.run(&["commit", "-qm", "initial"]);
        for name in ["added.txt", "intent.txt"] {
            fs::write(repo.path.join(name), "manually added\n").unwrap();
        }
        repo.run(&["add", "--", "added.txt"]);
        repo.run(&["add", "-N", "--", "intent.txt"]);
        fs::write(
            repo.path.join(".gitignore"),
            "project.private\nadded.txt\ntracked.txt\n",
        )
        .unwrap();
        fs::write(repo.path.join(".git/info/exclude"), "local.private\n").unwrap();
        let excludes = repo.path.join(".git/global-ignore");
        fs::write(&excludes, "global.private\nintent.txt\n").unwrap();
        // Exercise core.excludesFile without changing the user's global config.
        repo.run(&["config", "core.excludesFile", excludes.to_str().unwrap()]);
        fs::create_dir(repo.path.join("nested")).unwrap();
        fs::write(repo.path.join("nested/.gitignore"), "nested.private\n").unwrap();
        let new_files = [
            "project.private",
            "local.private",
            "global.private",
            "nested/nested.private",
            "untracked.txt",
            "added.txt",
            "intent.txt",
        ];
        for name in new_files {
            fs::write(repo.path.join(name), "new worktree content\n").unwrap();
        }
        fs::write(repo.path.join("tracked.txt"), "versioned edit\n").unwrap();
        let cancel = AtomicBool::new(false);
        let snapshot = load(&repo.path, &cancel).unwrap();
        for name in &new_files[..4] {
            assert!(!snapshot.files.iter().any(|file| file.path == *name));
            // Explicit staging must still be rejected by Git's exclude rules.
            let result = operate(
                &repo.path,
                Operation::Stage {
                    files: vec![name.to_string()],
                    target: snapshot.target.clone(),
                },
                &cancel,
            );
            assert!(result.error.is_some(), "{name}: {result:?}");
        }
        let result = operate(
            &repo.path,
            Operation::StageTracked {
                files: std::iter::once("tracked.txt")
                    .chain(new_files)
                    .map(str::to_string)
                    .collect(),
                target: snapshot.target,
            },
            &cancel,
        );
        assert_eq!(result.error, None, "{result:?}");
        assert_eq!(repo.run(&["show", ":tracked.txt"]), "versioned edit\n");
        assert_eq!(repo.run(&["show", ":added.txt"]), "new worktree content\n");
        assert!(repo.run(&["show", ":intent.txt"]).is_empty());
        for name in &new_files[..5] {
            assert!(repo.run(&["ls-files", "--", name]).is_empty(), "{name}");
        }
        let index = fs::read(repo.path.join(".git/index")).unwrap();
        let result = operate(
            &repo.path,
            Operation::StageTracked {
                files: new_files
                    .into_iter()
                    .filter(|name| *name != "added.txt")
                    .map(str::to_string)
                    .collect(),
                target: load(&repo.path, &cancel).unwrap().target,
            },
            &cancel,
        );
        assert_eq!(result.error, None, "{result:?}");
        assert_eq!(fs::read(repo.path.join(".git/index")).unwrap(), index);
    }

    #[test]
    fn auto_stage_tracked_updates_manually_added_files_before_the_first_commit() {
        let _locale = crate::test_support::chinese();
        let repo = TestRepository::new().expect("Git required for automatic staging");
        fs::write(repo.path.join("new.txt"), "manual snapshot\n").unwrap();
        fs::write(repo.path.join("empty.txt"), "").unwrap();
        fs::write(repo.path.join("deleted.txt"), "manual snapshot\n").unwrap();
        repo.run(&["add", "--", "new.txt", "empty.txt", "deleted.txt"]);
        fs::write(repo.path.join("new.txt"), "later edit\n").unwrap();
        fs::write(repo.path.join("empty.txt"), "no longer empty\n").unwrap();
        fs::remove_file(repo.path.join("deleted.txt")).unwrap();
        fs::write(repo.path.join("untracked.txt"), "manual only\n").unwrap();
        fs::write(repo.path.join("intent.txt"), "not staged yet\n").unwrap();
        repo.run(&["add", "-N", "--", "intent.txt"]);
        let cancel = AtomicBool::new(false);
        let target = load(&repo.path, &cancel).unwrap().target;
        assert_eq!(target.head, None);
        let result = operate(
            &repo.path,
            Operation::StageTracked {
                files: [
                    "new.txt",
                    "empty.txt",
                    "deleted.txt",
                    "untracked.txt",
                    "intent.txt",
                ]
                .map(str::to_string)
                .to_vec(),
                target,
            },
            &cancel,
        );
        assert_eq!(result.error, None, "{result:?}");
        assert_eq!(repo.run(&["show", ":new.txt"]), "later edit\n");
        assert_eq!(repo.run(&["show", ":empty.txt"]), "no longer empty\n");
        assert!(repo.run(&["ls-files", "--", "deleted.txt"]).is_empty());
        assert!(repo.run(&["ls-files", "--", "untracked.txt"]).is_empty());
        assert!(repo.run(&["show", ":intent.txt"]).is_empty());
    }

    #[test]
    fn auto_stage_tracked_does_not_expand_replaced_files_into_new_children() {
        let _locale = crate::test_support::chinese();
        let repo = TestRepository::new().expect("Git required for automatic staging");
        repo.stage("initial\n");
        fs::write(repo.path.join("node"), "versioned file\n").unwrap();
        repo.run(&["add", "--", "node"]);
        repo.run(&["commit", "-qm", "initial"]);
        fs::remove_file(repo.path.join("node")).unwrap();
        fs::create_dir(repo.path.join("node")).unwrap();
        fs::write(repo.path.join("node/new.txt"), "manual snapshot\n").unwrap();
        repo.run(&["add", "--all", "--", "node"]);
        fs::write(repo.path.join("node/new.txt"), "later edit\n").unwrap();
        fs::write(repo.path.join("tracked.txt"), "versioned edit\n").unwrap();
        let cancel = AtomicBool::new(false);
        let result = operate(
            &repo.path,
            Operation::StageTracked {
                files: ["tracked.txt", "node"].map(str::to_string).to_vec(),
                target: load(&repo.path, &cancel).unwrap().target,
            },
            &cancel,
        );
        assert_eq!(result.error, None, "{result:?}");
        assert_eq!(repo.run(&["show", ":tracked.txt"]), "versioned edit\n");
        assert_eq!(repo.run(&["show", ":node/new.txt"]), "manual snapshot\n");
        let result = operate(
            &repo.path,
            Operation::StageTracked {
                files: vec!["node/new.txt".into()],
                target: load(&repo.path, &cancel).unwrap().target,
            },
            &cancel,
        );
        assert_eq!(result.error, None, "{result:?}");
        assert_eq!(repo.run(&["show", ":node/new.txt"]), "later edit\n");
    }

    #[test]
    fn auto_stage_tracked_rejects_stale_index_and_preserves_unresolved_conflicts() {
        let _locale = crate::test_support::chinese();
        let repo = TestRepository::new().expect("Git required for automatic staging");
        repo.stage("initial\n");
        repo.run(&["commit", "-qm", "initial"]);
        let cancel = AtomicBool::new(false);
        let target = load(&repo.path, &cancel).unwrap().target;
        repo.stage("changed index\n");
        let result = operate(
            &repo.path,
            Operation::StageTracked {
                files: vec!["tracked.txt".into()],
                target,
            },
            &cancel,
        );
        assert!(result.error.unwrap().contains("暂存区已变化"));
        repo.run(&["commit", "-qm", "main edit"]);
        repo.run(&["checkout", "-qb", "other", "HEAD~"]);
        repo.stage("other branch\n");
        repo.run(&["commit", "-qm", "other edit"]);
        let merge = std::process::Command::new(&repo.git)
            .args(["merge", "main", "--no-edit"])
            .current_dir(&repo.path)
            .output()
            .unwrap();
        assert!(!merge.status.success());
        let conflicts = repo.run(&["ls-files", "--unmerged"]);
        assert!(!conflicts.is_empty());
        let target = load(&repo.path, &cancel).unwrap().target;
        let operation = Operation::StageTracked {
            files: vec!["tracked.txt".into()],
            target,
        };
        assert!(
            operate(&repo.path, operation.clone(), &cancel)
                .error
                .is_some()
        );
        // Conflicts still require manual resolution without an integration marker.
        fs::remove_file(repo.path.join(".git/MERGE_HEAD")).unwrap();
        assert!(
            operate(&repo.path, operation, &cancel)
                .error
                .unwrap()
                .contains("未解决的冲突")
        );
        assert_eq!(repo.run(&["ls-files", "--unmerged"]), conflicts);
    }

    #[test]
    fn stage_selected_files_is_literal_supports_batches_and_preserves_other_changes() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        repo.run(&["commit", "-qm", "initial"]);
        for name in [
            "literal[1].txt",
            "literal1.txt",
            "中文 文件.txt",
            "outside.txt",
        ] {
            std::fs::write(repo.path.join(name), name).unwrap();
        }
        std::fs::create_dir(repo.path.join("nested")).unwrap();
        let target = load(&repo.path, &AtomicBool::new(false)).unwrap().target;
        let result = operate(
            &repo.path.join("nested"),
            Operation::Stage {
                files: vec!["literal[1].txt".into(), "中文 文件.txt".into()],
                target,
            },
            &AtomicBool::new(false),
        );
        assert_eq!(result.error, None, "{result:?}");
        let staged = repo.run(&[
            "-c",
            "core.quotepath=false",
            "diff",
            "--cached",
            "--name-only",
        ]);
        assert!(staged.contains("literal[1].txt"));
        assert!(staged.contains("中文 文件.txt"));
        assert!(
            !staged
                .lines()
                .any(|name| name == "literal1.txt" || name == "outside.txt")
        );
        assert!(
            repo.run(&["status", "--porcelain"])
                .contains("?? outside.txt")
        );
        assert!(!result.committed);
    }

    #[test]
    fn unstage_selected_files_preserves_worktree_and_other_staged_files() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        repo.run(&["commit", "-qm", "initial"]);
        let tracked = repo.run(&["ls-files"]).lines().next().unwrap().to_string();
        std::fs::write(repo.path.join(&tracked), "staged change\n").unwrap();
        std::fs::write(repo.path.join("second.txt"), "second\n").unwrap();
        repo.run(&["add", &tracked, "second.txt"]);
        std::fs::write(repo.path.join(&tracked), "worktree edit\n").unwrap();
        let target = load(&repo.path, &AtomicBool::new(false)).unwrap().target;
        let result = operate(
            &repo.path,
            Operation::Unstage {
                files: vec![tracked.clone()],
                target,
            },
            &AtomicBool::new(false),
        );
        assert_eq!(result.error, None, "{result:?}");
        let status = repo.run(&["status", "--porcelain"]);
        assert!(status.contains("A  second.txt"), "{status}");
        assert!(status.contains(&format!(" M {tracked}")), "{status}");
        assert_eq!(
            std::fs::read_to_string(repo.path.join(&tracked)).unwrap(),
            "worktree edit\n"
        );
    }
    #[test]
    fn staging_rejects_stale_index_and_paths_outside_the_repository() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        repo.run(&["commit", "-qm", "initial"]);
        std::fs::write(repo.path.join("chosen.txt"), "chosen").unwrap();
        let target = load(&repo.path, &AtomicBool::new(false)).unwrap().target;
        for name in ["../outside", "C:/outside", ":(glob)*", "./chosen.txt"] {
            let result = operate(
                &repo.path,
                Operation::Stage {
                    files: vec![name.into()],
                    target: target.clone(),
                },
                &AtomicBool::new(false),
            );
            assert!(result.error.is_some(), "unsafe path {name}");
        }
        std::fs::write(repo.path.join("other.txt"), "other").unwrap();
        repo.run(&["add", "other.txt"]);
        let result = operate(
            &repo.path,
            Operation::Stage {
                files: vec!["chosen.txt".into()],
                target,
            },
            &AtomicBool::new(false),
        );
        assert!(result.error.as_deref().unwrap().contains("已变化"));
        assert!(
            repo.run(&["status", "--porcelain"])
                .contains("?? chosen.txt")
        );
    }

    #[test]
    fn tag_generation_uses_stable_numeric_versions() {
        let _locale = crate::test_support::chinese();
        use crate::store::TagIncrement::*;
        let tags = ["v0.1.9", "v0.1.10", "v9.0.0-rc.1", "other"]
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(next_tag(&tags, Patch, 1).unwrap(), "v0.1.11");
        assert_eq!(next_tag(&tags, Minor, 1).unwrap(), "v0.2.0");
        assert_eq!(next_tag(&tags, Major, 1).unwrap(), "v1.0.0");
        assert_eq!(next_tag(&[], Patch, 1).unwrap(), "v0.1.0");
    }

    #[test]
    fn tagged_commit_pushes_only_requested_tag_and_rejects_conflicts() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let cancel = AtomicBool::new(false);
        repo.stage("initial\n");
        assert!(repo.commit("seed", false).committed);
        let remote = repo.seed_remote();
        repo.run(&["tag", "-a", "local-only", "-m", "local only"]);
        repo.run(&["config", "push.followTags", "true"]);
        repo.stage("next\n");
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let result = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "release".into(),
                target,
                push: true,
                tag: Some("v0.1.2".into()),
            },
            &cancel,
        );
        assert!(result.committed && result.error.is_none(), "{result:?}");
        let head = repo.run(&["rev-parse", "HEAD"]);
        assert_eq!(head, repo.run(&["rev-parse", "refs/tags/v0.1.2"]));
        assert_eq!(
            head,
            repo.run(&[
                "--git-dir",
                remote.to_str().unwrap(),
                "rev-parse",
                "refs/tags/v0.1.2"
            ])
        );
        assert!(
            repo.run(&[
                "--git-dir",
                remote.to_str().unwrap(),
                "tag",
                "-l",
                "local-only"
            ])
            .trim()
            .is_empty()
        );
        repo.stage("duplicate\n");
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let duplicate = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "duplicate".into(),
                target,
                push: false,
                tag: Some("v0.1.2".into()),
            },
            &cancel,
        );
        assert!(!duplicate.committed && duplicate.error.unwrap().contains("已存在"));
        assert_eq!(head, repo.run(&["rev-parse", "HEAD"]));
    }

    #[test]
    fn invalid_tag_is_rejected_and_locked_tag_reports_partial_commit() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let cancel = AtomicBool::new(false);
        repo.stage("initial\n");
        assert!(repo.commit("seed", false).committed);
        repo.stage("next\n");
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let result = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "invalid".into(),
                target: target.clone(),
                push: false,
                tag: Some("bad tag".into()),
            },
            &cancel,
        );
        assert!(!result.committed && result.error.is_some());
        std::fs::create_dir_all(repo.path.join(".git/refs/tags")).unwrap();
        std::fs::write(repo.path.join(".git/refs/tags/v0.1.4.lock"), "locked").unwrap();
        let result = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "valid commit".into(),
                target,
                push: false,
                tag: Some("v0.1.4".into()),
            },
            &cancel,
        );
        assert!(result.committed && result.error.is_some(), "{result:?}");
        assert_eq!(
            result.message.lines().next(),
            Some("提交已成功，创建标签失败")
        );
        assert!(result.message.contains("] valid commit"));
        assert_eq!(
            repo.run(&["log", "-1", "--format=%s"]).trim(),
            "valid commit"
        );
    }

    #[test]
    fn conduit_release_checks_staged_cargo_version_before_commit() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let cancel = AtomicBool::new(false);
        std::fs::create_dir_all(repo.path.join(".github/workflows")).unwrap();
        std::fs::write(
            repo.path.join(".github/workflows/release.yml"),
            "Leo-Lee-j/conduit\nTag must match Cargo.toml\n",
        )
        .unwrap();
        std::fs::write(
            repo.path.join("Cargo.toml"),
            "[package]\nname = \"conduit\"\nversion = \"0.1.1\"\n",
        )
        .unwrap();
        repo.run(&["add", ".github/workflows/release.yml", "Cargo.toml"]);
        // An unstaged version edit must not affect the version that is actually committed.
        std::fs::write(
            repo.path.join("Cargo.toml"),
            "[package]\nname = \"conduit\"\nversion = \"0.1.2\"\n",
        )
        .unwrap();
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let result = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "release".into(),
                target,
                push: true,
                tag: Some("v0.1.2".into()),
            },
            &cancel,
        );
        assert!(!result.committed && result.error.unwrap().contains("0.1.1"));
        assert!(validate_conduit_release(&repo.git, &repo.path, "v0.1.1", "", &cancel).is_ok());
        assert!(
            validate_conduit_release(&repo.git, &repo.path, "v0.1.1-rc.1", "", &cancel).is_err()
        );

        std::fs::write(
            repo.path.join("Cargo.toml"),
            "[package]\nname = \"conduit\"\nversion = \"0.1.2-beta.1\"\n",
        )
        .unwrap();
        repo.run(&["add", "Cargo.toml"]);
        // Beta releases follow the same staged-tree rule as stable releases.
        std::fs::write(
            repo.path.join("Cargo.toml"),
            "[package]\nname = \"conduit\"\nversion = \"0.1.2-beta.2\"\n",
        )
        .unwrap();
        assert!(
            validate_conduit_release(&repo.git, &repo.path, "v0.1.2-beta.1", "", &cancel).is_ok()
        );
        for tag in [
            "v0.1.2-beta.2",
            "v0.1.2",
            "v0.1.2-beta.0",
            "v0.1.2-beta.01",
            "v0.1.2-beta.1+build",
            "v0.1.2-rc.1",
        ] {
            assert!(
                validate_conduit_release(&repo.git, &repo.path, tag, "", &cancel).is_err(),
                "unexpectedly accepted {tag}"
            );
        }
    }

    #[test]
    fn custom_tag_steps_and_bounds() {
        let _locale = crate::test_support::chinese();
        use crate::store::TagIncrement::*;
        let tags = vec!["v0.1.1".into()];
        assert_eq!(next_tag(&tags, Patch, 10).unwrap(), "v0.1.11");
        assert_eq!(next_tag(&tags, Minor, 2).unwrap(), "v0.3.0");
        assert_eq!(next_tag(&tags, Major, 2).unwrap(), "v2.0.0");
        assert!(next_tag(&tags, Patch, 0).is_err());
        assert!(next_tag(&["v0.0.18446744073709551615".into()], Patch, 1).is_err());
    }

    #[test]
    fn remote_tag_refresh_does_not_modify_local_refs_and_observes_deletion() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let cancel = AtomicBool::new(false);
        repo.stage("seed\n");
        assert!(repo.commit("seed", false).committed);
        let remote = repo.seed_remote();
        repo.run(&[
            "--git-dir",
            remote.to_str().unwrap(),
            "tag",
            "v1.0.0",
            "refs/heads/main",
        ]);
        repo.run(&["tag", "local-only"]);
        let result = load_remote_tags(&repo.path, &cancel).unwrap();
        assert_eq!(result.remote, "origin");
        assert_eq!(result.names, vec!["v1.0.0"]);
        assert_eq!(repo.run(&["tag", "-l"]).trim(), "local-only");
        repo.run(&["branch", "--unset-upstream"]);
        assert_eq!(
            load_remote_tags(&repo.path, &cancel).unwrap().names,
            vec!["v1.0.0"]
        );
        repo.run(&["checkout", "--detach", "HEAD"]);
        assert_eq!(
            load_remote_tags(&repo.path, &cancel).unwrap().names,
            vec!["v1.0.0"]
        );
        repo.run(&["--git-dir", remote.to_str().unwrap(), "tag", "-d", "v1.0.0"]);
        assert!(
            load_remote_tags(&repo.path, &cancel)
                .unwrap()
                .names
                .is_empty()
        );
        assert_eq!(repo.run(&["tag", "-l"]).trim(), "local-only");
    }

    #[test]
    fn tag_retry_can_use_an_upstream_configured_after_commit() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let cancel = AtomicBool::new(false);
        repo.stage("seed\n");
        assert!(repo.commit("seed", false).committed);
        repo.stage("release\n");
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let result = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "release".into(),
                target,
                push: true,
                tag: Some("v0.1.2".into()),
            },
            &cancel,
        );
        let retry = result.retry_tag.expect("missing upstream retains retry");
        assert!(retry.remote.is_empty());
        let remote = repo.seed_remote();
        let done = operate(&repo.path, Operation::RetryTag(retry.clone()), &cancel);
        assert!(done.retry_completed && done.error.is_none(), "{done:?}");
        assert_eq!(
            repo.run(&[
                "--git-dir",
                remote.to_str().unwrap(),
                "rev-parse",
                "refs/tags/v0.1.2"
            ])
            .trim(),
            retry.oid
        );
    }

    #[test]
    fn tag_retry_requires_branch_push_and_refuses_changed_refs() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let cancel = AtomicBool::new(false);
        repo.stage("seed\n");
        assert!(repo.commit("seed", false).committed);
        let remote = repo.seed_remote();
        repo.run(&[
            "--git-dir",
            remote.to_str().unwrap(),
            "config",
            "receive.advertiseAtomic",
            "false",
        ]);
        repo.stage("release\n");
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let result = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "release".into(),
                target,
                push: true,
                tag: Some("v0.1.2".into()),
            },
            &cancel,
        );
        assert!(result.committed && result.error.is_some(), "{result:?}");
        let retry = result.retry_tag.expect("retry metadata");
        let rejected = operate(&repo.path, Operation::RetryTag(retry.clone()), &cancel);
        assert!(rejected.error.as_deref().unwrap().contains("尚未包含"));
        repo.run(&["push", "origin", "main"]);
        let done = operate(&repo.path, Operation::RetryTag(retry.clone()), &cancel);
        assert!(done.retry_completed && done.error.is_none(), "{done:?}");
        assert_eq!(
            repo.run(&[
                "--git-dir",
                remote.to_str().unwrap(),
                "rev-parse",
                "refs/tags/v0.1.2"
            ])
            .trim(),
            retry.oid
        );
        assert!(
            operate(&repo.path, Operation::RetryTag(retry.clone()), &cancel)
                .error
                .is_none()
        );
        repo.run(&[
            "--git-dir",
            remote.to_str().unwrap(),
            "tag",
            "-f",
            "v0.1.2",
            "HEAD~1",
        ]);
        let conflict = operate(&repo.path, Operation::RetryTag(retry.clone()), &cancel);
        assert!(conflict.error.unwrap().contains("远程已存在"));
        repo.run(&["tag", "-f", "v0.1.2", "HEAD~1"]);
        assert!(
            operate(&repo.path, Operation::RetryTag(retry), &cancel)
                .error
                .unwrap()
                .contains("本地标签")
        );
    }

    #[test]
    fn atomic_tag_conflict_leaves_remote_branch_unchanged() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let cancel = AtomicBool::new(false);
        repo.stage("initial\n");
        assert!(repo.commit("seed", false).committed);
        let remote = repo.seed_remote();
        repo.run(&["tag", "v0.1.3"]);
        repo.run(&["push", "origin", "refs/tags/v0.1.3"]);
        repo.run(&["tag", "-d", "v0.1.3"]);
        let old = repo.run(&[
            "--git-dir",
            remote.to_str().unwrap(),
            "rev-parse",
            "refs/heads/main",
        ]);
        repo.stage("next\n");
        let target = commit_target(&repo.git, &repo.path, &cancel).unwrap();
        let result = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "release".into(),
                target,
                push: true,
                tag: Some("v0.1.3".into()),
            },
            &cancel,
        );
        assert!(result.committed && result.error.is_some(), "{result:?}");
        assert!(result.message.contains("本地标签"));
        assert_eq!(
            old,
            repo.run(&[
                "--git-dir",
                remote.to_str().unwrap(),
                "rev-parse",
                "refs/heads/main"
            ])
        );
        assert_ne!(old, repo.run(&["rev-parse", "refs/tags/v0.1.3"]));
    }

    #[test]
    fn commit_only_includes_index_and_preserves_unstaged_and_untracked_files() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        assert!(repo.commit("seed", false).committed);
        repo.stage("staged\n");
        std::fs::write(repo.path.join("tracked.txt"), "unstaged\n").unwrap();
        std::fs::write(repo.path.join("private.txt"), "untracked\n").unwrap();
        let message = "feat: 提交说明 `literal` $(literal)\n\n仅提交暂存区。";
        let outcome = repo.commit(message, false);
        assert!(outcome.committed && outcome.error.is_none(), "{outcome:?}");
        let oid = repo.run(&["rev-parse", "HEAD"]);
        assert_eq!(
            outcome.message,
            format!(
                "提交成功\n[main {}] {}",
                &oid[..7],
                message.lines().next().unwrap()
            )
        );
        assert_eq!(repo.run(&["show", "HEAD:tracked.txt"]).trim(), "staged");
        assert_eq!(
            std::fs::read_to_string(repo.path.join("tracked.txt")).unwrap(),
            "unstaged\n"
        );
        assert!(
            repo.run(&["status", "--porcelain"])
                .contains("?? private.txt")
        );
        assert_eq!(repo.run(&["log", "-1", "--format=%B"]).trim(), message);
        assert_eq!(repo.metadata().ahead, 2); // No upstream: local unpublished history.
    }

    #[test]
    fn commit_rejects_changed_index_branch_and_invalid_requests() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        assert!(repo.commit("seed", false).committed);
        repo.stage("first\n");
        let target = commit_target(&repo.git, &repo.path, &AtomicBool::new(false)).unwrap();
        let before = repo.run(&["rev-parse", "HEAD"]);
        repo.stage("second\n");
        let changed = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "stale".into(),
                target,
                push: false,
                tag: None,
            },
            &AtomicBool::new(false),
        );
        assert!(!changed.committed && changed.error.unwrap().contains("变化"));
        let target = commit_target(&repo.git, &repo.path, &AtomicBool::new(false)).unwrap();
        repo.run(&["checkout", "-q", "-b", "other"]);
        let changed = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "wrong branch".into(),
                target,
                push: false,
                tag: None,
            },
            &AtomicBool::new(false),
        );
        assert!(!changed.committed && changed.error.unwrap().contains("变化"));
        assert!(!repo.commit(" \n", false).committed);
        assert_eq!(repo.run(&["rev-parse", "HEAD"]), before);
        let target = commit_target(&repo.git, &repo.path, &AtomicBool::new(false)).unwrap();
        let cancelled = operate(
            &repo.path,
            Operation::Commit {
                stage: Vec::new(),
                files: None,
                message: "cancelled".into(),
                target,
                push: false,
                tag: None,
            },
            &AtomicBool::new(true),
        );
        assert!(!cancelled.committed);
        assert_eq!(repo.run(&["rev-parse", "HEAD"]), before);
        repo.run(&["checkout", "--detach", "-q"]);
        assert!(
            repo.commit("detached", false)
                .error
                .unwrap()
                .contains("分离")
        );
    }

    #[test]
    fn push_counts_follow_upstream_and_commit_and_push_clears_pending() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        assert!(repo.commit("seed", false).committed);
        let remote = repo.seed_remote();
        assert_eq!(repo.metadata().ahead, 0);
        repo.stage("second\n");
        assert!(repo.commit("second", false).committed);
        assert_eq!(repo.metadata().ahead, 1);
        repo.stage("third\n");
        assert!(repo.commit("third", false).committed);
        assert_eq!(repo.metadata().ahead, 2);
        let repository = repo.metadata();
        let selected = repository
            .branch_info
            .into_iter()
            .find(|branch| branch.full_ref == "refs/heads/main")
            .unwrap();
        let pushed = operate(
            &repo.path,
            Operation::Branch(Box::new(BranchRequest {
                expected: repository.context,
                selected: Some(selected),
                action: BranchAction::Push {
                    remote: "origin".into(),
                    destination: "main".into(),
                    set_upstream: false,
                },
            })),
            &AtomicBool::new(false),
        );
        assert!(pushed.error.is_none(), "{pushed:?}");
        assert_eq!(repo.metadata().ahead, 0);
        repo.stage("fourth\n");
        let outcome = repo.commit("fourth", true);
        assert!(outcome.committed && outcome.error.is_none(), "{outcome:?}");
        assert_eq!(outcome.message.lines().next(), Some("提交并推送成功"));
        assert!(outcome.message.contains("] fourth"));
        assert_eq!(repo.metadata().ahead, 0);
        assert_eq!(
            repo.run(&["rev-parse", "HEAD"]),
            repo.run(&[
                "--git-dir",
                remote.to_str().unwrap(),
                "rev-parse",
                "refs/heads/main"
            ])
        );
    }

    #[test]
    fn failed_push_keeps_successful_commit_and_pending_count() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        let no_remote = repo.commit("first", true);
        assert!(no_remote.committed && no_remote.error.unwrap().contains("远程仓库"));
        assert_eq!(repo.metadata().ahead, 1);
        repo.seed_remote();
        // Keep the tracking ref but point the remote at a missing local directory.
        repo.run(&[
            "remote",
            "set-url",
            "origin",
            repo.path.join("missing.git").to_str().unwrap(),
        ]);
        repo.stage("second\n");
        let failed = repo.commit("second", true);
        assert!(failed.committed && failed.error.is_some());
        let oid = repo.run(&["rev-parse", "HEAD"]);
        assert_eq!(
            failed.message,
            format!("提交已成功，推送失败\n[main {}] second", &oid[..7])
        );
        assert_eq!(repo.metadata().ahead, 1);
        assert_eq!(repo.run(&["log", "-1", "--format=%s"]).trim(), "second");
        assert!(
            repo.commit("no staged changes", false)
                .error
                .unwrap()
                .contains("暂存")
        );
        assert_eq!(repo.run(&["rev-list", "--count", "HEAD"]).trim(), "2");
    }

    #[test]
    fn branches_preserve_slashes_unicode_and_skip_remote_head_aliases() {
        let _locale = crate::test_support::chinese();
        let branches = parse_branches(
            "refs/heads/feature/界面\0\nrefs/heads/main\0\nrefs/remotes/origin/HEAD\0refs/remotes/origin/main\nrefs/remotes/origin/main\0\n",
        );
        assert_eq!(
            branches,
            vec![
                Branch {
                    name: "feature/界面".into(),
                    remote: false
                },
                Branch {
                    name: "main".into(),
                    remote: false
                },
                Branch {
                    name: "origin/main".into(),
                    remote: true
                },
            ]
        );
    }

    #[test]
    fn status_parser_handles_tracked_untracked_renames_and_kinds() {
        let _locale = crate::test_support::chinese();
        let files = parse_status(
            b" M src/main.rs\0?? notes.md\0R  src/new.rs\0src/old.rs\0A  staged.txt\0 D gone.txt\0",
        );
        assert_eq!(files.len(), 5);
        assert_eq!(files[0].path, "src/main.rs");
        assert_eq!(files[0].kind(), ChangeKind::Modified);
        assert!(files[0].unstaged() && !files[0].staged());
        assert_eq!(files[1].kind(), ChangeKind::Added);
        assert!(files[1].untracked());
        assert_eq!(files[2].kind(), ChangeKind::Modified);
        assert_eq!(files[2].original.as_deref(), Some("src/old.rs"));
        assert_eq!(files[3].kind(), ChangeKind::Added);
        assert!(files[3].staged());
        assert_eq!(files[4].kind(), ChangeKind::Deleted);
        assert!(parse_status(b"").is_empty());
        assert!(parse_status(b"broken\0").is_empty());
    }

    #[test]
    fn diff_truncation_keeps_utf8_and_notes_the_cut() {
        let _locale = crate::test_support::chinese();
        let diff = "汉".repeat(MAX_DIFF_BYTES);
        let truncated = truncate_diff(diff);
        assert!(truncated.len() < MAX_DIFF_BYTES + 64);
        assert!(truncated.ends_with("…（已截断）\n"));
        let small = "tiny".to_string();
        assert_eq!(truncate_diff(small.clone()), small);
    }

    #[test]
    fn snapshot_counts_distinguish_staged_and_worktree_changes() {
        let _locale = crate::test_support::chinese();
        let snapshot = Snapshot {
            branch: "main".into(),
            tags: vec![],
            files: parse_status(b"M  staged\0 M worktree\0MM both\0?? new\0"),
            notes: vec![],
            target: CommitTarget::default(),
        };
        assert_eq!(snapshot.files.len(), 4);
        // Mixed index/worktree edits belong only to the unstaged file count.
        assert_eq!(snapshot.staged_count(), 1);
        assert_eq!(snapshot.unstaged_count(), 2);
        assert_eq!(snapshot.untracked_count(), 1);
        assert!(snapshot.files[0].fully_staged());
        assert!(!snapshot.files[2].fully_staged());
        assert!(!snapshot.is_clean());
        assert!(
            Snapshot {
                files: vec![],
                ..snapshot
            }
            .is_clean()
        );
    }

    #[test]
    fn real_snapshot_is_read_only_and_sees_worktree_changes() {
        let _locale = crate::test_support::chinese();
        let Some(git) = resolve_git() else {
            return;
        };
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("conduit-git-panel-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let run = |args: &[&str]| {
            let output = std::process::Command::new(&git)
                .args(args)
                .current_dir(&directory)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        assert!(load_repository(&directory, &AtomicBool::new(false)).is_err());
        run(&["init", "-q"]);
        let unborn = load_repository(&directory, &AtomicBool::new(false)).unwrap();
        assert!(!unborn.detached);
        assert_eq!(
            unborn.branches,
            vec![Branch {
                name: unborn.current.clone(),
                remote: false
            }]
        );
        std::fs::write(directory.join("tracked.txt"), "one\n").unwrap();
        run(&["add", "tracked.txt"]);
        run(&[
            "-c",
            "user.name=Conduit Test",
            "-c",
            "user.email=conduit@example.invalid",
            "commit",
            "-q",
            "-m",
            "seed",
        ]);
        run(&["branch", "feature/ui"]);
        run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        run(&[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ]);
        std::fs::write(directory.join("tracked.txt"), "one\ntwo\n").unwrap();
        std::fs::write(directory.join("new.txt"), "untracked\n").unwrap();

        let before = read_repository_bytes(&directory);
        let repository = load_repository(&directory, &AtomicBool::new(false)).unwrap();
        assert_eq!(repository.current, unborn.current);
        assert!(repository.branches.contains(&Branch {
            name: "feature/ui".into(),
            remote: false
        }));
        assert!(repository.branches.contains(&Branch {
            name: "origin/main".into(),
            remote: true
        }));
        assert!(
            !repository
                .branches
                .iter()
                .any(|branch| branch.name == "origin/HEAD")
        );
        let snapshot = load(&directory, &AtomicBool::new(false)).unwrap();
        assert!(!snapshot.branch.is_empty());
        assert!(snapshot.files.iter().any(|file| file.path == "tracked.txt"
            && file.kind() == ChangeKind::Modified
            && file.unstaged()));
        assert!(
            snapshot
                .files
                .iter()
                .any(|file| file.path == "new.txt" && file.untracked())
        );
        // Loading the panel must not touch the repository (no index lock, no
        // staging, no commits).
        assert_eq!(read_repository_bytes(&directory), before);
        run(&["checkout", "--detach", "-q"]);
        let detached_before = read_repository_bytes(&directory);
        let detached = load_repository(&directory, &AtomicBool::new(false)).unwrap();
        assert!(detached.detached);
        assert_eq!(
            detached.current,
            run(&["rev-parse", "--short", "HEAD"]).trim()
        );
        assert_eq!(read_repository_bytes(&directory), detached_before);
        let plain_directory = directory.join("not-a-repo");
        std::fs::create_dir(&plain_directory).unwrap();
        // A child directory belongs to its parent repository.
        assert!(load_repository(&plain_directory, &AtomicBool::new(false)).is_ok());
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// Byte fingerprint of the files and index under `.git`, for the read-only
    /// assertion above.
    fn read_repository_bytes(directory: &Path) -> Vec<u8> {
        let mut entries: Vec<_> = std::fs::read_dir(directory.join(".git"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .collect();
        entries.sort();
        let mut bytes = vec![];
        for path in entries {
            bytes.extend(std::fs::read(path).unwrap());
        }
        bytes
    }

    fn changed_file(path: &str, index: char, worktree: char) -> ChangedFile {
        ChangedFile {
            index,
            worktree,
            path: path.into(),
            original: None,
        }
    }

    fn parse_file_diff(patch: &str) -> Vec<gpui_kit::component::diff::DiffFile> {
        gpui_kit::component::diff::DiffFile::parse(patch)
            .expect("generated patch should parse as a Git diff")
    }

    #[test]
    fn file_diff_compares_working_tree_with_head() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("top\nalpha\nbeta\ngamma\ndelta\n");
        assert!(repo.commit("seed", false).committed);
        std::fs::write(
            repo.path.join("tracked.txt"),
            "top\nalpha\nBETA\ngamma\ndelta\n",
        )
        .unwrap();

        let diff = load_file_diff(
            &repo.path,
            &changed_file("tracked.txt", ' ', 'M'),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(diff.patch.contains("-beta"));
        assert!(diff.patch.contains("+BETA"));
        // Full-file context keeps untouched lines in the patch so the viewer
        // can expand unchanged regions instead of dropping them.
        assert!(diff.patch.contains(" top"));
        assert!(diff.patch.contains(" delta"));
        let files = parse_file_diff(&diff.patch);
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].status(),
            gpui_kit::component::diff::DiffFileStatus::Modified
        );
        assert_eq!(files[0].path().as_str(), "tracked.txt");
        assert_eq!(files[0].additions(), 1);
        assert_eq!(files[0].deletions(), 1);
    }

    #[test]
    fn file_diff_scopes_keep_index_separate_from_worktree_and_other_files() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.run(&["config", "core.autocrlf", "false"]);
        repo.stage("base\n");
        assert!(repo.commit("seed", false).committed);
        repo.stage("staged A\n");
        fs::write(repo.path.join("tracked.txt"), "unstaged B\n").unwrap();
        fs::write(repo.path.join("unchecked.txt"), "unchecked C\n").unwrap();
        repo.run(&["add", "--", "unchecked.txt"]);
        let file = changed_file("tracked.txt", 'M', 'M');
        let cancel = AtomicBool::new(false);
        let staged =
            load_file_diff_scoped(&repo.path, &file, FileDiffScope::Staged, &cancel).unwrap();
        let unstaged =
            load_file_diff_scoped(&repo.path, &file, FileDiffScope::Unstaged, &cancel).unwrap();
        let all = load_file_diff_scoped(&repo.path, &file, FileDiffScope::All, &cancel).unwrap();
        assert!(staged.patch.contains("-base\n") && staged.patch.contains("+staged A\n"));
        assert!(!staged.patch.contains("unstaged B"));
        assert!(unstaged.patch.contains("-staged A\n") && unstaged.patch.contains("+unstaged B\n"));
        assert!(all.patch.contains("-base\n") && all.patch.contains("+unstaged B\n"));
        for diff in [&staged, &unstaged, &all] {
            assert!(!diff.patch.contains("unchecked C"));
        }
        assert_eq!(repo.run(&["show", ":tracked.txt"]), "staged A\n");
        assert_eq!(repo.run(&["show", ":unchecked.txt"]), "unchecked C\n");
    }

    #[test]
    fn file_diff_scopes_handle_unborn_index_deleted_and_untracked_files() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.run(&["config", "core.autocrlf", "false"]);
        repo.stage("first index\n");
        fs::write(repo.path.join("tracked.txt"), "first working\n").unwrap();
        let file = changed_file("tracked.txt", 'A', 'M');
        let cancel = AtomicBool::new(false);
        let staged =
            load_file_diff_scoped(&repo.path, &file, FileDiffScope::Staged, &cancel).unwrap();
        assert!(staged.patch.contains("+first index") && !staged.patch.contains("first working"));
        let unstaged =
            load_file_diff_scoped(&repo.path, &file, FileDiffScope::Unstaged, &cancel).unwrap();
        assert!(
            unstaged.patch.contains("-first index") && unstaged.patch.contains("+first working")
        );
        assert!(repo.commit("seed", false).committed);
        repo.run(&["rm", "-f", "--", "tracked.txt"]);
        let deleted = load_file_diff_scoped(
            &repo.path,
            &changed_file("tracked.txt", 'D', ' '),
            FileDiffScope::Staged,
            &cancel,
        )
        .unwrap();
        assert!(deleted.patch.contains("-first index"));
        fs::write(repo.path.join("new.txt"), "untracked\n").unwrap();
        let new = changed_file("new.txt", '?', '?');
        assert!(
            load_file_diff_scoped(&repo.path, &new, FileDiffScope::Staged, &cancel)
                .unwrap()
                .patch
                .is_empty()
        );
        assert!(
            load_file_diff_scoped(&repo.path, &new, FileDiffScope::Unstaged, &cancel)
                .unwrap()
                .patch
                .contains("+untracked")
        );
    }

    #[test]
    fn file_diff_treats_untracked_and_added_files_as_new() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        std::fs::write(repo.path.join("notes.md"), "alpha\nbeta\n").unwrap();
        let untracked = load_file_diff(
            &repo.path,
            &changed_file("notes.md", '?', '?'),
            &AtomicBool::new(false),
        )
        .unwrap();
        let files = parse_file_diff(&untracked.patch);
        assert_eq!(files.len(), 1);
        assert_eq!(
            files[0].status(),
            gpui_kit::component::diff::DiffFileStatus::Added
        );
        assert_eq!(files[0].additions(), 2);
        assert_eq!(files[0].deletions(), 0);

        // An added file in a repository without HEAD still gets a readable
        // empty-to-working-tree preview.
        repo.run(&["add", "notes.md"]);
        let added = load_file_diff(
            &repo.path,
            &changed_file("notes.md", 'A', ' '),
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(added.notes.iter().any(|note| note.contains("尚无提交")));
        let files = parse_file_diff(&added.patch);
        assert_eq!(
            files[0].status(),
            gpui_kit::component::diff::DiffFileStatus::Added
        );
        assert_eq!(files[0].additions(), 2);
    }

    #[test]
    fn file_diff_shows_deletions_and_binary_markers() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        assert!(repo.commit("seed", false).committed);
        std::fs::remove_file(repo.path.join("tracked.txt")).unwrap();
        let deleted = load_file_diff(
            &repo.path,
            &changed_file("tracked.txt", ' ', 'D'),
            &AtomicBool::new(false),
        )
        .unwrap();
        let files = parse_file_diff(&deleted.patch);
        assert_eq!(
            files[0].status(),
            gpui_kit::component::diff::DiffFileStatus::Deleted
        );
        assert_eq!(files[0].deletions(), 1);

        std::fs::write(repo.path.join("blob.bin"), b"abc\0def").unwrap();
        let binary = load_file_diff(
            &repo.path,
            &changed_file("blob.bin", '?', '?'),
            &AtomicBool::new(false),
        )
        .unwrap();
        let files = parse_file_diff(&binary.patch);
        assert!(files[0].is_binary());
        assert_eq!(
            files[0].status(),
            gpui_kit::component::diff::DiffFileStatus::Added
        );
    }

    #[test]
    fn file_diff_rejects_oversized_patches() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let line = "0123456789abcdef\n";
        let body = line.repeat(5 * 1024 * 1024 / line.len());
        repo.stage(&body);
        assert!(repo.commit("seed large file", false).committed);
        std::fs::write(
            repo.path.join("tracked.txt"),
            format!("modified\n{}", &body[line.len()..]),
        )
        .unwrap();

        let error = load_file_diff(
            &repo.path,
            &changed_file("tracked.txt", ' ', 'M'),
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("超过 4 MiB"));
    }

    #[test]
    fn file_diff_resolves_paths_from_a_workspace_subdirectory() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        repo.stage("initial\n");
        assert!(repo.commit("seed", false).committed);
        std::fs::create_dir(repo.path.join("nested")).unwrap();
        std::fs::write(repo.path.join("tracked.txt"), "nested edit\n").unwrap();
        let diff = load_file_diff(
            &repo.path.join("nested"),
            &changed_file("tracked.txt", ' ', 'M'),
            &AtomicBool::new(false),
        )
        .unwrap();
        let files = parse_file_diff(&diff.patch);
        assert_eq!(files[0].path().as_str(), "tracked.txt");
        assert_eq!(files[0].additions(), 1);
    }

    #[test]
    fn file_diff_rejects_paths_outside_the_repository() {
        let _locale = crate::test_support::chinese();
        let Some(repo) = TestRepository::new() else {
            return;
        };
        let error = load_file_diff(
            &repo.path,
            &changed_file("../outside.txt", '?', '?'),
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(format!("{error:#}").contains("仓库范围"));
    }

    #[test]
    fn review_evidence_rechecks_exact_file_scope_after_staging_edits_and_commit() {
        let _locale = crate::test_support::chinese();
        let repo = TestRepository::new().expect("Git required for evidence regression");
        let cancel = AtomicBool::new(false);
        repo.stage("old\n");
        repo.run(&["commit", "-qm", "seed"]);
        repo.stage("staged\n");
        let staged =
            review_file_diff(&repo.path, "tracked.txt", FileDiffScope::Staged, &cancel).unwrap();
        std::fs::write(repo.path.join("tracked.txt"), "disk\n").unwrap();
        let before = read_repository_bytes(&repo.path);
        assert_eq!(
            review_file_diff(&repo.path, "tracked.txt", FileDiffScope::Staged, &cancel).unwrap(),
            staged
        );
        let all = review_file_diff(&repo.path, "tracked.txt", FileDiffScope::All, &cancel).unwrap();
        assert!(all.patch.contains("+disk"));
        assert_ne!(all.patch, staged.patch);
        assert_eq!(read_repository_bytes(&repo.path), before);
        std::fs::write(repo.path.join("new[1].txt"), "untracked\n").unwrap();
        let untracked =
            review_file_diff(&repo.path, "new[1].txt", FileDiffScope::All, &cancel).unwrap();
        assert!(untracked.patch.contains("+untracked"));
        repo.run(&["--literal-pathspecs", "add", "--", "new[1].txt"]);
        std::fs::write(repo.path.join("new[1].txt"), "new disk version\n").unwrap();
        assert!(
            review_file_diff(&repo.path, "new[1].txt", FileDiffScope::All, &cancel)
                .unwrap()
                .patch
                .contains("+new disk version")
        );
        repo.run(&["add", "--all"]);
        repo.run(&["commit", "-qm", "apply"]);
        assert!(
            review_file_diff(&repo.path, "tracked.txt", FileDiffScope::All, &cancel)
                .unwrap()
                .patch
                .is_empty()
        );
        repo.run(&["mv", "new[1].txt", "renamed.txt"]);
        let renamed = changed_file("renamed.txt", 'R', ' ');
        let renamed = ChangedFile {
            original: Some("new[1].txt".into()),
            ..renamed
        };
        let expected =
            load_file_diff_scoped(&repo.path, &renamed, FileDiffScope::Staged, &cancel).unwrap();
        assert_eq!(
            review_file_diff(&repo.path, "renamed.txt", FileDiffScope::Staged, &cancel).unwrap(),
            expected
        );
        std::fs::remove_file(repo.path.join("tracked.txt")).unwrap();
        assert!(
            review_file_diff(&repo.path, "tracked.txt", FileDiffScope::All, &cancel)
                .unwrap()
                .patch
                .contains("-disk")
        );
        assert!(
            review_file_diff(
                &repo.path,
                "tracked.txt",
                FileDiffScope::All,
                &AtomicBool::new(true)
            )
            .is_err()
        );
    }
}
