use super::paths::{contained, directory, io_error, metadata, open_directory, open_file, relative};
use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

const MANIFEST_LIMIT: u64 = 16 * 1024 * 1024;
static CAPTURE_ID: AtomicU64 = AtomicU64::new(0);

/// Import a bounded, verified copy without changing the original or making it
/// read-only. Publication is atomic and never replaces an earlier import.
pub(super) fn import_artwork(
    root: &Path,
    entries: &[PathBuf],
    destination: &Path,
) -> DesignResult<PathBuf> {
    let source = directory(root, false)?;
    if destination.starts_with(root) || root.starts_with(destination) {
        return Err("Import destination and source must be disjoint.".into());
    }
    let destination = directory(destination, true)?;
    if destination.path.starts_with(&source.path) || source.path.starts_with(&destination.path) {
        return Err("Import destination and source must be disjoint.".into());
    }
    let id = format!(
        "import-{:x}-{:x}-{:x}",
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_nanos(),
        std::process::id(),
        CAPTURE_ID.fetch_add(1, Ordering::Relaxed)
    );
    let final_path = destination.path.join(&id);
    let stage_path = destination.path.join(format!(".{id}"));
    fs::create_dir(&stage_path)
        .map_err(|e| io_error("Cannot stage imported artwork", &stage_path, e))?;
    let mut stage = Stage {
        root: stage_path.clone(),
        files: vec![],
        directories: vec![],
        published: false,
    };
    let guard = open_directory(&stage_path)?;
    let first = scan(
        &source.path,
        CaptureLimits::default(),
        true,
        Some((&stage_path, &mut stage)),
    )?;
    for entry in entries {
        require_scanned_entry(&first.files, &relative(entry)?)?;
    }
    let second = scan(&source.path, CaptureLimits::default(), true, None)?;
    if first.files != second.files {
        return Err("Artwork changed during import; retry after editing finishes.".into());
    }
    drop(guard);
    publish(&stage_path, &final_path)?;
    stage.published = true;
    Ok(final_path)
}

#[cfg(test)]
pub fn capture_revision(
    root: &Path,
    entry: &Path,
    destination: &Path,
    task: &crate::workflow::WorkItem,
) -> DesignResult<DesignRevision> {
    capture_revision_with_limits(root, entry, destination, task, CaptureLimits::default())
}

/// Blocking, bounded filesystem operation suitable for a background worker.
/// destination is a private snapshot library outside the selected artwork tree.
/// Files and a manifest are flushed in a sibling staging directory, then renamed
/// together. Nothing in DesignState is changed, including on any failure.
#[cfg(test)]
pub fn capture_revision_with_limits(
    root: &Path,
    entry: &Path,
    destination: &Path,
    task: &crate::workflow::WorkItem,
    limits: CaptureLimits,
) -> DesignResult<DesignRevision> {
    capture_inner(
        root,
        entry,
        destination,
        task,
        limits,
        Some(ProjectType::default()),
        || {},
    )
}

pub(crate) fn capture_project_revision(
    project: &DesignProject,
    root: &Path,
    entry: &Path,
    destination: &Path,
    task: &crate::workflow::WorkItem,
) -> DesignResult<DesignRevision> {
    project.ensure_supported()?;
    if project.task_id != task.id || project.workspace != task.workspace {
        return Err("Design project and capture task do not match.".into());
    }
    capture_inner(
        root,
        entry,
        destination,
        task,
        CaptureLimits::default(),
        Some(project.project_type.clone()),
        || {},
    )
}

