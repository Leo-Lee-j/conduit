//! Application-owned working directories. The registered workspace remains the
//! logical owner; it is never an implicit output directory for a Design turn.
use super::{DesignProject, DesignResult, artboards::BoardSource, board_manifest, capture, paths};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Storage {
    pub workspace_id: String,
}

impl Storage {
    pub(super) fn validate(&self) -> DesignResult<()> {
        if self.workspace_id.len() != 64
            || !self.workspace_id.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("Invalid design workspace storage ID.".into());
        }
        Ok(())
    }
}

impl DesignProject {
    pub(crate) fn working_directory(&self, data: &Path) -> DesignResult<PathBuf> {
        let storage = self
            .storage
            .as_ref()
            .ok_or("Design working directory has not been prepared.")?;
        storage.validate()?;
        if self.id == 0 || self.id == u64::MAX || !data.is_absolute() {
            return Err("Invalid design storage location.".into());
        }
        Ok(data
            .join("design")
            .join(&storage.workspace_id)
            .join(format!("project-{}", self.id))
            .join("working"))
    }

    pub(crate) fn revisions_directory(&self, data: &Path) -> DesignResult<PathBuf> {
        Ok(self
            .working_directory(data)?
            .parent()
            .unwrap()
            .join("revisions"))
    }
}

/// A path-derived ID is persisted once so a later workspace relocation can
/// retain its namespace. Full normalized paths distinguish same-named folders.
pub(crate) fn assign(project: &mut DesignProject) {
    if project.storage.is_none() {
        let path = crate::workspace_files::display_path(&project.workspace);
        #[cfg(windows)]
        let path = path.replace('\\', "/").to_lowercase();
        project.storage = Some(Storage {
            workspace_id: format!("{:x}", Sha256::digest(path.as_bytes())),
        });
    }
}

/// Used for a new, empty project. Large copies are only performed by prepare
/// and import on a background worker.
pub(crate) fn initialize(project: &mut DesignProject, data: &Path) -> DesignResult<()> {
    project.ensure_supported()?;
    assign(project);
    paths::directory(&project.working_directory(data)?, true)?;
    Ok(())
}

pub(crate) fn execution_directory(project: &DesignProject, data: &Path) -> DesignResult<PathBuf> {
    project.ensure_supported()?;
    Ok(paths::directory(&project.working_directory(data)?, false)?.path)
}

/// Upgrade legacy references only after every copy succeeds. The caller saves
/// the returned metadata; originals and immutable snapshots are untouched.
pub(crate) fn prepare(project: &DesignProject, data: &Path) -> DesignResult<DesignProject> {
    let mut candidate = project.clone();
    initialize(&mut candidate, data)?;
    let working = execution_directory(&candidate, data)?;
    let boards = project.artboards();
    if boards.is_empty() {
        return Ok(candidate);
    }
    let selected = project.selected_artboard();
    let imports_dir = working.join("imports");
    // Record initial state for rollback on partial failure.
    let initial_imports = if imports_dir.exists() {
        std::fs::read_dir(&imports_dir)
            .ok()
            .map(|entries| {
                entries
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .collect::<std::collections::HashSet<_>>()
            })
            .unwrap_or_default()
    } else {
        std::collections::HashSet::new()
    };
    let mut copied: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut sources = Vec::new();
    let prepare_result = (|| {
        for board in &boards {
            let root = paths::directory(&board.root, false)?.path;
            let destination = if root.starts_with(&working) {
                super::resolve_artwork_entry(&root, &board.entry)?;
                root.clone()
            } else if let Some((_, target)) = copied.iter().find(|(source, _)| source == &root) {
                target.clone()
            } else {
                let entries = boards
                    .iter()
                    .filter(|b| b.root == board.root)
                    .map(|b| b.entry.clone())
                    .collect::<Vec<_>>();
                let target = capture::import_artwork(&root, &entries, &imports_dir)?;
                copied.push((root, target.clone()));
                target
            };
            sources.push(BoardSource {
                root: destination,
                entry: board.entry.clone(),
            });
        }
        Ok::<_, String>(())
    })();
    if let Err(e) = prepare_result {
        // Rollback: remove any imports created during this call.
        if imports_dir.exists()
            && let Ok(entries) = std::fs::read_dir(&imports_dir)
        {
            for entry in entries.filter_map(|e| e.ok()) {
                let path = entry.path();
                if !initial_imports.contains(&path) {
                    let _ = std::fs::remove_dir_all(&path);
                }
            }
        }
        return Err(e);
    }
    candidate.source_root = Some(sources[selected].root.clone());
    candidate.entry = Some(sources[selected].entry.clone());
    candidate.board_sources = sources;
    Ok(candidate)
}

pub(crate) fn import(
    project: &DesignProject,
    data: &Path,
    files: &[PathBuf],
    append: bool,
) -> DesignResult<DesignProject> {
    if files.is_empty() {
        return Err("Choose an HTML file to import.".into());
    }
    if !append {
        // Replacing a missing legacy entry must remain a recovery path.
        let mut replacement = project.clone();
        replacement.replace_artboard(&files[0])?;
        return prepare(&replacement, data);
    }
    let mut candidate = prepare(project, data)?;
    // Validate count and extensions before copying any bytes.
    let mut validation = candidate.clone();
    validation.append_artboards(files)?;
    let working = execution_directory(&candidate, data)?;
    let mut roots: Vec<(PathBuf, PathBuf)> = vec![];
    let mut imported = vec![];
    for file in files {
        let parent = file.parent().ok_or("Missing artwork directory.")?;
        let entry = file.file_name().ok_or("Missing artwork entry.")?;
        let root = paths::directory(parent, false)?.path;
        let target = if root.starts_with(&working) {
            super::resolve_artwork_entry(&root, Path::new(entry))?;
            root.clone()
        } else if let Some((_, target)) = roots.iter().find(|(source, _)| source == &root) {
            target.clone()
        } else {
            let entries = files
                .iter()
                .filter(|p| p.parent() == Some(parent))
                .filter_map(|p| p.file_name().map(PathBuf::from))
                .collect::<Vec<_>>();
            let target = capture::import_artwork(&root, &entries, &working.join("imports"))?;
            roots.push((root, target.clone()));
            target
        };
        imported.push(target.join(entry));
    }
    candidate.append_artboards(&imported)?;
    Ok(candidate)
}

/// Discover first output before a WebView exists. The manifest also supports
/// nested entries; top-level HTML files work without any manual picker step.
pub(crate) fn discover(project: &DesignProject, data: &Path) -> DesignResult<Vec<PathBuf>> {
    let working = execution_directory(project, data)?;
    let preferred_entry = project.project_type.handler()?.preferred_entry();
    let mut files = board_manifest::entries(&working)?;
    let mut top = Vec::new();
    for child in std::fs::read_dir(&working)
        .map_err(|e| e.to_string())?
        .take(10_001)
    {
        let child = child.map_err(|e| e.to_string())?;
        let path = child.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
        {
            super::resolve_artwork_entry(&working, Path::new(&child.file_name()))?;
            top.push(path);
        }
    }
    top.sort_by_key(|p| {
        (
            p.file_name().is_none_or(|name| name != preferred_entry),
            p.clone(),
        )
    });
    for path in top {
        if !files.contains(&path) {
            files.push(path);
        }
    }
    let existing = project.artboards();
    files.retain(|path| {
        !existing
            .iter()
            .any(|board| board.root.join(&board.entry) == *path)
    });
    files.truncate(super::artboards::MAX_ARTBOARDS.saturating_sub(existing.len()));
    Ok(files)
}

#[cfg(test)]
mod tests;
