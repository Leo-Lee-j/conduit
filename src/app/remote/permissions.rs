//! Session execution policy, independent of the paired device's control grant.
use super::*;

impl ConduitApp {
    fn remote_permission_version(&self, host: &Host, session: &SessionRecord) -> String {
        use std::hash::{Hash, Hasher};
        let mut hash = std::hash::DefaultHasher::new();
        serde_json::to_string(&(
            session.permission,
            self.store.media.policy(session.id).read_only,
            session.provider,
            session.archived,
            self.store.design.conversation_owner(session.id).is_some(),
            self.session_control.revision(session.id),
        ))
        .expect("session permission is serializable")
        .hash(&mut hash);
        version(host, session.id, hash.finish())
    }

    fn remote_permission_idle(&self, id: u64) -> bool {
        !self.session_busy(id)
            && !self.remote_external_blocked(id)
            && !self.session_fork_pending(id)
            && !self.queued_messages.contains_key(&id)
            && !self.session_control.queue_saves.contains_key(&id)
            && !self
                .remote
                .pending
                .iter()
                .any(|pending| pending.change.id() == Some(id))
    }

    pub(in crate::app) fn remote_permission_save_pending(&self, id: u64) -> bool {
        self.remote.pending.iter().any(|pending|
            matches!(pending.change, SavedChange::Permission { id: target, .. } if target == id))
    }

    pub(in crate::app) fn supersede_remote_permission_save(&mut self, id: u64) {
        for pending in &mut self.remote.pending {
            if let SavedChange::Permission {
                id: target,
                superseded,
                ..
            } = &mut pending.change
                && *target == id
            {
                *superseded = true;
            }
        }
    }

    pub(super) fn remote_permission(&self, host: &Host, id: u64) -> Reply {
        let session = self.remote_target(id)?;
        let confined = self.store.design.conversation_owner(id).is_some();
        let choices = if confined {
            vec![self.store.media.policy(id).permission()]
        } else {
            vec![
                PermissionLevel::ReadOnly,
                PermissionLevel::WorkspaceWrite,
                PermissionLevel::FullAccess,
            ]
        };
        let descriptions: serde_json::Map<String, Value> = choices
            .iter()
            .map(|level| {
                (
                    serde_json::to_value(level)
                        .unwrap()
                        .as_str()
                        .unwrap()
                        .to_owned(),
                    json!(level.description_for(session.provider)),
                )
            })
            .collect();
        Ok(
            json!({"session_id":id.to_string(), "version":self.remote_permission_version(host, session),
            "engine":engine_id(session.provider),
            "permission":if confined { choices[0] } else { session.permission },
            "choices":choices, "descriptions":descriptions, "confined":confined,
            "can_change":self.remote_writable() && !confined && !session.archived && self.remote_permission_idle(id)}),
        )
    }

    pub(super) fn remote_set_permission(
        &mut self,
        host: &Host,
        operation: &str,
        id: u64,
        expected: &str,
        permission: PermissionLevel,
        cx: &mut Context<Self>,
    ) -> Result<(), Fault> {
        let session = self.remote_target(id)?;
        if expected != self.remote_permission_version(host, session) {
            return Err(stale());
        }
        if self.store.design.conversation_owner(id).is_some() {
            return Err(Fault::new(
                422,
                "permission_confined",
                "Design permissions can only be changed on the host.",
            ));
        }
        if session.archived || !self.remote_permission_idle(id) {
            return Err(Fault::conflict(
                "Restore the session and wait for running turns, queued messages and saves before changing execution permission.",
            ));
        }
        let before = session.permission;
        self.session_mut(id).ok_or_else(Fault::missing)?.permission = permission;
        self.session_control.changed(id);
        self.remote_save(
            host,
            operation,
            SavedChange::Permission {
                id,
                before,
                applied: permission,
                superseded: false,
            },
            cx,
        )?;
        cx.notify();
        Ok(())
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
