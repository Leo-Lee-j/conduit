//! Order existing configurations by directory proximity, without inferring test coverage.
use crate::review::risk::{Assessment, Reason};
use crate::{git::ChangedFile, run_configs::RunConfig};
use std::collections::{BTreeMap, HashSet};
use std::{
    cmp::Reverse,
    path::{Component, Path},
};

pub fn for_file<'a>(
    workspace: &Path,
    file: &ChangedFile,
    configs: &'a [RunConfig],
) -> Vec<&'a RunConfig> {
    let mut candidates: Vec<_> = configs
        .iter()
        .filter(|config| {
            config.id != 0 && config.workspace == workspace && config.validate().is_ok()
        })
        .collect();
    candidates.sort_by_cached_key(|config| {
        let proximity = std::iter::once(file.path.as_str())
            .chain(file.original.as_deref())
            .map(|path| proximity(&config.cwd, path))
            .max()
            .unwrap_or_default();
        (Reverse(proximity), config.name.as_str(), config.id)
    });
    candidates
}

pub(crate) struct Suggestion<'a> {
    pub config: &'a RunConfig,
    pub count: usize,
    pub reason: Option<Reason>,
}

/// Match only explicit successful edit targets. Never resolve paths on disk
/// during layout, and never interpret a display prefix as a directory match.
pub(crate) fn turn_files<'p>(
    workspace: &Path,
    edits: impl Iterator<Item = (&'p str, bool, usize)>,
) -> BTreeMap<String, (bool, usize)> {
    let mut files = BTreeMap::new();
    let root = workspace.to_string_lossy().replace('\\', "/");
    let root = root.strip_prefix("//?/").unwrap_or(&root);
    for (raw, deleted, removed) in edits {
        if raw.is_empty()
            || raw == conduit::i18n::text_static("tools.unknown_file")
            || raw.len() > 4096
        {
            continue;
        }
        let normalized = raw.replace('\\', "/");
        let path = Path::new(normalized.strip_prefix("//?/").unwrap_or(&normalized));
        let path = path.strip_prefix(root).unwrap_or(path);
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
            || path.as_os_str().is_empty()
        {
            continue;
        }
        let Some(path) = path.to_str().filter(|s| !s.contains([':', '\0'])) else {
            continue;
        };
        let normalized = Path::new(path)
            .components()
            .filter_map(|part| match part {
                Component::Normal(part) => part.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if normalized.is_empty() || normalized.chars().any(char::is_control) {
            continue;
        }
        let counts = files.entry(normalized).or_insert((false, 0usize));
        counts.0 |= deleted;
        counts.1 = counts.1.saturating_add(removed);
    }
    files
}

pub(crate) fn prioritized_files<'p>(
    workspace: &Path,
    edits: impl Iterator<Item = (&'p str, bool, usize)>,
) -> Vec<String> {
    let mut files: Vec<_> = turn_files(workspace, edits).into_iter().collect();
    files.sort_by_cached_key(|(path, (deleted, removed))| {
        Assessment::for_edit(path, *deleted, *removed)
            .reasons
            .is_empty()
    });
    files.into_iter().map(|(path, _)| path).collect()
}

pub(crate) fn for_turn<'a, 'p>(
    workspace: &Path,
    edits: impl Iterator<Item = (&'p str, bool, usize)>,
    configs: &'a [RunConfig],
) -> Vec<Suggestion<'a>> {
    let files = turn_files(workspace, edits);
    let mut directories = BTreeMap::new();
    for (path, (deleted, removed)) in &files {
        let risk = Assessment::for_edit(path, *deleted, *removed);
        for parent in Path::new(path).ancestors().skip(1) {
            let (count, reason) = directories.entry(parent).or_insert((0usize, None));
            *count += 1;
            *reason = reason.or(risk.reasons.first().copied());
        }
    }
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for config in configs
        .iter()
        .filter(|c| c.workspace == workspace && c.id != 0)
    {
        let cwd = Path::new(&config.cwd);
        let cwd = cwd.strip_prefix(".").unwrap_or(cwd);
        if let Some(&(count, reason)) = directories.get(cwd)
            && config.validate().is_ok()
            && seen.insert(config.id)
        {
            result.push((
                cwd.components().count(),
                Suggestion {
                    config,
                    count,
                    reason,
                },
            ));
        }
    }
    result.sort_by_key(|(depth, s)| {
        (
            s.reason.is_none(),
            Reverse(*depth),
            Reverse(s.count),
            s.config.id,
        )
    });
    result.into_iter().map(|(_, s)| s).collect()
}

fn proximity(directory: &str, file: &str) -> usize {
    fn relative(value: &str) -> Option<Vec<&std::ffi::OsStr>> {
        Path::new(value)
            .components()
            .filter_map(|part| match part {
                Component::Normal(value) => Some(Some(value)),
                Component::CurDir => None,
                _ => Some(None),
            })
            .collect()
    }
    let (Some(directory), Some(file)) = (relative(directory), relative(file)) else {
        return 0;
    };
    if file.len() > directory.len() && file.starts_with(&directory) {
        directory.len() + 1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_configs::Template;

    #[test]
    fn verification_candidates_use_directory_boundaries_and_both_rename_paths() {
        let workspace = std::env::temp_dir().join("verification-candidates");
        let config = |id, cwd: &str| RunConfig {
            id,
            workspace: workspace.clone(),
            name: format!("configuration {id}"),
            cwd: cwd.into(),
            env: vec![],
            ready: None,
            template: Template::Command {
                program: "cargo".into(),
                args: vec!["test".into()],
            },
        };
        let mut configs = vec![
            config(1, ""),
            config(2, "web"),
            config(3, "web-old"),
            config(4, "web/tests"),
            config(5, "server"),
            config(6, "../outside"),
            config(0, "web"),
        ];
        let mut elsewhere = config(7, "web");
        elsewhere.workspace = workspace.join("other");
        configs.push(elsewhere);
        let file = ChangedFile {
            path: "web/tests/input.rs".into(),
            original: Some("server/input.rs".into()),
            index: 'R',
            worktree: ' ',
        };
        let before = serde_json::to_string(&configs).unwrap();
        let ordered = for_file(&workspace, &file, &configs);
        assert_eq!(
            ordered.iter().map(|c| c.id).collect::<Vec<_>>(),
            [4, 2, 5, 1, 3]
        );
        assert_eq!(serde_json::to_string(&configs).unwrap(), before);
        assert_eq!(proximity("web", "website/test.rs"), 0);
        assert_eq!(proximity("./web", "web/test.rs"), 2);
        assert_eq!(proximity("web", "web/../server/test.rs"), 0);
        assert_eq!(proximity("", "/outside/test.rs"), 0);
        assert_eq!(proximity("web", "web"), 0);
        configs.push(config(8, ".github"));
        configs.push(config(9, "config"));
        configs.push(config(2, "web"));
        let mut invalid = config(10, "web");
        invalid.name.clear();
        configs.push(invalid);
        let absolute = workspace.join("web/main.ts");
        let sibling = workspace
            .with_file_name("verification-candidates-copy")
            .join("server/test.rs");
        let choices = for_turn(
            &workspace,
            [
                (absolute.to_str().unwrap(), false, 0),
                ("web/main.ts", false, 1),
                (".github/workflows/test.yml", false, 0),
                ("config/app.json", false, 0),
                ("web-oldish/test.ts", false, 0),
                ("../server/outside.rs", false, 1),
                (sibling.to_str().unwrap(), false, 0),
            ]
            .into_iter(),
            &configs,
        );
        assert_eq!(
            choices.iter().map(|s| s.config.id).collect::<Vec<_>>(),
            [8, 9, 1, 2]
        );
        assert_eq!(choices[0].reason, Some(Reason::Ci));
        assert_eq!(choices[1].reason, Some(Reason::Configuration));
        assert_eq!(choices[2].count, 4);
        assert_eq!(choices[3].count, 1);
    }
}
