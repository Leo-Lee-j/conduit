//! Locally observed event boundaries, never provider-supplied snapshot claims.
use super::*;
use crate::git::observation::{Snapshot, Unavailable};
use std::{
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};

const MAX_OBSERVATIONS: usize = 16;
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ledger {
    records: Vec<Observation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Observation {
    pub message: String,
    pub input: String,
    pub result: Option<String>,
    pub running: Option<Capture>,
    pub completed: Option<Capture>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capture {
    pub event_at_ms: u64,
    pub started_at_ms: Option<u64>,
    pub finished_at_ms: Option<u64>,
    /// None also represents a pending observation interrupted by application exit.
    pub state: Option<Result<Snapshot, Unavailable>>,
}

#[derive(Clone, Debug)]
pub struct Ticket {
    message: String,
    input: String,
    result: Option<String>,
    event_at_ms: u64,
    pub cwd: String,
}

pub struct Permit;
impl Permit {
    pub fn acquire() -> Option<Self> {
        ACTIVE
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < 2).then_some(n + 1)
            })
            .ok()
            .map(|_| Self)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

impl Ledger {
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Called only for a live tool event. Imports cannot invent observations.
    pub fn reserve(&mut self, item: &ChatItem, provider: Provider) -> Option<Ticket> {
        if provider != Provider::Codex
            || item.kind != ItemKind::Tool
            || item.key.is_empty()
            || item.key.len() > 512
            || item.input.len().saturating_add(item.detail.len()) > MAX_PAYLOAD_BYTES
            || item
                .approval
                .as_ref()
                .is_some_and(|a| a.status != ApprovalStatus::Allowed)
        {
            return None;
        }
        let input = command_input(item, provider)?;
        let command = input.get("command")?.as_str()?;
        if command != item.text || command.trim().is_empty() || command.len() > MAX_COMMAND_BYTES {
            return None;
        }
        let cwd = input.get("cwd")?.as_str()?;
        if cwd.is_empty() || cwd.len() > 1024 {
            return None;
        }
        let result = match item.status {
            ToolStatus::Running => None,
            ToolStatus::Completed | ToolStatus::Failed => {
                Some(Execution::capture(item, &input, provider)?.result_fingerprint)
            }
            _ => return None,
        };
        let input = fingerprint(&item.input);
        let index = self.records.iter().position(|r| r.message == item.key);
        let index = match index {
            Some(index) => index,
            None => {
                if self.records.len() >= MAX_OBSERVATIONS {
                    self.records.remove(0);
                }
                self.records.push(Observation {
                    message: item.key.clone(),
                    input: input.clone(),
                    result: None,
                    running: None,
                    completed: None,
                });
                self.records.len() - 1
            }
        };
        let record = &mut self.records[index];
        // No rebinding an existing key to a changed input/result. Later edits
        // make the observation unavailable to evidence capture instead.
        if record.input != input || record.result.is_some() {
            return None;
        }
        let phase = if result.is_some() {
            &mut record.completed
        } else {
            &mut record.running
        };
        if phase.is_some() {
            return None;
        }
        let event_at_ms = now_ms();
        *phase = Some(Capture {
            event_at_ms,
            started_at_ms: None,
            finished_at_ms: None,
            state: None,
        });
        record.result = result.clone();
        Some(Ticket {
            message: item.key.clone(),
            input,
            result,
            event_at_ms,
            cwd: cwd.into(),
        })
    }

    pub fn finish(&mut self, ticket: &Ticket, capture: Capture) -> bool {
        if capture.event_at_ms != ticket.event_at_ms || capture.state.is_none() {
            return false;
        }
        let Some(record) = self
            .records
            .iter_mut()
            .find(|r| r.message == ticket.message && r.input == ticket.input)
        else {
            return false;
        };
        let slot = if ticket.result.is_some() {
            if record.result != ticket.result {
                return false;
            }
            &mut record.completed
        } else {
            &mut record.running
        };
        if slot
            .as_ref()
            .is_none_or(|c| c.event_at_ms != ticket.event_at_ms || c.state.is_some())
        {
            return false;
        }
        *slot = Some(capture);
        true
    }

    pub fn for_execution(&self, execution: &Execution) -> Option<&Observation> {
        self.records.iter().find(|r| {
            r.message == execution.message
                && r.input == execution.input_fingerprint
                && r.result.as_ref() == Some(&execution.result_fingerprint)
        })
    }
}

impl Ticket {
    pub fn matches(&self, session: &SessionRecord) -> bool {
        let mut items = session.messages.iter().filter(|m| m.key == self.message);
        let Some(item) = items.next() else {
            return false;
        };
        items.next().is_none()
            && item.kind == ItemKind::Tool
            && item.input.len() <= MAX_PAYLOAD_BYTES
            && fingerprint(&item.input) == self.input
            && self.result.as_ref().is_none_or(|r| {
                item.detail.len() <= MAX_PAYLOAD_BYTES && fingerprint(&item.detail) == *r
            })
    }

    pub fn capture(&self, workspace: &Path, permit: Option<Permit>) -> Capture {
        let started_at_ms = now_ms();
        let state = match permit {
            Some(_permit) => crate::git::observation::read(workspace, Path::new(&self.cwd)),
            None => Err(Unavailable::Busy),
        };
        Capture {
            event_at_ms: self.event_at_ms,
            started_at_ms: Some(started_at_ms),
            finished_at_ms: Some(now_ms()),
            state: Some(state),
        }
    }
}

impl Observation {
    pub fn comparison_label(&self) -> &'static str {
        let ordered = |c: &Capture| {
            c.started_at_ms
                .zip(c.finished_at_ms)
                .is_some_and(|(start, end)| c.event_at_ms <= start && start <= end)
        };
        let key = match (&self.running, &self.completed) {
            (Some(a), Some(b))
                if ordered(a)
                    && ordered(b)
                    && a.finished_at_ms
                        .zip(b.started_at_ms)
                        .is_some_and(|(end, start)| end <= start && end < b.event_at_ms) =>
            {
                match (&a.state, &b.state) {
                    (Some(Ok(a)), Some(Ok(b))) if a == b => "review.snapshot_same",
                    (Some(Ok(_)), Some(Ok(_))) => "review.snapshot_changed",
                    _ => "review.snapshot_incomplete",
                }
            }
            _ => "review.snapshot_incomplete",
        };
        conduit::i18n::text_static(key)
    }
}

#[cfg(test)]
mod tests;
