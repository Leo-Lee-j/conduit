use super::*;
use crate::notifications::{Lifecycle, Source, Target};

impl ConduitApp {
    pub(super) fn poll_remote_notifications(&mut self, cx: &mut Context<Self>) {
        let changes = self
            .remote
            .desktop
            .notices
            .observe(&self.remote.hosts.hosts);
        let ended: Vec<_> = self
            .notifications
            .center
            .records()
            .iter()
            .filter(|record| {
                record.source == Source::Remote && record.lifecycle == Lifecycle::Active
            })
            .filter_map(|record| record.key.as_ref())
            .filter(|key| !changes.active.contains(*key))
            .cloned()
            .collect();
        for key in ended {
            self.resolve_notification(&key, cx);
        }
        for notice in changes.notices {
            self.notify_user(notice, cx);
        }
    }

    fn remote_notification_target(&self, target: &Target) -> Option<RemoteSessionId> {
        let Target::RemoteSession {
            host,
            session,
            epoch,
            created_at,
        } = target
        else {
            return None;
        };
        let id = HostId(host.clone());
        let state = self.remote.hosts.hosts.get(&id)?;
        if state.status != HostStatus::Ready
            || state.epoch.as_ref() != Some(epoch)
            || !self
                .remote
                .desktop
                .store
                .hosts
                .iter()
                .any(|saved| saved.profile == state.profile)
            || !state.snapshot.sessions.values().flatten().any(|item| {
                item["id"].as_str() == Some(session.as_str())
                    && item["created_at"].as_u64() == Some(*created_at)
            })
        {
            return None;
        }
        Some(RemoteSessionId {
            host: id,
            session: session.clone(),
        })
    }

    pub(in crate::app) fn open_remote_notification(
        &mut self,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(target) = self.remote_notification_target(target) else {
            return false;
        };
        window.close_all_dialogs(cx);
        if self.settings_ui.open {
            self.close_settings(window, cx);
        }
        self.open_remote_session(&target, window, cx);
        true
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
