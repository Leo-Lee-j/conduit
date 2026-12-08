//! Explicit repair claims and model opinions remain separate from human resolution.
use super::{
    Comment, Reviews, Status, Target, ai::Review, evidence::Evidence, fingerprint, problem,
};
use crate::domain::Provider;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub const MAX_VERIFICATIONS: usize = 20;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reviewer {
    pub provider: Provider,
    /// Session configuration at completion, not an attestation from the model service.
    pub model: Option<String>,
}

impl Reviewer {
    pub fn label(&self) -> String {
        format!(
            "{} / {}",
            self.provider.label(),
            self.model.as_deref().unwrap_or("default")
        )
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Brief {
    pub text: String,
    pub fingerprint: String,
}

impl Brief {
    pub fn new(text: String) -> Self {
        Self {
            fingerprint: fingerprint(&text),
            text,
        }
    }

    pub fn valid(&self) -> bool {
        self.text.len() <= super::MAX_FEEDBACK_BYTES && fingerprint(&self.text) == self.fingerprint
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Reference {
    pub key: String,
    pub session: u64,
    pub created_at: u64,
    pub reviewer: Reviewer,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repair {
    pub revision: u64,
    pub session: u64,
    pub session_created_at: u64,
    pub prepared_at: u64,
    pub reported_at: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FindingSnapshot {
    pub id: u64,
    pub fingerprint: String,
    pub repair: Repair,
    pub text: String,
    pub anchor: super::Anchor,
    pub origin: Option<super::ai::Origin>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum FollowUp {
    CrossCheck(Reference),
    Verify(Vec<FindingSnapshot>),
}

impl FollowUp {
    pub fn fingerprint(&self) -> String {
        fingerprint(&serde_json::to_string(self).expect("serializable review linkage"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Fixed,
    StillPresent,
    Uncertain,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::Fixed => "review.verify_fixed",
            Self::StillPresent => "review.verify_present",
            Self::Uncertain => "review.verify_uncertain",
        })
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assessment {
    pub comment_id: u64,
    pub finding_fingerprint: String,
    pub repair_revision: u64,
    pub verdict: Verdict,
    pub rationale: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Verification {
    pub review: String,
    pub session: u64,
    pub session_created_at: u64,
    pub message: String,
    pub request_fingerprint: Option<String>,
    pub follow_up_fingerprint: String,
    pub reviewer: Option<Reviewer>,
    pub evidence: Arc<Evidence>,
    pub finding_fingerprint: String,
    pub repair: Repair,
    pub verdict: Verdict,
    pub rationale: String,
    pub recorded_at: u64,
}

impl Comment {
    pub fn finding_fingerprint(&self) -> String {
        fingerprint(
            &serde_json::to_string(&(&self.target, &self.anchor, &self.text, &self.ai))
                .expect("serializable finding"),
        )
    }

    pub fn verification_current(&self, record: &Verification) -> bool {
        self.finding_fingerprint() == record.finding_fingerprint
            && self.repair.as_ref() == Some(&record.repair)
    }
}

impl Review {
    pub fn storage_bytes(&self) -> usize {
        self.patch
            .len()
            .saturating_add(self.brief.as_ref().map_or(0, |b| b.text.len()))
            .saturating_add(self.evidence.as_ref().map_or(0, |e| {
                serde_json::to_string(e).map_or(usize::MAX, |s| s.len())
            }))
            .saturating_add(self.follow_up.as_ref().map_or(0, |f| {
                serde_json::to_string(f).map_or(usize::MAX, |s| s.len())
            }))
    }

    pub fn cross_check(&self, provider: Provider) -> Result<Self, String> {
        let reviewer = self
            .reviewer
            .as_ref()
            .filter(|r| r.provider != provider)
            .ok_or_else(|| problem("review.cross_unavailable"))?;
        let brief = self
            .brief
            .as_ref()
            .filter(|b| b.valid())
            .ok_or_else(|| problem("review.cross_unavailable"))?;
        if !self.state.complete()
            || matches!(self.follow_up, Some(FollowUp::Verify(_)))
            || !self
                .evidence
                .as_ref()
                .is_some_and(|e| e.valid(&self.target, &self.fingerprint))
            || fingerprint(&self.patch) != self.fingerprint
        {
            return Err(problem("review.cross_unavailable"));
        }
        let mut next = Self::capture(self.target.clone(), &self.patch)?;
        next.evidence = self.evidence.clone();
        next.brief = Some(brief.clone());
        next.follow_up = Some(FollowUp::CrossCheck(Reference {
            key: self.key.clone(),
            session: self.session,
            created_at: self.session_created_at,
            reviewer: reviewer.clone(),
        }));
        Ok(next)
    }
}

impl Reviews {
    pub fn verification_targets(&self, target: &Target, ids: &[u64]) -> Result<FollowUp, String> {
        if ids.is_empty() || ids.len() > 100 {
            return Err(problem("review.verify_select"));
        }
        let mut findings = Vec::new();
        for id in ids {
            if findings.iter().any(|f: &FindingSnapshot| f.id == *id) {
                return Err(problem("review.verify_select"));
            }
            let note = self
                .comments
                .iter()
                .find(|c| {
                    c.id == *id
                        && &c.target == target
                        && !matches!(c.status, Status::Resolved | Status::Dismissed)
                })
                .ok_or_else(|| problem("review.verify_select"))?;
            let repair = note
                .repair
                .as_ref()
                .filter(|r| r.reported_at.is_some())
                .ok_or_else(|| problem("review.verify_select"))?;
            if note.verifications.len() >= MAX_VERIFICATIONS {
                return Err(problem("review.verify_storage"));
            }
            findings.push(FindingSnapshot {
                id: *id,
                fingerprint: note.finding_fingerprint(),
                repair: repair.clone(),
                text: note.display_text(),
                anchor: note.anchor.clone(),
                origin: note.ai.clone(),
            });
        }
        Ok(FollowUp::Verify(findings))
    }
}