fn capture_inner(
    root: &Path,
    entry: &Path,
    destination: &Path,
    task: &crate::workflow::WorkItem,
    limits: CaptureLimits,
    project_type: Option<ProjectType>,
    after_copy: impl FnOnce(),
) -> DesignResult<DesignRevision> {
    if let Some(project_type) = &project_type {
        project_type.handler()?;
    }
    validate_task(task)?;
    validate_limits(limits)?;
    let entry = relative(entry)?;
    let source = directory(root, false)?;
    // Check the lexical path before creating destination directories in the source.
    if destination.starts_with(root) || root.starts_with(destination) {
        return Err("Snapshot destination and artwork directory must be disjoint.".into());
    }
    let destination = directory(destination, true)?;
    if destination.path.starts_with(&source.path) || source.path.starts_with(&destination.path) {
        return Err("Snapshot destination and artwork directory must be disjoint.".into());
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    let id = format!(
        "r-{:x}-{:x}-{:x}",
        now.as_nanos(),
        std::process::id(),
        CAPTURE_ID.fetch_add(1, Ordering::Relaxed)
    );
    let final_path = destination.path.join(&id);
    let stage_path = destination.path.join(format!(".capture-{id}"));
    fs::create_dir(&stage_path)
        .map_err(|e| io_error("Cannot create snapshot staging directory", &stage_path, e))?;
    let mut stage = Stage {
        root: stage_path,
        files: Vec::new(),
        directories: Vec::new(),
        published: false,
    };
    let content = stage.root.join("files");
    stage.make_directory(&content)?;
    let stage_guard = open_directory(&stage.root)?;

    let first = scan(&source.path, limits, true, Some((&content, &mut stage)))?;
    require_scanned_entry(&first.files, &entry)?;
    after_copy();
    // Keep first-pass files/directories locked on Windows until publication.
    // A second complete traversal detects additions/removals/content changes.
    let second = scan(&source.path, limits, true, None)?;
    if first.files != second.files {
        return Err("Artwork changed during capture; retry after editing finishes.".into());
    }
    let mut revision = DesignRevision {
        id,
        task_id: task.id,
        workspace: task.workspace.clone(),
        source_root: source.path.clone(),
        snapshot_root: final_path.clone(),
        entry,
        created_at: now.as_secs(),
        sha256: String::new(),
        files: first.files.clone(),
        requirements: task.into(),
        limits,
        format_version: if project_type.is_some() { 2 } else { 1 },
        project_type,
        publication: None,
    };
    revision.sha256 = revision_hash(&revision)?;
    validate_revision(&revision)?;
    let manifest = serde_json::to_vec_pretty(&revision).map_err(|e| e.to_string())?;
    if manifest.len() as u64 > MANIFEST_LIMIT {
        return Err("Design manifest is too large.".into());
    }
    stage.write_file(&stage.root.join("manifest.json"), &manifest)?;
    for path in &stage.files {
        let mut permissions = fs::metadata(path)
            .map_err(|e| io_error("Cannot seal snapshot", path, e))?
            .permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)
            .map_err(|e| io_error("Cannot seal snapshot", path, e))?;
    }
    #[cfg(unix)]
    stage_guard
        .sync_all()
        .map_err(|e| io_error("Cannot flush snapshot directory", &stage.root, e))?;
    drop(stage_guard);
    publish(&stage.root, &final_path)?;
    stage.published = true;
    revision.publication = Some(publication_seal(&revision)?);
    Ok(revision)
}

/// Reload from the self-contained manifest and verify every byte. Works even if
/// the source tree was deleted. Restored libraries may be moved to a new location.
pub fn load_revision(snapshot_root: &Path) -> DesignResult<DesignRevision> {
    let root = directory(snapshot_root, false)?;
    let path = root.path.join("manifest.json");
    let mut file = open_file(&path)?;
    let mut bytes = Vec::new();
    // Retain the manifest's Windows read lock until all content is verified.
    (&mut file)
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| io_error("Cannot read design manifest", &path, e))?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err("Design manifest exceeds the size limit.".into());
    }
    let mut revision: DesignRevision =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid design manifest: {e}"))?;
    revision.snapshot_root = root.path.clone();
    validate_revision(&revision)?;
    revision.project_type()?.handler()?;
    let content = root.path.join("files");
    let content_guard = directory(&content, false)?;
    let captured = scan(&content_guard.path, revision.limits, false, None)?;
    if captured.files != revision.files {
        return Err("Snapshot files are missing, modified or unexpected.".into());
    }
    revision.publication = Some(publication_seal(&revision)?);
    Ok(revision)
}

pub fn verify_revision(revision: &DesignRevision) -> DesignResult<()> {
    validate_revision(revision)?;
    revision.project_type()?.handler()?;
    let loaded = load_revision(&revision.snapshot_root)?;
    let mut expected = revision.clone();
    expected.snapshot_root = directory(&revision.snapshot_root, false)?.path;
    if loaded != expected {
        return Err("Stored design revision differs from its published manifest.".into());
    }
    Ok(())
}

