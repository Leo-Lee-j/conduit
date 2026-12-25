//! Bounded, read-only observations of Git inputs and on-disk worktree bytes.
//! This is not an atomic filesystem snapshot or a record of what a process read.
use super::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, io::Read, path::Component};

const MAX_FILES: usize = 10_000;
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
const MAX_LIST_BYTES: usize = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub root: PathBuf,
    pub head: String,
    pub fingerprint: String,
    pub files: usize,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unavailable {
    Busy,
    Git,
    OutsideWorkspace,
    Limit,
    Unsupported,
    Io,
    Changed,
}

impl Unavailable {
    pub fn label(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::Busy => "review.snapshot_busy",
            Self::Git => "review.snapshot_git",
            Self::OutsideWorkspace => "review.snapshot_outside",
            Self::Limit => "review.snapshot_limit",
            Self::Unsupported => "review.snapshot_unsupported",
            Self::Io => "review.snapshot_io",
            Self::Changed => "review.snapshot_unstable",
        })
    }
}

/// Resolve only the recorded launch cwd, never silently substitute the workspace.
pub fn read(workspace: &Path, cwd: &Path) -> Result<Snapshot, Unavailable> {
    capture_inner(workspace, cwd, None)
}

/// Owned bytes from the same scan that produced the fingerprint. Callers must
/// materialize these bytes, never re-read the mutable source after capture.
type CapturedFiles = Vec<(String, Option<Vec<u8>>)>;

pub(crate) struct Frozen {
    pub snapshot: Snapshot,
    pub files: CapturedFiles,
}

pub(crate) fn freeze(workspace: &Path, cwd: &Path) -> Result<Frozen, Unavailable> {
    let mut files = Vec::new();
    let snapshot = capture_inner(workspace, cwd, Some(&mut files))?;
    Ok(Frozen { snapshot, files })
}

fn capture_inner(
    workspace: &Path,
    cwd: &Path,
    files: Option<&mut CapturedFiles>,
) -> Result<Snapshot, Unavailable> {
    let started = Instant::now();
    if !cwd.is_absolute() {
        return Err(Unavailable::OutsideWorkspace);
    }
    let root = workspace.canonicalize().map_err(|_| Unavailable::Io)?;
    let cwd = cwd.canonicalize().map_err(|_| Unavailable::Io)?;
    if !cwd.starts_with(&root) || !cwd.is_dir() || root.as_os_str().len() > 2048 {
        return Err(Unavailable::OutsideWorkspace);
    }
    let git = resolve_git().ok_or(Unavailable::Git)?;
    let git_root = command(&git, &cwd, &["rev-parse", "--show-toplevel"], started)?;
    let git_root = std::str::from_utf8(&git_root).map_err(|_| Unavailable::Unsupported)?;
    if Path::new(git_root.trim())
        .canonicalize()
        .map_err(|_| Unavailable::Io)?
        != root
    {
        return Err(Unavailable::OutsideWorkspace);
    }
    // Two complete reads detect ordinary concurrent edits. Equal reads still do
    // not freeze the tree, rule out edit/revert races, or certify execution inputs.
    let first = scan(&git, &root, started, files)?;
    let second = scan(&git, &root, started, None)?;
    if first != second {
        return Err(Unavailable::Changed);
    }
    Ok(second)
}

fn command(
    git: &Path,
    root: &Path,
    args: &[&str],
    started: Instant,
) -> Result<Vec<u8>, Unavailable> {
    let remaining = TIMEOUT
        .checked_sub(started.elapsed())
        .ok_or(Unavailable::Limit)?;
    let output = run_git_bounded(
        git,
        root,
        args,
        &AtomicBool::new(false),
        MAX_LIST_BYTES,
        remaining,
        true,
    )
    .map_err(|_| Unavailable::Git)?;
    if output.truncated {
        return Err(Unavailable::Limit);
    }
    Ok(output.bytes)
}

fn field(hash: &mut Sha256, bytes: &[u8]) {
    hash.update((bytes.len() as u64).to_le_bytes());
    hash.update(bytes);
}

