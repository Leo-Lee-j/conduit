use super::*;
use crate::run_configs::cargo::{CargoConfig, CargoTarget};
use std::collections::{BTreeMap, HashMap};
use toml::Value;

#[derive(Default)]
pub(super) struct Rust {
    memberships: HashMap<PathBuf, PathBuf>,
    workspaces: HashMap<PathBuf, Workspace>,
}

struct Workspace {
    excluded: Vec<PathBuf>,
    manifest: Value,
}

impl Rust {
    pub(super) fn detect(
        &mut self,
        view: &mut WorkspaceView,
        project: &Path,
        found: &mut Project<'_>,
    ) {
        let Some(manifest) = view
            .text(&project.join("Cargo.toml"))
            .and_then(|source| source.parse::<Value>().ok())
        else {
            return;
        };
        if let Some(workspace) = manifest.get("workspace").and_then(Value::as_table) {
            for key in ["members", "exclude"] {
                if workspace
                    .get(key)
                    .and_then(Value::as_array)
                    .is_some_and(|items| items.len() > MAX_PROJECTS)
                {
                    view.partial = true;
                }
            }
            let excluded = strings(workspace.get("exclude"))
                .take(MAX_PROJECTS + 1)
                .flat_map(|spec| expand(view, project, spec))
                .collect();
            self.workspaces.insert(
                project.to_owned(),
                Workspace {
                    excluded,
                    manifest: manifest.clone(),
                },
            );
            self.memberships
                .insert(project.to_owned(), project.to_owned());
            for spec in strings(workspace.get("members")).take(MAX_PROJECTS + 1) {
                for member in expand(view, project, spec) {
                    self.member(project, member, found);
                }
            }
        }
        let workspace = self.memberships.get(project).cloned();
        if let Some(root) = &workspace {
            // Internal path dependencies are implicit workspace members, including
            // inherited and target-specific dependencies. Never follow registry/git deps.
            for (name, dependency) in dependencies(&manifest) {
                let (base, dependency) =
                    if dependency.get("workspace").and_then(Value::as_bool) == Some(true) {
                        let Some(inherited) = self.workspaces[root]
                            .manifest
                            .get("workspace")
                            .and_then(|v| v.get("dependencies"))
                            .and_then(|v| v.get(name))
                        else {
                            continue;
                        };
                        (root.as_path(), inherited)
                    } else {
                        (project, dependency)
                    };
                let Some(path) = dependency.get("path").and_then(Value::as_str) else {
                    continue;
                };
                if let Some(path) = inside(view, &base.join(path))
                    && path.starts_with(root)
                {
                    self.member(root, path, found);
                }
            }
        }
        let Some(package) = manifest.get("package").and_then(Value::as_table) else {
            return; // A virtual workspace is not itself runnable.
        };
        let Some(name) = package.get("name").and_then(Value::as_str) else {
            return;
        };
        let edition = package
            .get("edition")
            .and_then(Value::as_str)
            .or_else(|| {
                if package.get("edition")?.get("workspace")?.as_bool() != Some(true) {
                    return None;
                }
                let root = workspace.as_ref()?;
                self.workspaces[root]
                    .manifest
                    .get("workspace")?
                    .get("package")?
                    .get("edition")?
                    .as_str()
            })
            .unwrap_or("2015");
        let manual = ["lib", "bin", "example", "test", "bench"]
            .iter()
            .any(|key| manifest.get(key).is_some());
        let automatic = edition != "2015" || !manual;
        let mut targets = BTreeMap::new();
        let mut declared = HashSet::new();
        for (kind, directory, flag) in [
            ("bin", "src/bin", "autobins"),
            ("example", "examples", "autoexamples"),
        ] {
            if let Some(explicit) = manifest.get(kind).and_then(Value::as_array) {
                for target in explicit.iter().take(MAX_CANDIDATES + 1) {
                    let Some(target_name) = target.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    declared.insert((kind, target_name.to_owned()));
                    if kind == "example"
                        && target
                            .get("crate-type")
                            .and_then(Value::as_array)
                            .is_some_and(|types| !types.iter().any(|v| v.as_str() == Some("bin")))
                    {
                        continue;
                    }
                    let path = target
                        .get("path")
                        .and_then(Value::as_str)
                        .map(|path| project.join(path))
                        .or_else(|| source(view, project, directory, name, target_name, kind));
                    if path.is_some_and(|path| view.file(&path)) {
                        targets.insert(
                            (kind, target_name.to_owned()),
                            strings(target.get("required-features"))
                                .map(str::to_owned)
                                .collect::<Vec<_>>(),
                        );
                    }
                }
            }
            if !package
                .get(flag)
                .and_then(Value::as_bool)
                .unwrap_or(automatic)
            {
                continue;
            }
            let mut inferred = Vec::new();
            if kind == "bin" && view.file(&project.join("src/main.rs")) {
                inferred.push(name.to_owned());
            }
            for file in view.entries(&project.join(directory), false) {
                if let Some(name) = file.strip_suffix(".rs") {
                    inferred.push(name.to_owned());
                }
            }
            for name in view.entries(&project.join(directory), true) {
                if view.file(&project.join(directory).join(&name).join("main.rs")) {
                    inferred.push(name);
                }
            }
            for target in inferred {
                if !declared.contains(&(kind, target.clone())) {
                    targets.entry((kind, target)).or_insert_with(Vec::new);
                }
            }
        }
        let default = package.get("default-run").and_then(Value::as_str);
        let mut targets = targets.into_iter().collect::<Vec<_>>();
        targets.sort_by_key(|((kind, target), _)| {
            (
                if *kind == "example" {
                    3
                } else if Some(target.as_str()) == default {
                    0
                } else if target == name {
                    1
                } else {
                    2
                },
                target.clone(),
            )
        });
        for ((kind, target), features) in targets {
            let title = if kind == "example" {
                format!("example {target}")
            } else {
                target.clone()
            };
            found.add(
                format!("Cargo · {name} · {title}"),
                Template::Cargo(CargoConfig {
                    manifest: project.join("Cargo.toml").to_string_lossy().into_owned(),
                    package: Some(name.into()),
                    target: if kind == "bin" {
                        CargoTarget::Bin(target)
                    } else {
                        CargoTarget::Example(target)
                    },
                    features,
                    no_default_features: false,
                    profile: None,
                    args: Vec::new(),
                }),
                false,
                format!("{} · {kind}", project.join("Cargo.toml").display()),
                None,
                Vec::new(),
            );
        }
    }

