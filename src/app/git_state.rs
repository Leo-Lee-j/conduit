//! Git view and operation state have one owner and explicit dependencies.
use super::state::{CommitDraft, CommitGeneration, GitOperation};
use crate::git::{self, BranchProbe, GitProbe};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Instant,
};

pub(super) struct GitUi {
    pub(super) conflict_browsers:
        HashMap<PathBuf, gpui_kit::Entity<super::git_conflicts::ConflictBrowser>>,
    pub(super) announced_conflicts: HashMap<PathBuf, Vec<String>>,
    pub(super) probe: Option<GitProbe>,
    pub(super) auto_stage_after_refresh: bool,
    pub(super) snapshot: Option<git::Snapshot>,
    pub(super) error: Option<String>,
    pub(super) workspace: Option<PathBuf>,
    pub(super) branch_probe: Option<BranchProbe>,
    pub(super) repository: Option<git::Repository>,
    pub(super) last_branch_check: Instant,
    pub(super) incoming_fetch: Option<IncomingFetch>,
    pub(super) background_resume_at: HashMap<PathBuf, Instant>,
    pub(super) drafts: HashMap<PathBuf, CommitDraft>,
    pub(super) generation: Option<CommitGeneration>,
    pub(super) generation_icon: super::glyph_swap::GlyphSwap<bool>,
    pub(super) operation: Option<GitOperation>,
    pub(super) task_worktree: Option<crate::workflow::WorkItem>,
    pub(super) task_cleanup: Option<PathBuf>,
    pub(super) local_tags: HashMap<PathBuf, Vec<String>>,
    pub(super) remote_tags_checked: HashSet<PathBuf>,
    pub(super) remote_tags_probe: Option<git::RemoteTagsProbe>,
    pub(super) remote_tags: HashMap<PathBuf, git::RemoteTags>,
    pub(super) pending_tag_retry: HashMap<PathBuf, git::TagRetry>,
    pub(super) collapsed_groups: HashSet<GitChangeGroupKey>,
    pub(super) group_icons: RefCell<HashMap<GitChangeGroupKey, super::glyph_swap::GlyphSwap<bool>>>,
    pub(super) group_by_status: bool,
    pub(super) selected_files: HashMap<PathBuf, HashSet<String>>,
    /// Row selection for file operations, independent of commit checkboxes.
    pub(super) highlighted_files: HashMap<PathBuf, HashSet<String>>,
    pub(super) stash_active: bool,
    pub(super) stash_probe: Option<git::StashProbe>,
    pub(super) stashes: Option<Vec<git::StashEntry>>,
    pub(super) stash_error: Option<String>,
}
impl Default for GitUi {
    fn default() -> Self {
        Self {
            conflict_browsers: HashMap::new(),
            announced_conflicts: HashMap::new(),
            probe: None,
            auto_stage_after_refresh: false,
            snapshot: None,
            error: None,
            workspace: None,
            branch_probe: None,
            repository: None,
            last_branch_check: Instant::now(),
            incoming_fetch: None,
            background_resume_at: HashMap::new(),
            drafts: HashMap::new(),
            generation: None,
            generation_icon: Default::default(),
            operation: None,
            task_worktree: None,
            task_cleanup: None,
            local_tags: HashMap::new(),
            remote_tags_checked: HashSet::new(),
            remote_tags_probe: None,
            remote_tags: HashMap::new(),
            pending_tag_retry: HashMap::new(),
            collapsed_groups: HashSet::from([(GitChangeGroup::Untracked, None)]),
            group_icons: RefCell::default(),
            group_by_status: false,
            selected_files: HashMap::new(),
            highlighted_files: HashMap::new(),
            stash_active: false,
            stash_probe: None,
            stashes: None,
            stash_error: None,
        }
    }
}

pub(super) struct IncomingFetch {
    pub(super) workspace: PathBuf,
    pub(super) target: git::IncomingFetchTarget,
    pub(super) attempted_at: Instant,
    pub(super) last_success: Option<chrono::DateTime<chrono::Local>>,
    pub(super) failed: bool,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum GitChangeGroup {
    Conflicts,
    Unstaged,
    Staged,
    Untracked,
}

pub(super) type GitChangeGroupKey = (GitChangeGroup, Option<git::ChangeKind>);

impl GitChangeGroup {
    pub(super) const ALL: [Self; 4] = [
        Self::Conflicts,
        Self::Unstaged,
        Self::Staged,
        Self::Untracked,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Conflicts => conduit::i18n::text_static("git_conflicts.title"),
            Self::Unstaged => conduit::i18n::text_static("git.unstaged"),
            Self::Staged => conduit::i18n::text_static("git_ui.staged"),
            Self::Untracked => "Unversioned Files",
        }
    }

    pub(super) fn contains(self, file: &git::ChangedFile) -> bool {
        if file.conflicted() {
            return self == Self::Conflicts;
        }
        match self {
            Self::Conflicts => false,
            Self::Unstaged => file.unstaged(),
            Self::Staged => file.staged(),
            Self::Untracked => file.untracked(),
        }
    }

    pub(super) fn change_kind(self, file: &git::ChangedFile) -> git::ChangeKind {
        match self {
            Self::Staged => git::ChangeKind::from_code(file.index),
            Self::Unstaged => git::ChangeKind::from_code(file.worktree),
            _ => file.kind(),
        }
    }
}