/// Blocking comparison against the current artwork and task. Only the supplied root is scanned.
pub(crate) fn working_copy_diff(
    revision: &DesignRevision,
    source_root: &Path,
    entry: &Path,
    requirements: &RequirementSnapshot,
) -> DesignResult<revision_diff::RevisionDiff> {
    validate_revision(revision)?;
    validate_requirements(requirements)?;
    let entry = relative(entry)?;
    let files = source_files(source_root, revision.limits)?;
    // A deleted baseline entry is a file removal that this review must still report.
    if entry != revision.entry {
        require_scanned_entry(&files, &entry)?;
    }
    Ok(revision_diff::RevisionDiff::against(
        revision,
        &files,
        &entry,
        requirements,
    ))
}

fn require_scanned_entry(files: &[SnapshotFile], entry: &Path) -> DesignResult<()> {
    files
        .binary_search_by(|file| file.path.as_path().cmp(entry))
        .map(|_| ())
        .map_err(|_| {
            "Design entry must be a captured ordinary file, outside ignored directories.".into()
        })
}

pub(super) fn source_files(root: &Path, limits: CaptureLimits) -> DesignResult<Vec<SnapshotFile>> {
    let source = directory(root, false)?;
    Ok(scan(&source.path, limits, true, None)?.files)
}

struct Scan {
    files: Vec<SnapshotFile>,
    // Bounded by max_files + max_entries. Locks prevent source mutation on Windows.
    _locks: Vec<File>,
}

fn scan(
    root: &Path,
    limits: CaptureLimits,
    skip_ignored: bool,
    mut output: Option<(&Path, &mut Stage)>,
) -> DesignResult<Scan> {
    let mut result = Scan {
        files: Vec::new(),
        _locks: Vec::new(),
    };
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    let mut entries = 0usize;
    let mut total = 0u64;
    let mut names = HashSet::new();
    while let Some((directory, depth)) = pending.pop() {
        if depth > limits.max_depth {
            return Err("Artwork exceeds directory depth limit.".into());
        }
        let lock = open_directory(&directory)?;
        contained(root, &directory)?;
        result._locks.push(lock);
        let children = fs::read_dir(&directory)
            .map_err(|e| io_error("Cannot enumerate artwork", &directory, e))?;
        for child in children {
            let child =
                child.map_err(|e| io_error("Cannot enumerate artwork entry", &directory, e))?;
            entries += 1;
            if entries > limits.max_entries {
                return Err("Artwork exceeds traversal entry limit.".into());
            }
            // Ignored paths are never opened or descended, even when they are links.
            if skip_ignored && paths::ignored(&child.file_name()) {
                continue;
            }
            let path = child.path();
            let relative_path = relative(
                path.strip_prefix(root)
                    .map_err(|_| "Artwork escaped its root.")?,
            )?;
            if !names.insert(relative_path.to_string_lossy().to_lowercase()) {
                return Err("Artwork contains case-colliding paths.".into());
            }
            let info = metadata(&path)?;
            contained(root, &path)?;
            if info.is_dir() {
                pending.push((path, depth + 1));
                continue;
            }
            if !info.is_file() {
                return Err("Artwork contains a non-regular file.".into());
            }
            if result.files.len() >= limits.max_files {
                return Err("Artwork exceeds file count limit.".into());
            }
            let mut file = open_file(&path)?;
            let initial = file
                .metadata()
                .map_err(|e| io_error("Cannot inspect artwork", &path, e))?;
            if initial.len() > limits.max_file_bytes
                || initial.len() > limits.max_total_bytes.saturating_sub(total)
            {
                return Err("Artwork exceeds per-file or total byte limit.".into());
            }
            let mut writer = if let Some((content, stage)) = output.as_mut() {
                let target = content.join(&relative_path);
                stage.make_parents(content, &relative_path)?;
                Some(stage.create_file(&target)?)
            } else {
                None
            };
            let mut hash = Sha256::new();
            let mut bytes = 0u64;
            let mut buffer = [0u8; 64 * 1024];
            loop {
                let count = file
                    .read(&mut buffer)
                    .map_err(|e| io_error("Cannot read artwork", &path, e))?;
                if count == 0 {
                    break;
                }
                bytes += count as u64;
                if bytes > limits.max_file_bytes
                    || bytes > limits.max_total_bytes.saturating_sub(total)
                {
                    return Err("Artwork grew beyond its byte limit during capture.".into());
                }
                hash.update(&buffer[..count]);
                if let Some(writer) = writer.as_mut() {
                    writer
                        .write_all(&buffer[..count])
                        .map_err(|e| io_error("Cannot write snapshot", &path, e))?;
                }
            }
            let final_info = file
                .metadata()
                .map_err(|e| io_error("Cannot inspect artwork", &path, e))?;
            if bytes != initial.len()
                || initial.len() != final_info.len()
                || initial.modified().ok() != final_info.modified().ok()
            {
                return Err("Artwork changed while a file was being captured.".into());
            }
            if let Some(writer) = writer {
                writer
                    .sync_all()
                    .map_err(|e| io_error("Cannot flush snapshot file", &path, e))?;
            }
            total += bytes;
            result.files.push(SnapshotFile {
                path: relative_path,
                bytes,
                sha256: format!("{:x}", hash.finalize()),
            });
            result._locks.push(file);
        }
    }
    result.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(result)
}

