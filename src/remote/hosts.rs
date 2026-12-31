//! In-memory projection of remote hosts and their read-only session state.
//!
//! This is intentionally independent of GPUI and the local Store. Remote IDs can
//! overlap local IDs, so callers must always address a session through HostId.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
pub(crate) struct HostId(pub String);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RemoteSessionId {
    pub host: HostId,
    pub session: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HostProfile {
    pub id: HostId,
    pub name: String,
    pub origin: String,
    pub transport: super::client::Transport,
    pub credential_id: String,
}

impl From<&HostProfile> for super::client::HostConfig {
    fn from(profile: &HostProfile) -> Self {
        Self {
            id: profile.id.0.clone(),
            name: profile.name.clone(),
            origin: profile.origin.clone(),
            transport: profile.transport.clone(),
            credential_id: profile.credential_id.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HostStatus {
    Disconnected,
    Syncing,
    Ready,
    Stale,
    Failed(String),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RemoteSnapshot {
    pub system: Option<Value>,
    pub workspaces: Vec<Value>,
    pub sessions: BTreeMap<String, Vec<Value>>,
}

#[derive(Clone, Debug)]
pub(crate) struct RemoteHostState {
    pub profile: HostProfile,
    pub status: HostStatus,
    pub snapshot: RemoteSnapshot,
    pub epoch: Option<String>,
    pub error: Option<String>,
}

impl RemoteHostState {
    pub(crate) fn new(profile: HostProfile) -> Self {
        Self {
            profile,
            status: HostStatus::Disconnected,
            snapshot: RemoteSnapshot::default(),
            epoch: None,
            error: None,
        }
    }

    pub(crate) fn begin_sync(&mut self) {
        if self.snapshot.system.is_none() {
            self.status = HostStatus::Syncing;
        }
    }

    pub(crate) fn apply_system(&mut self, system: Value) -> bool {
        let epoch = system
            .get("host_epoch")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let changed = self.epoch.as_deref() != epoch.as_deref();
        if changed {
            self.snapshot = RemoteSnapshot::default();
        }
        self.epoch = epoch;
        self.snapshot.system = Some(system);
        self.status = HostStatus::Ready;
        self.error = None;
        changed
    }

    pub(crate) fn mark_failed(&mut self, error: impl Into<String>) {
        let error = error.into();
        self.status = if self.snapshot.system.is_some() {
            HostStatus::Stale
        } else {
            HostStatus::Failed(error.clone())
        };
        self.error = Some(error);
    }
}

#[derive(Default)]
pub(crate) struct RemoteHostManager {
    pub(crate) hosts: BTreeMap<HostId, RemoteHostState>,
    jobs: HashMap<HostId, mpsc::Receiver<Result<RemoteHostState, String>>>,
    next_sync: HashMap<HostId, Instant>,
}

impl RemoteHostManager {
    pub(crate) fn add(&mut self, profile: HostProfile) {
        self.hosts
            .entry(profile.id.clone())
            .or_insert_with(|| RemoteHostState::new(profile));
    }

    pub(crate) fn remove(&mut self, id: &HostId) {
        self.jobs.remove(id);
        self.next_sync.remove(id);
        self.hosts.remove(id);
    }

    pub(crate) fn start_sync(&mut self, saved: &super::host_store::SavedHost) -> bool {
        let id = &saved.profile.id;
        if self.jobs.contains_key(id) {
            return false;
        }
        let Some(state) = self.hosts.get(id).cloned() else {
            return false;
        };
        let saved = saved.clone();
        let (sender, receiver) = mpsc::channel();
        self.jobs.insert(id.clone(), receiver);
        self.hosts.get_mut(id).unwrap().begin_sync();
        thread::spawn(move || {
            let result = (|| {
                let token = saved.token()?;
                let client = saved.client().map_err(|error| error.to_string())?;
                client
                    .sync_readonly(&token, state)
                    .map_err(|error| error.to_string())
            })();
            let _ = sender.send(result);
        });
        true
    }

    /// Applies completed network jobs without blocking the UI thread.
    pub(crate) fn poll(&mut self, saved: &[super::host_store::SavedHost]) -> bool {
        let completed: Vec<_> = self
            .jobs
            .iter()
            .filter_map(|(id, receiver)| match receiver.try_recv() {
                Ok(result) => Some((id.clone(), result)),
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some((id.clone(), Err("Remote worker stopped.".into())))
                }
                Err(mpsc::TryRecvError::Empty) => None,
            })
            .collect();
        let mut changed = !completed.is_empty();
        for (id, result) in completed {
            self.jobs.remove(&id);
            self.next_sync.insert(
                id.clone(),
                Instant::now() + Duration::from_secs(if result.is_ok() { 5 } else { 15 }),
            );
            if let Some(state) = self.hosts.get_mut(&id) {
                match result {
                    Ok(next) => *state = next,
                    Err(error) => state.mark_failed(error),
                }
            }
        }
        for host in saved {
            if self
                .next_sync
                .get(&host.profile.id)
                .is_none_or(|next| *next <= Instant::now())
            {
                changed |= self.start_sync(host);
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> HostProfile {
        HostProfile {
            id: HostId("work".into()),
            name: "Work PC".into(),
            origin: "http://192.168.1.10:47831".into(),
            transport: super::super::client::Transport::Lan,
            credential_id: "remote-work".into(),
        }
    }

    #[test]
    fn remote_ids_are_scoped_by_host() {
        let a = RemoteSessionId {
            host: HostId("a".into()),
            session: "1".into(),
        };
        let b = RemoteSessionId {
            host: HostId("b".into()),
            session: "1".into(),
        };
        assert_ne!(a, b);
    }

    #[test]
    fn epoch_change_is_reported_and_snapshot_is_updated() {
        let mut state = RemoteHostState::new(profile());
        assert!(state.apply_system(serde_json::json!({"host_epoch": "one"})));
        assert!(!state.apply_system(serde_json::json!({"host_epoch": "one"})));
        assert!(state.apply_system(serde_json::json!({"host_epoch": "two"})));
        assert_eq!(state.status, HostStatus::Ready);
    }

    #[test]
    fn restart_clears_old_projection_and_failure_preserves_last_snapshot() {
        let mut state = RemoteHostState::new(profile());
        state.apply_system(serde_json::json!({"host_epoch": "one"}));
        state
            .snapshot
            .workspaces
            .push(serde_json::json!({"id": "w1"}));
        state.mark_failed("offline");
        assert_eq!(state.status, HostStatus::Stale);
        assert_eq!(state.snapshot.workspaces.len(), 1);
        state.apply_system(serde_json::json!({"host_epoch": "two"}));
        assert!(state.snapshot.workspaces.is_empty());
        assert!(state.error.is_none());
    }

    #[test]
    fn removed_hosts_ignore_late_results_and_disconnected_workers_can_retry() {
        let mut manager = RemoteHostManager::default();
        let profile = profile();
        let id = profile.id.clone();
        manager.add(profile.clone());
        let (sender, receiver) = mpsc::channel();
        manager.jobs.insert(id.clone(), receiver);
        manager.remove(&id);
        manager.add(profile);
        assert!(sender.send(Ok(manager.hosts[&id].clone())).is_err());
        assert!(!manager.poll(&[]));
        assert_eq!(manager.hosts[&id].status, HostStatus::Disconnected);
        let (sender, receiver) = mpsc::channel();
        manager.jobs.insert(id.clone(), receiver);
        drop(sender);
        assert!(manager.poll(&[]));
        assert!(manager.jobs.is_empty());
        assert!(matches!(manager.hosts[&id].status, HostStatus::Failed(_)));
    }
}
