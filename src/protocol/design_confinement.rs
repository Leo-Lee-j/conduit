//! Design conversations have full working access inside their application-managed
//! execution directory only. The source workspace stays readable as reference
//! context; writes elsewhere are declined. Commands whose writes cannot be
//! verified (Bash and similar) are left to the user's approval.
use super::{Approval, ApprovalKind, is_web_tool_name, text};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

const CLAUDE_EDIT_TOOLS: &[&str] = &["Edit", "MultiEdit", "Write", "NotebookEdit"];
const CLAUDE_READ_TOOLS: &[&str] = &["Read", "Glob", "Grep", "LS", "NotebookRead"];

/// Some settles a Claude gate automatically; None shows it to the user.
pub(super) fn claude_decision(cwd: &str, approval: &Approval) -> Option<bool> {
    if approval.kind != ApprovalKind::ClaudeTool {
        return None;
    }
    let request = serde_json::from_str::<Value>(&approval.detail).ok()?;
    let tool = text(&request, "tool_name");
    if CLAUDE_EDIT_TOOLS.contains(&tool) {
        let target = ["file_path", "notebook_path"]
            .iter()
            .find_map(|key| approval.input.get(*key).and_then(Value::as_str))
            .unwrap_or_default();
        Some(approval.allow_once && inside(Path::new(cwd), target))
    } else if CLAUDE_READ_TOOLS.contains(&tool) || is_web_tool_name(tool) {
        Some(approval.allow_once)
    } else {
        None
    }
}

/// True only when `requested` (relative paths resolve against `root`) stays
/// inside `root` after lexical normalization and link resolution.
pub(super) fn inside(root: &Path, requested: &str) -> bool {
    if requested.trim().is_empty() {
        return false;
    }
    let Ok(root) = std::fs::canonicalize(root) else {
        return false;
    };
    let requested = Path::new(requested);
    let joined = if requested.is_absolute() {
        requested.to_path_buf()
    } else {
        root.join(requested)
    };
    let mut normal = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normal.pop() {
                    return false;
                }
            }
            other => normal.push(other.as_os_str()),
        }
    }
    resolve_existing(&normal).is_some_and(|real| real.starts_with(&root))
}

/// Canonicalize the deepest existing ancestor so a link inside the root cannot
/// redirect a new file elsewhere; missing components are appended verbatim.
fn resolve_existing(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        match std::fs::canonicalize(current) {
            Ok(mut real) => {
                real.extend(missing.iter().rev().copied());
                return Some(real);
            }
            Err(_) => {
                missing.push(current.file_name()?);
                current = current.parent()?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{PermissionLevel, Provider};
    use crate::protocol::{Event, Protocol};
    use serde_json::json;

    fn fixture(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "conduit-design-confinement-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("working");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(base.join("source")).unwrap();
        (base, root)
    }

    #[test]
    fn writes_resolve_inside_the_execution_directory_only() {
        let (base, root) = fixture("paths");
        assert!(inside(&root, "index.html"));
        assert!(inside(&root, "assets/new/a.css"));
        assert!(inside(&root, "./assets/../b.html"));
        assert!(inside(&root, &root.join("c.html").to_string_lossy()));
        assert!(!inside(&root, "../source/main.rs"));
        assert!(!inside(&root, "assets/../../source/main.rs"));
        assert!(!inside(
            &root,
            &base.join("source/main.rs").to_string_lossy()
        ));
        assert!(!inside(&root, ""));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn design_media_bridge_is_limited_to_writable_design_turns() {
        for provider in [Provider::Claude, Provider::Codex] {
            for native in [None, Some("resume".to_string())] {
                let route = crate::providers::RuntimeRoute {
                    design_server: Some(
                        json!({"command":"conduit","args":["--design-media-stdio","1000"],"env":{"CONDUIT_DESIGN_BRIDGE":"nonce"}}),
                    ),
                    ..Default::default()
                };
                assert!(!serde_json::to_string(&route).unwrap().contains("nonce"));
                let mut p = Protocol::new(provider, "C:/work".into(), "test".into(), native)
                    .with_options(Default::default(), route)
                    .with_permission(PermissionLevel::WorkspaceWrite);
                assert!(!p.args().join(" ").contains("conduit_design"));
                p = p.with_design_confinement(true);
                assert!(p.args().join(" ").contains("conduit_design"));
                p = p.with_permission(PermissionLevel::ReadOnly);
                p.enable_full_access();
                assert_eq!(p.permission, PermissionLevel::ReadOnly);
                assert!(!p.args().join(" ").contains("conduit_design"));
            }
        }
    }

    #[test]
    fn design_sessions_never_reach_full_access_or_outside_writes() {
        let (base, root) = fixture("protocol");
        let cwd = root.to_string_lossy().into_owned();
        let outside = base.join("source");
        let outside_text = crate::workspace_files::display_path(&outside);
        for provider in [Provider::Claude, Provider::Codex] {
            let mut protocol = Protocol::new(provider, cwd.clone(), "edit".into(), None)
                .with_permission(PermissionLevel::FullAccess)
                .with_additional_directories(vec![outside.clone()])
                .with_design_confinement(true);
            protocol.enable_full_access();
            assert_eq!(protocol.permission, PermissionLevel::WorkspaceWrite);
            if provider == Provider::Claude {
                let args = protocol.args();
                assert!(
                    args.windows(2)
                        .any(|pair| pair == ["--permission-mode", "acceptEdits"])
                );
                assert!(
                    !args
                        .iter()
                        .any(|arg| arg == "--dangerously-skip-permissions" || arg == "--add-dir")
                );
                for (tool, input, expected) in [
                    (
                        "Write",
                        json!({"file_path": root.join("index.html")}),
                        Some(true),
                    ),
                    ("Edit", json!({"file_path": "assets/a.css"}), Some(true)),
                    (
                        "Edit",
                        json!({"file_path": outside.join("main.rs")}),
                        Some(false),
                    ),
                    ("Write", json!({"file_path": "../source/x.rs"}), Some(false)),
                    (
                        "Read",
                        json!({"file_path": outside.join("main.rs")}),
                        Some(true),
                    ),
                    ("Bash", json!({"command": "npm run build"}), None),
                ] {
                    let step = protocol.accept(json!({"type":"control_request","request_id":tool,
                        "request":{"subtype":"can_use_tool","tool_name":tool,"input":input}}));
                    let Event::Approval(approval) = &step.events[0] else {
                        panic!("missing approval")
                    };
                    assert_eq!(
                        protocol.automatic_approval(approval),
                        expected,
                        "{tool} {input}"
                    );
                }
            } else {
                let start = protocol.accept(json!({"id":1,"result":{}}));
                let params = &start.writes[1]["params"];
                assert_eq!(params["sandbox"], "workspace-write");
                let roots = params["config"]["sandbox_workspace_write.writable_roots"]
                    .as_array()
                    .unwrap();
                assert!(!roots.contains(&json!(outside_text)));
                let turn = protocol.accept(json!({"id":2,"result":{"thread":{"id":"t"}}}));
                assert_eq!(
                    turn.writes[0]["params"]["sandboxPolicy"]["type"],
                    "workspaceWrite"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
