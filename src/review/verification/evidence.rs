//! Immutable, bounded copies of historical runs included in review requests.
use super::{Ledger, Outcome, Record};
use crate::git::observation::Snapshot;
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, path::Path};

const MAX_RECORDS: usize = 2;
const MAX_BYTES: usize = 6 * 1024;
const MAX_OUTPUT: usize = 384;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Runs {
    pub records: Vec<BoundRun>,
    pub omitted: usize,
    pub pending: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BoundRun {
    /// Fingerprint of the complete stored record, before output summarization.
    pub fingerprint: String,
    pub record: Record,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
}

impl Runs {
    pub fn capture(ledger: &Ledger, workspace: &Path) -> Option<Self> {
        let candidates: Vec<_> = ledger
            .records()
            .iter()
            .filter(|r| r.workspace == workspace)
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let mut seen = HashSet::new();
        let mut duplicate = HashSet::new();
        for record in &candidates {
            if !seen.insert(&record.id) {
                duplicate.insert(&record.id);
            }
        }
        let mut runs = Self::default();
        for record in candidates.into_iter().rev() {
            if record.result.is_none() {
                runs.pending += 1;
                continue;
            }
            if duplicate.contains(&record.id) || runs.records.len() == MAX_RECORDS {
                runs.omitted += 1;
                continue;
            }
            let encoded = serde_json::to_vec(record).expect("serializable verification record");
            let mut bound = BoundRun {
                fingerprint: super::digest(&encoded),
                record: record.clone(),
                stdout_bytes: 0,
                stderr_bytes: 0,
            };
            let result = bound.record.result.as_mut().unwrap();
            bound.stdout_bytes = result.stdout.len();
            bound.stderr_bytes = result.stderr.len();
            result.output_truncated |= truncate(&mut result.stdout) | truncate(&mut result.stderr);
            runs.records.push(bound);
            if runs.bytes() > MAX_BYTES {
                runs.records.pop();
                runs.omitted += 1;
            }
        }
        // Final omission counters also count toward the serialized budget.
        while runs.bytes() > MAX_BYTES && !runs.records.is_empty() {
            runs.records.pop();
            runs.omitted += 1;
        }
        runs.records.reverse();
        Some(runs)
    }

    fn bytes(&self) -> usize {
        serde_json::to_vec(self).map_or(usize::MAX, |v| v.len())
    }
}

fn truncate(text: &mut String) -> bool {
    if text.len() <= MAX_OUTPUT {
        return false;
    }
    let mut end = MAX_OUTPUT;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applicability {
    Unknown,
    Changed,
    CopyChanged,
    Incomplete,
    Matches,
}

impl BoundRun {
    pub fn requirements_status(
        &self,
        binding: &crate::review::evidence::Binding,
    ) -> super::requirements::Status {
        if self.record.workspace != binding.target.workspace {
            return super::requirements::Status::Unknown;
        }
        self.record
            .requirements
            .as_ref()
            .map_or(super::requirements::Status::Unknown, |requirements| {
                requirements.status(binding.source.as_ref(), &binding.requirements)
            })
    }

    /// Only compares the complete worktree at the last explicit check. Neither
    /// a matching tree nor exit zero proves coverage of the patch or requirements.
    pub fn applicability(&self, current: Option<&Snapshot>) -> Applicability {
        self.record.applicability(current)
    }
}

impl Record {
    pub fn applicability(&self, current: Option<&Snapshot>) -> Applicability {
        let Some(result) = &self.result else {
            return Applicability::Incomplete;
        };
        let Some(before) = &result.snapshot else {
            return Applicability::Unknown;
        };
        let Some(current) = current else {
            return Applicability::Unknown;
        };
        if before != current {
            return Applicability::Changed;
        }
        if result.inputs_unchanged == Some(false) {
            return Applicability::CopyChanged;
        }
        if result.started_at_ms.is_none()
            || result.inputs.is_none()
            || result.inputs_unchanged != Some(true)
            || !matches!(result.outcome, Outcome::Exited(_))
            || result.cleanup_error.is_some()
        {
            return Applicability::Incomplete;
        }
        Applicability::Matches
    }
}

impl Applicability {
    pub fn label(self) -> String {
        conduit::i18n::text(match self {
            Self::Unknown => "review.controlled_binding_unknown",
            Self::Changed => "review.controlled_binding_changed",
            Self::CopyChanged => "review.controlled_binding_copy_changed",
            Self::Incomplete => "review.controlled_binding_incomplete",
            Self::Matches => "review.controlled_binding_matches",
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
