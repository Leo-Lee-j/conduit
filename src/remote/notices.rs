//! Bounded completion metadata and host-scoped notification observations.
use super::hosts::{HostId, HostStatus, RemoteHostState};
use crate::notifications::{Level, Notice, Source, Target};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

const MAX_COMPLETIONS: usize = 128;

#[derive(Serialize)]
struct Completion {
    sequence: u64,
    session: String,
    created_at: u64,
    run: String,
    outcome: &'static str,
}

#[derive(Default)]
pub(crate) struct CompletionLog {
    sequence: u64,
    items: VecDeque<Completion>,
}

impl CompletionLog {
    pub(crate) fn record(
        &mut self,
        session: u64,
        created_at: u64,
        run: &str,
        failed: bool,
        cancelled: bool,
    ) {
        self.sequence += 1;
        self.items.push_back(Completion {
            sequence: self.sequence,
            session: session.to_string(),
            created_at,
            run: run.chars().take(256).collect(),
            outcome: if cancelled {
                "cancelled"
            } else if failed {
                "failed"
            } else {
                "completed"
            },
        });
        while self.items.len() > MAX_COMPLETIONS {
            self.items.pop_front();
        }
    }

    pub(crate) fn snapshot(&self) -> Value {
        json!({"sequence": self.sequence, "items": self.items})
    }
}

pub(crate) struct Tracker {
    hosts: HashMap<HostId, Observation>,
    instance: String,
    next_waiting: u64,
}

impl Default for Tracker {
    fn default() -> Self {
        Self {
            hosts: HashMap::new(),
            instance: format!(
                "{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            ),
            next_waiting: 0,
        }
    }
}

struct Observation {
    epoch: String,
    sequence: Option<u64>,
    waiting: HashSet<String>,
}

#[derive(Default)]
pub(crate) struct Changes {
    pub notices: Vec<Notice>,
    pub active: HashSet<String>,
}

fn field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
}

fn key(host: &str, epoch: &str, session: &str, created: u64, run: &str, event: &str) -> String {
    // A typed tuple avoids separator collisions; hashing also bounds persisted
    // keys when remote ticket IDs contain characters that JSON must escape.
    let identity = json!([host, epoch, session, created, run, event]).to_string();
    format!("remote/{:x}", Sha256::digest(identity.as_bytes()))
}

fn notice(
    host: &RemoteHostState,
    epoch: &str,
    session: &Value,
    kind: &str,
    level: Level,
) -> Notice {
    Notice::new(
        Source::Remote,
        level,
        conduit::i18n::text(&format!("remote_desktop.notice_{kind}")),
        "",
    )
    .localized_message(conduit::i18n::Message::new(
        "remote_desktop.notice_location",
        &[
            ("host", host.profile.name.chars().take(80).collect()),
            (
                "session",
                session["title"]
                    .as_str()
                    .unwrap_or("?")
                    .chars()
                    .take(128)
                    .collect(),
            ),
        ],
    ))
    .target(Target::RemoteSession {
        host: host.profile.id.0.clone(),
        session: session["id"].as_str().unwrap().to_owned(),
        epoch: epoch.to_owned(),
        created_at: session["created_at"].as_u64().unwrap(),
    })
}

impl Tracker {
    pub(crate) fn observe(&mut self, hosts: &BTreeMap<HostId, RemoteHostState>) -> Changes {
        self.hosts.retain(|id, _| hosts.contains_key(id));
        let mut changes = Changes::default();
        for (id, host) in hosts {
            if host.status != HostStatus::Ready {
                // Failure is not evidence that a pending request ended.
                continue;
            }
            let Some(epoch) = host
                .epoch
                .as_deref()
                .filter(|e| !e.is_empty() && e.len() <= 256)
            else {
                self.hosts.remove(id);
                continue;
            };
            if self.hosts.get(id).is_some_and(|old| old.epoch != epoch) {
                self.hosts.remove(id);
            }
            let old = self.hosts.entry(id.clone()).or_insert_with(|| Observation {
                epoch: epoch.into(),
                sequence: None,
                waiting: HashSet::new(),
            });
            let sessions: HashMap<_, _> = host
                .snapshot
                .sessions
                .values()
                .flatten()
                .filter_map(|session| {
                    Some((
                        (field(session, "id")?, session["created_at"].as_u64()?),
                        session,
                    ))
                })
                .collect();
            let mut waiting = HashSet::new();
            for ((sid, created), session) in &sessions {
                let Some(kind @ ("waiting_input" | "waiting_approval")) = session["state"].as_str()
                else {
                    continue;
                };
                let (Some(run), Some(ticket)) = (
                    field(session, "run_id"),
                    field(&session["pending_request"], "ticket"),
                ) else {
                    continue;
                };
                let binding = key(
                    &id.0,
                    epoch,
                    sid,
                    *created,
                    run,
                    &format!("waiting/{ticket}"),
                );
                if !old.waiting.contains(&binding) {
                    self.next_waiting += 1;
                    changes.notices.push(
                        notice(host, epoch, session, kind, Level::Warning)
                            .key(&binding, format!("{}-{}", self.instance, self.next_waiting))
                            .active(),
                    );
                }
                waiting.insert(binding);
            }
            old.waiting = waiting;
            if let Some(feed) = host
                .snapshot
                .system
                .as_ref()
                .and_then(|s| s.get("notifications"))
                && let (Some(sequence), Some(items)) =
                    (feed["sequence"].as_u64(), feed["items"].as_array())
                && items.len() <= MAX_COMPLETIONS
            {
                if let Some(previous) = old.sequence.filter(|previous| *previous <= sequence) {
                    for item in items {
                        let Some(seq) = item["sequence"]
                            .as_u64()
                            .filter(|seq| *seq > previous && *seq <= sequence)
                        else {
                            continue;
                        };
                        let (Some(sid), Some(created), Some(run)) = (
                            field(item, "session"),
                            item["created_at"].as_u64(),
                            field(item, "run"),
                        ) else {
                            continue;
                        };
                        let Some(session) = sessions.get(&(sid, created)) else {
                            continue;
                        };
                        let (kind, level) = match item["outcome"].as_str() {
                            Some("completed") => ("completed", Level::Success),
                            Some("failed") => ("failed", Level::Error),
                            Some("cancelled") => ("cancelled", Level::Info),
                            _ => continue,
                        };
                        changes
                            .notices
                            .push(notice(host, epoch, session, kind, level).key(
                                key(&id.0, epoch, sid, created, run, "finished"),
                                seq.to_string(),
                            ));
                    }
                }
                // First synchronization and a new host epoch establish a silent baseline.
                old.sequence = Some(old.sequence.unwrap_or(0).max(sequence));
            }
        }
        changes.active.extend(
            self.hosts
                .values()
                .flat_map(|host| host.waiting.iter().cloned()),
        );
        changes
    }
}

#[cfg(test)]
mod tests;