    fn member(&mut self, root: &Path, path: PathBuf, found: &mut Project<'_>) {
        if self.workspaces[root]
            .excluded
            .iter()
            .any(|excluded| path.starts_with(excluded))
        {
            return;
        }
        if self.memberships.contains_key(&path) {
            return;
        }
        self.memberships.insert(path.clone(), root.to_owned());
        if found.cargo_children.len() < MAX_PROJECTS {
            found.cargo_children.push(path);
        } else {
            found.results.partial = true;
        }
    }
}

fn strings(value: Option<&Value>) -> impl Iterator<Item = &str> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

fn dependencies(manifest: &Value) -> Vec<(&str, &Value)> {
    let mut result = Vec::new();
    let tables = std::iter::once(manifest).chain(
        manifest
            .get("target")
            .and_then(Value::as_table)
            .into_iter()
            .flat_map(|v| v.values()),
    );
    for table in tables {
        for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
            if let Some(deps) = table.get(kind).and_then(Value::as_table) {
                for (name, spec) in deps {
                    if spec.is_table() {
                        result.push((name.as_str(), spec));
                    }
                }
            }
        }
    }
    result
}

fn source(
    view: &mut WorkspaceView,
    project: &Path,
    directory: &str,
    package: &str,
    name: &str,
    kind: &str,
) -> Option<PathBuf> {
    let candidates = [
        (kind == "bin" && name == package).then(|| project.join("src/main.rs")),
        Some(project.join(directory).join(format!("{name}.rs"))),
        Some(project.join(directory).join(name).join("main.rs")),
    ];
    candidates
        .into_iter()
        .flatten()
        .find(|path| view.file(path))
}

fn inside(view: &mut WorkspaceView, path: &Path) -> Option<PathBuf> {
    let path = view.inside(path)?;
    path.is_dir()
        .then(|| path.strip_prefix(&view.root).unwrap().to_owned())
}

// Cargo member patterns support full path globs, independent of the legacy
// node/java child expansion. Every directory and expansion consumes the shared budget.
fn expand(view: &mut WorkspaceView, base: &Path, pattern: &str) -> Vec<PathBuf> {
    let pattern = Path::new(pattern);
    if pattern.is_absolute()
        || pattern.components().any(|c| {
            matches!(
                c,
                std::path::Component::Prefix(_) | std::path::Component::RootDir
            )
        })
    {
        return Vec::new();
    }
    let parts = pattern
        .iter()
        .map(|part| part.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let mut pending = VecDeque::from([(base.to_owned(), 0)]);
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    while let Some((path, index)) = pending.pop_front() {
        if !view.access() {
            break;
        }
        if index == parts.len() {
            if let Some(path) = inside(view, &path)
                && seen.insert(path.clone())
            {
                if result.len() >= MAX_PROJECTS {
                    view.partial = true;
                    break;
                }
                result.push(path);
            }
            continue;
        }
        let part = &parts[index];
        if part == "**" {
            pending.push_back((path.clone(), index + 1));
            for name in view.entries(&path, true) {
                pending.push_back((path.join(name), index));
            }
        } else if part.contains(['*', '?', '[']) {
            let Some(pattern) = component_pattern(part) else {
                continue;
            };
            for name in view.entries(&path, true) {
                if pattern.is_match(&name) {
                    pending.push_back((path.join(name), index + 1));
                }
            }
        } else {
            pending.push_back((path.join(part), index + 1));
        }
    }
    result
}

fn component_pattern(pattern: &str) -> Option<regex::Regex> {
    let mut expression = String::from("^");
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => expression.push_str(".*"),
            '?' => expression.push('.'),
            '[' => {
                expression.push('[');
                if chars.peek() == Some(&'!') {
                    chars.next();
                    expression.push('^');
                }
                for c in chars.by_ref() {
                    expression.push(c);
                    if c == ']' {
                        break;
                    }
                }
            }
            _ => expression.push_str(&regex::escape(&c.to_string())),
        }
    }
    expression.push('$');
    regex::RegexBuilder::new(&expression)
        .size_limit(64 * 1024)
        .build()
        .ok()
}

#[cfg(test)]
mod tests;