pub(super) fn validate_task(task: &crate::workflow::WorkItem) -> DesignResult<()> {
    if task.id == 0 || task.id == u64::MAX || !task.workspace.is_absolute() {
        return Err("Save the task with an absolute workspace before creating a design.".into());
    }
    validate_requirements(&task.into())
}

fn validate_requirements(requirements: &RequirementSnapshot) -> DesignResult<()> {
    if requirements.title.trim().is_empty()
        || requirements.title.len() > 256
        || requirements.goal.len() > 32 * 1024
        || requirements.criteria.len() > 50
        || requirements.criteria.iter().any(|c| c.text.len() > 1024)
    {
        return Err("Design requirements exceed task data limits.".into());
    }
    Ok(())
}

fn validate_limits(limits: CaptureLimits) -> DesignResult<()> {
    if limits.max_files == 0
        || limits.max_files > 10_000
        || limits.max_entries == 0
        || limits.max_entries > 50_000
        || limits.max_depth == 0
        || limits.max_depth > 64
        || limits.max_file_bytes == 0
        || limits.max_file_bytes > 256 * 1024 * 1024
        || limits.max_total_bytes == 0
        || limits.max_total_bytes > 1024 * 1024 * 1024
    {
        return Err("Invalid or excessive design capture limits.".into());
    }
    Ok(())
}

pub(super) fn validate_revision(revision: &DesignRevision) -> DesignResult<()> {
    revision.project_type()?;
    if revision.id.is_empty()
        || revision.id.len() > 128
        || !revision
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || revision.task_id == 0
        || revision.task_id == u64::MAX
        || !revision.workspace.is_absolute()
        || !revision.source_root.is_absolute()
        || !revision.snapshot_root.is_absolute()
    {
        return Err("Invalid design revision identity or format.".into());
    }
    validate_requirements(&revision.requirements)?;
    validate_limits(revision.limits)?;
    let entry = relative(&revision.entry)?;
    if entry != revision.entry {
        return Err("Design entry is not normalized.".into());
    }
    if revision.files.is_empty() || revision.files.len() > revision.limits.max_files {
        return Err("Invalid revision file count.".into());
    }
    let mut total = 0u64;
    let mut previous: Option<&Path> = None;
    let mut names = HashSet::new();
    for file in &revision.files {
        if relative(&file.path)? != file.path
            || previous.is_some_and(|p| p >= file.path.as_path())
            || !names.insert(file.path.to_string_lossy().to_lowercase())
            || file.bytes > revision.limits.max_file_bytes
            || file.sha256.len() != 64
            || !file
                .sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        {
            return Err("Invalid revision file manifest.".into());
        }
        total = total
            .checked_add(file.bytes)
            .ok_or("Design byte count overflow.")?;
        previous = Some(&file.path);
    }
    if total > revision.limits.max_total_bytes
        || !revision.files.iter().any(|file| file.path == entry)
    {
        return Err("Revision exceeds its byte limit or has no captured entry.".into());
    }
    if revision.sha256 != revision_hash(revision)? {
        return Err("Design revision metadata hash mismatch.".into());
    }
    Ok(())
}

pub(super) fn revision_hash(revision: &DesignRevision) -> DesignResult<String> {
    // snapshot_root is excluded so an immutable snapshot library can be restored
    // from backup at a different location without changing content identity.
    let encoded = if revision.format_version == 1 {
        serde_json::to_vec(&(
            "conduit-design-v1",
            &revision.id,
            revision.task_id,
            &revision.workspace,
            &revision.source_root,
            &revision.entry,
            revision.created_at,
            &revision.files,
            &revision.requirements,
            revision.limits,
            revision.format_version,
        ))
    } else {
        serde_json::to_vec(&(
            "conduit-design-v2",
            &revision.id,
            revision.task_id,
            &revision.workspace,
            &revision.source_root,
            &revision.entry,
            revision.created_at,
            &revision.files,
            &revision.requirements,
            revision.limits,
            revision.format_version,
            &revision.project_type,
        ))
    }
    .map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}

