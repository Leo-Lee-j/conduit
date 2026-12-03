//! Compare file manifests and requirement snapshots in memory.
use super::{AcceptanceSnapshot, DesignProject, DesignRevision, RequirementSnapshot, SnapshotFile};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) struct CodingBaseline<'a> {
    pub version: usize,
    pub revision: &'a DesignRevision,
    pub update: Option<&'a DesignRevision>,
}

impl DesignProject {
    pub(crate) fn coding_baseline(&self, session: u64) -> Option<CodingBaseline<'_>> {
        let binding = self.binding_for_session(session)?;
        let (index, revision) = self
            .revisions
            .iter()
            .enumerate()
            .find(|(_, revision)| revision.id == binding.revision_id)?;
        Some(CodingBaseline {
            version: index + 1,
            revision,
            update: self
                .revisions
                .last()
                .filter(|latest| latest.id != revision.id),
        })
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum FileEdit {
    Added,
    Removed,
    Modified,
}

#[derive(Default)]
pub(crate) struct RevisionDiff {
    pub files: Arc<[(PathBuf, FileEdit)]>,
    pub entry: Option<(PathBuf, PathBuf)>,
    pub title: Option<(String, String)>,
    pub goal: Option<(String, String)>,
    pub criteria: Vec<CriterionEdit>,
}

pub(crate) enum CriterionEdit {
    Removed(usize, AcceptanceSnapshot),
    Added(usize, AcceptanceSnapshot),
}

fn changed<T: Eq + ToOwned + ?Sized>(before: &T, after: &T) -> Option<(T::Owned, T::Owned)> {
    (before != after).then(|| (before.to_owned(), after.to_owned()))
}

impl RevisionDiff {
    pub(crate) fn between(before: &DesignRevision, after: &DesignRevision) -> Self {
        Self::against(before, &after.files, &after.entry, &after.requirements)
    }

    pub(super) fn against(
        before: &DesignRevision,
        files: &[SnapshotFile],
        entry: &Path,
        requirements: &RequirementSnapshot,
    ) -> Self {
        Self {
            files: file_edits(&before.files, files).into(),
            entry: changed(before.entry.as_path(), entry),
            title: changed(&before.requirements.title, &requirements.title),
            goal: changed(&before.requirements.goal, &requirements.goal),
            criteria: criterion_edits(&before.requirements.criteria, &requirements.criteria),
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.files.is_empty()
            && self.entry.is_none()
            && self.title.is_none()
            && self.goal.is_none()
            && self.criteria.is_empty()
    }
}

fn file_edits(before: &[SnapshotFile], after: &[SnapshotFile]) -> Vec<(PathBuf, FileEdit)> {
    let mut old: BTreeMap<_, _> = before.iter().map(|file| (&file.path, file)).collect();
    let mut edits = Vec::new();
    for file in after {
        let kind = match old.remove(&file.path) {
            None => FileEdit::Added,
            Some(previous) if previous != file => FileEdit::Modified,
            Some(_) => continue,
        };
        edits.push((file.path.clone(), kind));
    }
    edits.extend(
        old.into_keys()
            .map(|path| (path.clone(), FileEdit::Removed)),
    );
    edits.sort_by(|a, b| a.0.cmp(&b.0));
    edits
}

// Criteria have no IDs. An ordered diff of the full (text, captured status) pairs
// preserves duplicates and avoids marking every subsequent row after an insertion.
// Confirmed snapshots contain at most 50 criteria.
fn criterion_edits(
    before: &[AcceptanceSnapshot],
    after: &[AcceptanceSnapshot],
) -> Vec<CriterionEdit> {
    if before == after {
        return Vec::new();
    }
    let mut common = vec![vec![0; after.len() + 1]; before.len() + 1];
    for i in (0..before.len()).rev() {
        for j in (0..after.len()).rev() {
            common[i][j] = if before[i] == after[j] {
                common[i + 1][j + 1] + 1
            } else {
                common[i + 1][j].max(common[i][j + 1])
            };
        }
    }
    let mut edits = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < before.len() || j < after.len() {
        if i < before.len() && j < after.len() && before[i] == after[j] {
            i += 1;
            j += 1;
        } else if i < before.len() && (j == after.len() || common[i + 1][j] >= common[i][j + 1]) {
            edits.push(CriterionEdit::Removed(i + 1, before[i].clone()));
            i += 1;
        } else {
            edits.push(CriterionEdit::Added(j + 1, after[j].clone()));
            j += 1;
        }
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_changes_include_same_size_edits_and_exclude_unchanged_files() {
        let file = |path: &str, hash: &str| SnapshotFile {
            path: path.into(),
            bytes: 8,
            sha256: hash.into(),
        };
        let before = [file("kept", "a"), file("logo", "b"), file("old", "c")];
        let after = [file("kept", "a"), file("logo", "d"), file("new", "c")];
        assert_eq!(
            file_edits(&before, &after),
            vec![
                ("logo".into(), FileEdit::Modified),
                ("new".into(), FileEdit::Added),
                ("old".into(), FileEdit::Removed),
            ]
        );
        assert!(file_edits(&after, &after).is_empty());
    }

    #[test]
    fn criteria_diff_preserves_duplicates_positions_and_captured_status() {
        let item = |text: &str, done| AcceptanceSnapshot {
            text: text.into(),
            done,
        };
        let before = [
            item("load", false),
            item("load", false),
            item("retry", false),
        ];
        let after = [
            item("empty state", false),
            item("load", false),
            item("retry", true),
        ];
        let edits = criterion_edits(&before, &after);
        let rows: Vec<_> = edits
            .iter()
            .map(|edit| match edit {
                CriterionEdit::Added(n, c) => ('+', *n, c.text.as_str(), c.done),
                CriterionEdit::Removed(n, c) => ('-', *n, c.text.as_str(), c.done),
            })
            .collect();
        assert_eq!(
            rows,
            [
                ('-', 1, "load", false),
                ('+', 1, "empty state", false),
                ('-', 3, "retry", false),
                ('+', 3, "retry", true)
            ]
        );
        assert!(criterion_edits(&after, &after).is_empty());
        let with_extra = [
            item("load", false),
            item("new", false),
            item("load", false),
            item("retry", false),
        ];
        assert!(
            matches!(criterion_edits(&before, &with_extra).as_slice(), [CriterionEdit::Added(2, c)] if c.text == "new")
        );
    }
}
