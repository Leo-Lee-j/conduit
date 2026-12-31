//! Explicitly imported HTML working copies. Reading a legacy project never writes a migration.
use super::{DesignBoard, DesignProject, DesignResult, paths};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(crate) const MAX_ARTBOARDS: usize = 12;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BoardSource {
    pub(super) root: PathBuf,
    pub(super) entry: PathBuf,
}

impl BoardSource {
    fn picked(path: &Path) -> DesignResult<Self> {
        let root = path.parent().ok_or("Missing artwork directory.")?;
        let entry = path.file_name().ok_or("Missing artwork entry.")?;
        let source = Self {
            root: root.into(),
            entry: entry.into(),
        };
        source.validate()?;
        Ok(source)
    }

    fn validate(&self) -> DesignResult<()> {
        self.validate_paths()?;
        if !self
            .entry
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
        {
            return Err(conduit::i18n::text("design.html_only"));
        }
        Ok(())
    }

    fn validate_paths(&self) -> DesignResult<()> {
        if !self.root.is_absolute() {
            return Err("Design source directory must be absolute.".into());
        }
        paths::relative(&self.entry)?;
        Ok(())
    }

    fn path(&self) -> PathBuf {
        self.root.join(&self.entry)
    }
}

impl DesignProject {
    fn board_sources(&self) -> Vec<BoardSource> {
        if !self.board_sources.is_empty() {
            return self.board_sources.clone();
        }
        self.source_root
            .iter()
            .zip(&self.entry)
            .map(|(root, entry)| BoardSource {
                root: root.clone(),
                entry: entry.clone(),
            })
            .collect()
    }

    /// Count linked working copies without resolving board labels during chat rendering.
    pub(crate) fn artboard_count(&self) -> usize {
        if self.board_sources.is_empty() {
            usize::from(self.source_root.is_some() && self.entry.is_some())
        } else {
            self.board_sources.len()
        }
    }

    pub fn artboards(&self) -> Vec<DesignBoard> {
        let sources = self.board_sources();
        let paths: Vec<_> = sources.iter().map(BoardSource::path).collect();
        sources
            .into_iter()
            .enumerate()
            .map(|(i, source)| {
                let path = &paths[i];
                // Use the shortest unique suffix (e.g. mobile/index.html vs desktop/index.html).
                let name = path
                    .ancestors()
                    .skip(1)
                    .filter_map(|parent| path.strip_prefix(parent).ok())
                    .find(|suffix| {
                        !paths
                            .iter()
                            .enumerate()
                            .any(|(j, other)| i != j && other.ends_with(suffix))
                    })
                    .unwrap_or(path)
                    .to_string_lossy()
                    .into_owned();
                DesignBoard {
                    name,
                    root: source.root,
                    entry: source.entry,
                }
            })
            .collect()
    }

    pub fn selected_artboard(&self) -> usize {
        self.board_sources
            .iter()
            .position(|b| {
                Some(&b.root) == self.source_root.as_ref() && Some(&b.entry) == self.entry.as_ref()
            })
            .unwrap_or(0)
    }

    fn use_board(&mut self, board: BoardSource) {
        self.source_root = Some(board.root);
        self.entry = Some(board.entry);
        self.viewed_revision = None;
    }

    pub(crate) fn select_artboard(&mut self, index: usize) -> bool {
        if self.ensure_supported().is_err() {
            return false;
        }
        let Some(board) = self.board_sources().into_iter().nth(index) else {
            return false;
        };
        self.use_board(board);
        true
    }

    /// Atomic batch. Repeated picks keep their existing slot, including nested legacy entries.
    pub(crate) fn append_artboards(&mut self, paths: &[PathBuf]) -> DesignResult<bool> {
        self.ensure_supported()?;
        let mut boards = self.board_sources();
        let initial_len = boards.len();
        for path in paths {
            let source = BoardSource::picked(path)?;
            if !boards.iter().any(|b| b.path() == path.as_path()) {
                if boards.len() >= MAX_ARTBOARDS {
                    return Err(format!(
                        "A design project supports up to {MAX_ARTBOARDS} artboards."
                    ));
                }
                boards.push(source);
            }
        }
        if boards.len() == initial_len {
            return Ok(false);
        }
        let selected = self.selected_artboard();
        self.use_board(boards[selected].clone());
        self.board_sources = boards;
        Ok(true)
    }