fn scan(
    git: &Path,
    root: &Path,
    started: Instant,
    mut files: Option<&mut CapturedFiles>,
) -> Result<Snapshot, Unavailable> {
    let head = command(git, root, &["rev-parse", "--verify", "HEAD"], started)?;
    let head = std::str::from_utf8(&head)
        .map_err(|_| Unavailable::Unsupported)?
        .trim()
        .to_owned();
    if !matches!(head.len(), 40 | 64) || !head.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Unavailable::Git);
    }
    let index = command(git, root, &["ls-files", "--stage", "-z"], started)?;
    // Gitlinks and symlinks need separate coverage, including symlink entries
    // materialized as ordinary files with core.symlinks=false on Windows.
    if index
        .split(|b| *b == 0)
        .any(|entry| entry.starts_with(b"160000 ") || entry.starts_with(b"120000 "))
    {
        return Err(Unavailable::Unsupported);
    }
    let list = command(
        git,
        root,
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
        started,
    )?;
    let names = std::str::from_utf8(&list).map_err(|_| Unavailable::Unsupported)?;
    let names: BTreeSet<_> = names.split('\0').filter(|s| !s.is_empty()).collect();
    if names.len() > MAX_FILES {
        return Err(Unavailable::Limit);
    }
    let mut hash = Sha256::new();
    field(&mut hash, b"conduit-git-observation-v1");
    field(&mut hash, head.as_bytes());
    field(&mut hash, &index);
    let mut bytes = 0;
    for name in &names {
        if started.elapsed() >= TIMEOUT {
            return Err(Unavailable::Limit);
        }
        let relative = Path::new(name);
        if relative
            .components()
            .any(|p| !matches!(p, Component::Normal(_)))
            || relative.components().any(|p| {
                p.as_os_str()
                    .to_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(".git"))
            })
            || name.contains([':', '\\'])
        {
            return Err(Unavailable::Unsupported);
        }
        field(&mut hash, name.as_bytes());
        let path = root.join(relative);
        // Check every component before opening: symlinks/junctions can leave the
        // root, and following one would read files outside the declared scope.
        let mut current = root.to_owned();
        let mut missing = false;
        for component in relative.components() {
            current.push(component);
            match std::fs::symlink_metadata(&current) {
                Ok(metadata) if reparse(&metadata) => return Err(Unavailable::Unsupported),
                Ok(_) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing = true;
                    break;
                }
                Err(_) => return Err(Unavailable::Io),
            }
        }
        if missing {
            field(&mut hash, b"missing");
            if let Some(files) = &mut files {
                files.push(((*name).to_owned(), None));
            }
            continue;
        }
        let metadata = std::fs::symlink_metadata(&path).map_err(|_| Unavailable::Io)?;
        if !metadata.is_file() || reparse(&metadata) {
            return Err(Unavailable::Unsupported);
        }
        if metadata.len() > MAX_FILE_BYTES || bytes + metadata.len() > MAX_TOTAL_BYTES {
            return Err(Unavailable::Limit);
        }
        let canonical = path.canonicalize().map_err(|_| Unavailable::Io)?;
        if !canonical.starts_with(root) {
            return Err(Unavailable::OutsideWorkspace);
        }
        let mut content = Vec::new();
        std::fs::File::open(&canonical)
            .map_err(|_| Unavailable::Io)?
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut content)
            .map_err(|_| Unavailable::Io)?;
        bytes += content.len() as u64;
        if content.len() as u64 > MAX_FILE_BYTES || bytes > MAX_TOTAL_BYTES {
            return Err(Unavailable::Limit);
        }
        let after = std::fs::metadata(&path).map_err(|_| Unavailable::Io)?;
        if metadata.len() != content.len() as u64
            || metadata.len() != after.len()
            || metadata.modified().ok() != after.modified().ok()
        {
            return Err(Unavailable::Changed);
        }
        field(&mut hash, b"file");
        field(&mut hash, &content);
        if let Some(files) = &mut files {
            files.push(((*name).to_owned(), Some(content)));
        }
    }
    if started.elapsed() >= TIMEOUT {
        return Err(Unavailable::Limit);
    }
    Ok(Snapshot {
        root: root.to_owned(),
        head,
        fingerprint: format!("{:x}", hash.finalize()),
        files: names.len(),
        bytes,
    })
}

fn reparse(metadata: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}
