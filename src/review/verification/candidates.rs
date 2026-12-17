//! Order existing configurations by directory proximity, without inferring test coverage.
use crate::{git::ChangedFile, run_configs::RunConfig};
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
    }
}
