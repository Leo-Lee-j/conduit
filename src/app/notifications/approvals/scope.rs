//! Advisory path checks only. Run on the background executor, never during layout.
use super::{Approval, ApprovalKind};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Scope {
    Inside,
    Outside,
    #[default]
    Unknown,
}

const MAX_TARGETS: usize = 32;

#[derive(Default)]
pub(super) struct Targets {
    paths: Vec<String>,
    incomplete: bool,
}

impl Targets {
    fn list<'a>(&mut self, value: &'a Value, key: &str) -> &'a [Value] {
        match if value.is_array() && key == "changes" {
            Some(value)
        } else {
            value.get(key)
        } {
            Some(Value::Array(items)) => {
                self.incomplete |= items.len() > MAX_TARGETS;
                &items[..items.len().min(MAX_TARGETS)]
            }
            None | Some(Value::Null) => &[],
            _ => {
                self.incomplete = true;
                &[]
            }
        }
    }

    fn add(&mut self, value: &Value) {
        if let Some(s) = value.as_str()
            && !s.is_empty()
            && s.len() <= 4096
            && self.paths.len() < MAX_TARGETS
        {
            if !self.paths.iter().any(|path| path == s) {
                self.paths.push(s.to_owned());
            }
        } else {
            self.incomplete = true;
        }
    }

    pub(super) fn collect(approval: &Approval, details: &Value) -> Self {
        let mut targets = Self::default();
        let input = &approval.input;
        match approval.kind {
            ApprovalKind::ClaudeTool => {
                for field in ["file_path", "notebook_path", "path"] {
                    if let Some(path) = input.get(field) {
                        targets.add(path);
                    }
                }
            }
            ApprovalKind::FileChange => {
                for value in [input, &details["toolInput"]] {
                    for change in targets.list(value, "changes") {
                        targets.add(&change["path"]);
                        for key in ["move_path", "movePath"] {
                            for source in [change, &change["kind"]] {
                                if let Some(path) = source.get(key).filter(|v| !v.is_null()) {
                                    targets.add(path);
                                }
                            }
                        }
                    }
                    if let Some(root) = value.get("grantRoot").filter(|v| !v.is_null()) {
                        targets.add(root);
                    }
                }
            }
            ApprovalKind::OpenCodeTool | ApprovalKind::GeminiTool | ApprovalKind::QoderTool => {
                let call = &input["toolCall"];
                for location in targets.list(call, "locations") {
                    targets.add(&location["path"]);
                }
                for field in [
                    "path",
                    "file_path",
                    "filePath",
                    "source",
                    "destination",
                    "newPath",
                ] {
                    if let Some(path) = call["rawInput"].get(field) {
                        targets.add(path);
                    }
                }
                if call["kind"] == "move" && targets.paths.len() < 2 {
                    targets.incomplete = true;
                }
            }
            _ => {}
        }
        // An explicit working-directory override makes relative paths ambiguous.
        if [input, &details["toolInput"], &input["toolCall"]["rawInput"]]
            .iter()
            .any(|value| !value["cwd"].is_null() || !value["workdir"].is_null())
        {
            targets.paths.retain(|s| {
                let absolute = Path::new(s).is_absolute();
                targets.incomplete |= !absolute;
                absolute
            });
        }
        targets
    }

    pub(super) fn check(&self, directory: &Path) -> Scope {
        if self.paths.is_empty() || !directory.is_absolute() || !directory.is_dir() {
            return Scope::Unknown;
        }
        let Ok(root) = directory.canonicalize() else {
            return Scope::Unknown;
        };
        let mut unknown = self.incomplete;
        for target in &self.paths {
            match resolve(directory, target) {
                Some(path) if !path.starts_with(&root) => return Scope::Outside,
                Some(_) => {}
                None => unknown = true,
            }
        }
        if unknown {
            Scope::Unknown
        } else {
            Scope::Inside
        }
    }
}

