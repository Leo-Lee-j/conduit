use super::*;
use crate::run_configs::{NODE_READY, NodeManager};
use serde_json::Value;

pub(super) struct Node;
impl Detector for Node {
    fn detect(&self, view: &mut WorkspaceView, project: &Path, found: &mut Project<'_>) {
        let Some(json) = view
            .text(&project.join("package.json"))
            .and_then(|source| serde_json::from_str::<Value>(&source).ok())
        else {
            return;
        };
        if let Some(workspaces) = json.get("workspaces").and_then(|value| {
            value
                .as_array()
                .or_else(|| value.get("packages")?.as_array())
        }) {
            found.children.extend(
                workspaces
                    .iter()
                    .filter_map(Value::as_str)
                    .take(MAX_PROJECTS)
                    .map(str::to_owned),
            );
        }
        let Some(scripts) = json.get("scripts").and_then(Value::as_object) else {
            return;
        };
        let manager_for = |name: &str| {
            NodeManager::ALL
                .into_iter()
                .find(|manager| manager.program() == name)
        };
        let manager = json
            .get("packageManager")
            .and_then(Value::as_str)
            .and_then(|value| value.split('@').next())
            .and_then(manager_for)
            .or_else(|| {
                [
                    ("pnpm-lock.yaml", NodeManager::Pnpm),
                    ("yarn.lock", NodeManager::Yarn),
                    ("bun.lock", NodeManager::Bun),
                    ("bun.lockb", NodeManager::Bun),
                    ("package-lock.json", NodeManager::Npm),
                ]
                .into_iter()
                .find_map(|(file, manager)| view.file(&project.join(file)).then_some(manager))
            })
            .unwrap_or_default();
        let mut names = scripts
            .iter()
            .filter(|(_, value)| value.is_string())
            .map(|(name, _)| name)
            .collect::<Vec<_>>();
        names.sort_by_key(|name| match name.as_str() {
            "dev" => 0,
            "start" => 1,
            _ => 2,
        });
        for name in names.into_iter().take(MAX_CANDIDATES + 1) {
            found.add(
                format!("{} run {name}", manager.program()),
                Template::NodeScript {
                    manager,
                    script: name.clone(),
                    args: Vec::new(),
                },
                false,
                format!("package.json · scripts.{name}"),
                Some(NODE_READY),
                Vec::new(),
            );
        }
    }
}