    /// Replace the selected working copy while keeping other explicit imports available.
    pub(crate) fn replace_artboard(&mut self, path: &Path) -> DesignResult<()> {
        self.ensure_supported()?;
        let source = BoardSource::picked(path)?;
        if !self.board_sources.is_empty() {
            if let Some(existing) = self.board_sources.iter().find(|b| b.path() == path) {
                self.use_board(existing.clone());
                return Ok(());
            }
            let index = self.selected_artboard();
            self.board_sources[index] = source.clone();
        }
        self.use_board(source);
        Ok(())
    }

    pub(super) fn validate_artboards(&self) -> DesignResult<()> {
        if self.board_sources.is_empty() {
            return Ok(());
        }
        if self.board_sources.len() > MAX_ARTBOARDS
            || !self.board_sources.iter().any(|b| {
                Some(&b.root) == self.source_root.as_ref() && Some(&b.entry) == self.entry.as_ref()
            })
        {
            return Err("Invalid artboard list or working copy selection.".into());
        }
        let mut paths = std::collections::HashSet::new();
        for source in &self.board_sources {
            if self.project_type.handler().is_ok() {
                source.validate()?;
            } else {
                // Preserve future preview formats without allowing them to run.
                source.validate_paths()?;
            }
            if !paths.insert(source.path()) {
                return Err("Duplicate design artboard.".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artboards_upgrade_legacy_selection_and_disambiguate_nested_entries() {
        let root = std::env::temp_dir();
        let legacy_entry = Path::new("old/prototype/index.html");
        let mut project: DesignProject = serde_json::from_value(serde_json::json!({
            "source_root": root, "entry": legacy_entry
        }))
        .unwrap();
        assert_eq!(project.artboards()[0].entry, legacy_entry);
        assert_eq!(project.selected_artboard(), 0);
        let other = root.join("new/prototype/index.html");
        assert!(
            project
                .append_artboards(&[root.join(legacy_entry), other.clone(), other.clone()])
                .unwrap()
        );
        assert_eq!(project.artboards().len(), 2);
        let boards = project.artboards();
        assert_eq!(Path::new(&boards[0].name), legacy_entry);
        assert_eq!(
            Path::new(&boards[1].name),
            Path::new("new/prototype/index.html")
        );
        assert!(project.select_artboard(1));
        assert_eq!(project.source_root.as_deref(), other.parent());
        assert_eq!(project.entry.as_deref(), Some(Path::new("index.html")));
        let restored: DesignProject =
            serde_json::from_slice(&serde_json::to_vec(&project).unwrap()).unwrap();
        assert_eq!(restored.selected_artboard(), 1);
        assert_eq!(restored.artboards(), boards);
        assert!(
            project
                .append_artboards(&[root.join("new/next.htm")])
                .unwrap()
        );
        assert_eq!(project.selected_artboard(), 1);
        project
            .replace_artboard(&root.join("moved/alternate.html"))
            .unwrap();
        assert_eq!(project.artboards().len(), 3);
        let remaining = &project.artboards()[0];
        assert_eq!(remaining.root, boards[0].root);
        assert_eq!(remaining.entry, legacy_entry);
        assert_eq!(remaining.name, "index.html");
        assert_eq!(project.entry.as_deref(), Some(Path::new("alternate.html")));
        assert!(project.validate_artboards().is_ok());
    }

    #[test]
    fn artboard_batch_is_atomic_at_limit_and_on_invalid_input() {
        let root = std::env::temp_dir();
        let mut project = DesignProject::default();
        let paths: Vec<_> = (0..MAX_ARTBOARDS)
            .map(|i| root.join(format!("{i}.HTML")))
            .collect();
        let first = paths[0].clone();
        project
            .append_artboards(&paths[..MAX_ARTBOARDS - 1])
            .unwrap();
        let before = project.clone();
        assert!(
            project
                .append_artboards(&[root.join("extra.htm"), root.join("overflow.htm")])
                .is_err()
        );
        assert!(
            project
                .append_artboards(&[root.join("extra.htm"), root.join("file.txt")])
                .is_err()
        );
        assert!(!project.select_artboard(MAX_ARTBOARDS));
        assert_eq!(project, before);
        assert!(project.append_artboards(&paths).unwrap());
        assert!(!project.append_artboards(&[first]).unwrap());
        assert_eq!(project.artboards().len(), MAX_ARTBOARDS);
        project.entry = Some("unknown.html".into());
        assert!(project.validate_artboards().is_err());
    }
}