// A missing leaf is normal for a new file. Resolve the deepest existing
// ancestor, but never walk past inaccessible entries or dangling links.
fn resolve(directory: &Path, target: &str) -> Option<PathBuf> {
    if target.trim() != target
        || target.starts_with('~')
        || target.contains(['*', '?', '$', '%', '\0'])
        || target.starts_with("\\\\")
        || target.starts_with("//")
        || target.contains("://")
    {
        return None;
    }
    let path = Path::new(target);
    if path.components().take(129).count() > 128 {
        return None;
    }
    if !path.is_absolute()
        && (path.has_root() || matches!(path.components().next(), Some(Component::Prefix(_))))
    {
        return None;
    }
    #[cfg(windows)]
    if path
        .components()
        .any(|c| matches!(c, Component::Normal(s) if s.to_string_lossy().contains(':')))
    {
        return None;
    }
    let mut current = if path.is_absolute() {
        PathBuf::new()
    } else {
        directory.to_owned()
    };
    let mut missing = false;
    for component in path.components() {
        match component {
            Component::CurDir => continue,
            Component::ParentDir => {
                if missing
                    || !current.is_dir()
                    || current.canonicalize().ok()?.parent()?
                        != current.parent()?.canonicalize().ok()?
                {
                    return None;
                }
                current.pop();
            }
            Component::Prefix(_) | Component::RootDir => current.push(component.as_os_str()),
            Component::Normal(name) => {
                current.push(name);
                if !missing {
                    match current.symlink_metadata() {
                        Ok(_) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                            let parent = current.parent()?;
                            if !parent.is_dir() {
                                return None;
                            }
                            current = parent.canonicalize().ok()?.join(name);
                            missing = true;
                        }
                        Err(_) => return None,
                    }
                }
            }
        }
    }
    if missing {
        Some(current)
    } else {
        current.canonicalize().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn approval_scope_checks_new_files_siblings_and_links() {
        let base = std::env::temp_dir().join(format!(
            "conduit-approval-paths-{}-{}",
            std::process::id(),
            crate::app::unix_now()
        ));
        let root = base.join("project");
        let sibling = base.join("project-copy");
        fs::create_dir(&base).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir(&sibling).unwrap();
        let scope = |paths: &[&str]| {
            Targets {
                paths: paths.iter().map(|s| s.to_string()).collect(),
                incomplete: false,
            }
            .check(&root)
        };
        assert_eq!(scope(&["src/../new/file.rs"]), Scope::Inside);
        assert_eq!(scope(&["../project-copy/file"]), Scope::Outside);
        assert_eq!(
            scope(&[sibling.join("file").to_str().unwrap()]),
            Scope::Outside
        );
        assert_eq!(
            scope(&["src/a", "$HOME/unknown", "../project-copy/file"]),
            Scope::Outside
        );
        assert_eq!(scope(&["src/a", "*.rs"]), Scope::Unknown);
        assert_eq!(scope(&[]), Scope::Unknown);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            assert_eq!(scope(&[r"C:relative"]), Scope::Unknown);
            assert_eq!(scope(&[r"\\server\share\file"]), Scope::Unknown);
            let other = if root.starts_with(r"C:\") {
                r"D:\"
            } else {
                r"C:\"
            };
            if Path::new(other).is_dir() {
                assert_eq!(scope(&[other]), Scope::Outside);
            }
            assert!(
                std::process::Command::new("cmd")
                    .args(["/D", "/C", "mklink", "/J"])
                    .arg(root.join("link"))
                    .arg(&sibling)
                    .creation_flags(0x08000000)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&sibling, root.join("link")).unwrap();
        assert_eq!(scope(&["link/new/file"]), Scope::Outside);
        fs::remove_dir(&sibling).unwrap();
        assert_eq!(scope(&["link/new/file"]), Scope::Unknown);
        #[cfg(windows)]
        fs::remove_dir(root.join("link")).unwrap();
        #[cfg(unix)]
        fs::remove_file(root.join("link")).unwrap();
        fs::remove_dir(root.join("src")).unwrap();
        fs::remove_dir(root).unwrap();
        fs::remove_dir(base).unwrap();
    }

    #[test]
    fn approval_scope_includes_rename_destinations_and_incomplete_requests() {
        let mut request = Approval {
            id: "a".into(),
            title: "test".into(),
            detail: String::new(),
            wire_id: Value::Null,
            input: json!({}),
            allow_once: true,
            kind: ApprovalKind::FileChange,
        };
        let root = std::env::temp_dir();
        let details = json!({"toolInput":{"changes":[{"path":"old","kind":{"type":"update","move_path":"../out"}}]}});
        assert_eq!(
            Targets::collect(&request, &details).check(&root),
            Scope::Outside
        );
        request.input = json!({"changes":[{"path":"old"}, {"kind":"delete"}]});
        assert_eq!(
            Targets::collect(&request, &Value::Null).check(&root),
            Scope::Unknown
        );
        for input in [
            json!({"changes":"invalid", "grantRoot":"src"}),
            json!({"cwd":"../another", "changes":[{"path":"src/file"}]}),
            json!({"changes":vec![json!({"path":"src/file"}); MAX_TARGETS + 1]}),
        ] {
            request.input = input;
            assert_eq!(
                Targets::collect(&request, &Value::Null).check(&root),
                Scope::Unknown
            );
        }
        request.kind = ApprovalKind::OpenCodeTool;
        request.input = json!({"toolCall":{"kind":"move","locations":[{"path":"old"}],"rawInput":{"path":"old"}}});
        assert_eq!(
            Targets::collect(&request, &Value::Null).check(&root),
            Scope::Unknown
        );
        request.input["toolCall"]["rawInput"]["destination"] = json!("../out");
        assert_eq!(
            Targets::collect(&request, &Value::Null).check(&root),
            Scope::Outside
        );
    }
}