pub(super) fn publication_seal(revision: &DesignRevision) -> DesignResult<String> {
    let encoded = serde_json::to_vec(revision).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}

struct Stage {
    root: PathBuf,
    files: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    published: bool,
}

impl Stage {
    fn make_directory(&mut self, path: &Path) -> DesignResult<()> {
        fs::create_dir(path).map_err(|e| io_error("Cannot create snapshot directory", path, e))?;
        self.directories.push(path.into());
        Ok(())
    }

    fn make_parents(&mut self, root: &Path, path: &Path) -> DesignResult<()> {
        let mut current = root.to_path_buf();
        for component in path.parent().into_iter().flat_map(Path::components) {
            current.push(component);
            match fs::symlink_metadata(&current) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    self.make_directory(&current)?
                }
                Ok(info) if info.is_dir() => {
                    metadata(&current)?;
                }
                Ok(_) => return Err("Snapshot path collision.".into()),
                Err(e) => return Err(io_error("Cannot inspect snapshot directory", &current, e)),
            }
        }
        Ok(())
    }

    fn create_file(&mut self, path: &Path) -> DesignResult<File> {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| io_error("Cannot create snapshot file", path, e))?;
        self.files.push(path.into());
        Ok(file)
    }

    fn write_file(&mut self, path: &Path, bytes: &[u8]) -> DesignResult<()> {
        let mut file = self.create_file(path)?;
        file.write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|e| io_error("Cannot write snapshot manifest", path, e))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if self.published {
            return;
        }
        // Delete only paths created by this attempt. Never recursively walk an
        // arbitrary destination or delete another revision after a collision.
        for path in self.files.iter().rev() {
            if let Ok(info) = metadata(path) {
                let mut permissions = info.permissions();
                #[cfg(windows)]
                // Windows clears FILE_ATTRIBUTE_READONLY; it has no Unix mode bits.
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    permissions.set_mode(permissions.mode() | 0o200);
                }
                let _ = fs::set_permissions(path, permissions);
                let _ = fs::remove_file(path);
            }
        }
        for path in self.directories.iter().rev() {
            let _ = fs::remove_dir(path);
        }
        let _ = fs::remove_dir(&self.root);
    }
}

#[cfg(windows)]
pub(super) fn publish(stage: &Path, destination: &Path) -> DesignResult<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let old: Vec<u16> = stage.as_os_str().encode_wide().chain(Some(0)).collect();
    let new: Vec<u16> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // No REPLACE_EXISTING or COPY_ALLOWED: only an atomic same-volume rename.
    if unsafe { MoveFileExW(old.as_ptr(), new.as_ptr(), 0x8) } == 0 {
        return Err(io_error(
            "Cannot publish immutable design revision",
            destination,
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn publish(stage: &Path, destination: &Path) -> DesignResult<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    unsafe extern "C" {
        fn renameat2(
            olddirfd: i32,
            oldpath: *const std::ffi::c_char,
            newdirfd: i32,
            newpath: *const std::ffi::c_char,
            flags: u32,
        ) -> i32;
    }
    let old = CString::new(stage.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let new = CString::new(destination.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    if unsafe { renameat2(-100, old.as_ptr(), -100, new.as_ptr(), 1) } != 0 {
        return Err(io_error(
            "Cannot publish immutable design revision",
            destination,
            std::io::Error::last_os_error(),
        ));
    }
    Ok(())
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn publish(_stage: &Path, _destination: &Path) -> DesignResult<()> {
    Err("Atomic non-replacing design publication is not supported on this platform yet.".into())
}

#[cfg(test)]
pub(super) fn capture_legacy_revision(
    root: &Path,
    entry: &Path,
    destination: &Path,
    task: &crate::workflow::WorkItem,
) -> DesignResult<DesignRevision> {
    capture_inner(
        root,
        entry,
        destination,
        task,
        CaptureLimits::default(),
        None,
        || {},
    )
}

#[cfg(test)]
pub(super) fn capture_with_hook(
    root: &Path,
    entry: &Path,
    destination: &Path,
    task: &crate::workflow::WorkItem,
    hook: impl FnOnce(),
) -> DesignResult<DesignRevision> {
    capture_inner(
        root,
        entry,
        destination,
        task,
        CaptureLimits::default(),
        Some(ProjectType::default()),
        hook,
    )
}
