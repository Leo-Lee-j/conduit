//! A pairing's workspace grant is immutable; changing it requires a new pairing.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum WorkspaceScope {
    All {},
    Selected { ids: Vec<String> },
}

impl Default for WorkspaceScope {
    fn default() -> Self {
        Self::All {}
    }
}

impl WorkspaceScope {
    pub(crate) fn allows(&self, workspace: &str) -> bool {
        match self {
            Self::All {} => true,
            Self::Selected { ids } => ids.iter().any(|id| id == workspace),
        }
    }

    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::All {} => true,
            Self::Selected { ids } => {
                ids.len() <= 256
                    && ids.iter().enumerate().all(|(i, id)| {
                        id.len() == 66
                            && id.starts_with("w-")
                            && id[2..]
                                .bytes()
                                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                            && !ids[..i].contains(id)
                    })
            }
        }
    }

    pub(crate) fn empty(&self) -> bool {
        matches!(self, Self::Selected { ids } if ids.is_empty())
    }

    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::All {} => "all_workspaces",
            Self::Selected { .. } => "selected_workspaces",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_scope_rejects_malformed_and_duplicate_ids_and_never_expands_selection() {
        let a = format!("w-{}", "a".repeat(64));
        let b = format!("w-{}", "b".repeat(64));
        let selected = WorkspaceScope::Selected {
            ids: vec![a.clone()],
        };
        assert!(selected.valid() && selected.allows(&a) && !selected.allows(&b));
        for ids in [
            vec![a.clone(), a],
            vec!["workspace".into()],
            vec![format!("w-{}", "A".repeat(64))],
            vec![b; 257],
        ] {
            assert!(!WorkspaceScope::Selected { ids }.valid());
        }
        for value in [
            serde_json::json!(null),
            serde_json::json!({"kind":"selected"}),
            serde_json::json!({"kind":"all","ids":[]}),
            serde_json::json!({"kind":"unknown"}),
        ] {
            assert!(serde_json::from_value::<WorkspaceScope>(value).is_err());
        }
        let empty = WorkspaceScope::Selected { ids: vec![] };
        assert!(empty.valid() && empty.empty() && !empty.allows("anything"));
    }
}
