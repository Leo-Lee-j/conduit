use super::*;
use crate::remote::scope::WorkspaceScope;

impl ConduitApp {
    pub(super) fn remote_scope_session(
        &self,
        host: &Host,
        scope: &WorkspaceScope,
        id: u64,
    ) -> Result<(), Fault> {
        let (index, row) = self
            .session_control
            .locate(&self.store.workspaces, id)
            .ok_or_else(Fault::missing)?;
        let workspace = &self.store.workspaces[index];
        if workspace.sessions[row].is_subagent
            || !scope.allows(&workspace_id(host, &workspace.path))
        {
            return Err(Fault::missing());
        }
        Ok(())
    }

    pub(super) fn remote_scope_read(
        &self,
        host: &Host,
        scope: &WorkspaceScope,
        query: &Read,
    ) -> Result<(), Fault> {
        match query {
            Read::System
            | Read::Catalog { .. }
            | Read::Settings
            | Read::SessionDefaults(_)
            | Read::Providers { .. }
            | Read::Provider(_)
            | Read::Workspaces { .. } => Ok(()),
            Read::Sessions { workspace, .. } => {
                if scope.allows(workspace) {
                    Ok(())
                } else {
                    Err(Fault::missing())
                }
            }
            Read::Session(id)
            | Read::Models(id)
            | Read::Permission(id)
            | Read::Metadata(id)
            | Read::Approvals(id) => self.remote_scope_session(host, scope, *id),
            Read::Messages { session, .. } => self.remote_scope_session(host, scope, *session),
            Read::ToolDiff(target) => self.remote_scope_session(host, scope, target.session),
        }
    }

    pub(super) fn remote_scope_write(
        &self,
        host: &Host,
        scope: &WorkspaceScope,
        command: &Write,
    ) -> Result<(), Fault> {
        match command {
            Write::Settings { .. }
            | Write::SessionDefaults { .. }
            | Write::CreateProvider(_)
            | Write::PatchProvider { .. }
            | Write::DeleteProvider { .. } => Ok(()),
            Write::Create { workspace, .. } => {
                if scope.allows(workspace) {
                    Ok(())
                } else {
                    Err(Fault::missing())
                }
            }
            Write::Send { session, .. }
            | Write::Cancel { session, .. }
            | Write::Metadata { session, .. }
            | Write::Model { session, .. }
            | Write::Permission { session, .. }
            | Write::Approval { session, .. } => self.remote_scope_session(host, scope, *session),
        }
    }

    pub(super) fn remote_scope_notifications(&self, host: &Host, scope: &WorkspaceScope) -> Value {
        let mut value = self.remote.completions.snapshot();
        if let Some(items) = value["items"].as_array_mut() {
            items.retain(|item| {
                item["session"]
                    .as_str()
                    .and_then(|id| id.parse().ok())
                    .is_some_and(|id| self.remote_scope_session(host, scope, id).is_ok())
            });
        }
        value
    }
}

#[cfg(test)]
mod tests;
