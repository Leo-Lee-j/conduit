//! Structured reports are suggestions tied to one immutable patch, never proof of correctness.
use super::follow_up::{Assessment, Brief, FollowUp, Reference, Reviewer, Verification};
use super::*;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_REPLY_BYTES: usize = 128 * 1024;
const MAX_REPORTS: usize = 50;
const MAX_PATCH_BYTES: usize = 4 * 1024 * 1024;
const MAX_FINDINGS: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Priority {
    P0,
    P1,
    P2,
    P3,
}

impl Priority {
    pub fn label(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::P0 => "review.priority.p0",
            Self::P1 => "review.priority.p1",
            Self::P2 => "review.priority.p2",
            Self::P3 => "review.priority.p3",
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Origin {
    pub review: String,
    pub session: u64,
    pub session_created_at: u64,
    pub message: String,
    pub priority: Priority,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<std::sync::Arc<super::evidence::Evidence>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<Reviewer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Reference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up_fingerprint: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rejection {
    Format,
    TooLarge,
    Snapshot,
    Finding(usize),
    Range(usize),
    Storage,
    Incomplete,
    NoReply,
    RequestChanged,
    VerificationChanged,
}

impl Rejection {
    pub fn label(&self) -> String {
        match self {
            Self::Finding(index) | Self::Range(index) => conduit::i18n::format(
                if matches!(self, Self::Finding(_)) {
                    "review.ai_bad_finding"
                } else {
                    "review.ai_bad_range"
                },
                &[("index", index.to_string())],
            ),
            _ => problem(match self {
                Self::Format => "review.ai_bad_format",
                Self::TooLarge => "review.ai_reply_limit",
                Self::Snapshot => "review.ai_snapshot_changed",
                Self::RequestChanged => "review.evidence_request_changed",
                Self::Storage => "review.storage_limit",
                Self::Incomplete => "review.ai_incomplete",
                Self::NoReply => "review.ai_no_reply",
                Self::VerificationChanged => "review.verify_changed",
                _ => unreachable!(),
            }),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub enum ReportState {
    #[default]
    Waiting,
    Rejected(Rejection),
    Imported(usize),
    NoFindings,
    Verified(usize),
}

impl ReportState {
    pub fn complete(&self) -> bool {
        matches!(
            self,
            Self::Imported(_) | Self::NoFindings | Self::Verified(_)
        )
    }
    pub fn label(&self) -> String {
        match self {
            Self::Waiting => problem("review.ai_waiting"),
            Self::Rejected(reason) => reason.label(),
            Self::Imported(count) => {
                conduit::i18n::format("review.ai_imported", &[("count", count.to_string())])
            }
            Self::NoFindings => problem("review.ai_no_findings"),
            Self::Verified(count) => {
                conduit::i18n::format("review.verify_recorded", &[("count", count.to_string())])
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Review {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic_rule: Option<u64>,
    pub key: String,
    pub session: u64,
    pub session_created_at: u64,
    pub target: Target,
    pub patch: String,
    pub fingerprint: String,
    pub state: ReportState,
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<std::sync::Arc<super::evidence::Evidence>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<Reviewer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<Brief>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_up: Option<FollowUp>,
    #[serde(skip)]
    pub check: super::evidence::Check,
}

impl Review {
    pub fn capture(target: Target, patch: &str) -> Result<Self, String> {
        if patch.is_empty() || patch.len() > MAX_FEEDBACK_BYTES {
            return Err(problem("review.patch_limit"));
        }
        static NONCE: AtomicU64 = AtomicU64::new(0);
        let nonce = NONCE.fetch_add(1, Ordering::Relaxed);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Ok(Self {
            automatic_rule: None,
            key: fingerprint(&format!("{}:{now}:{nonce}", std::process::id())),
            session: 0,
            session_created_at: 0,
            target,
            patch: patch.into(),
            fingerprint: fingerprint(patch),
            state: ReportState::Waiting,
            message: None,
            evidence: None,
            request_fingerprint: None,
            reviewer: None,
            brief: None,
            follow_up: None,
            check: Default::default(),
        })
    }

    pub fn instructions(&self) -> String {
        let mut example = serde_json::json!({
            "version": if self.follow_up.is_some() { 3 } else if self.evidence.is_some() { 2 } else { 1 }, "review_id": self.key, "fingerprint": self.fingerprint,
            "findings": [{"path":self.target.path, "side":"new", "start_line":1, "end_line":1,
                "priority":"P1", "title":"...", "body":"..."}]
        });
        if let Some(evidence) = &self.evidence {
            example["evidence_fingerprint"] = serde_json::json!(evidence.fingerprint);
        }
        let mut context = String::new();
        if let Some(follow_up) = &self.follow_up {
            example["follow_up_fingerprint"] = serde_json::json!(follow_up.fingerprint());
            let key = match follow_up {
                FollowUp::CrossCheck(_) => "review.cross_prompt",
                FollowUp::Verify(findings) => {
                    example["assessments"] = serde_json::json!(findings.iter().map(|f| serde_json::json!({
                        "comment_id":f.id, "finding_fingerprint":f.fingerprint,
                        "repair_revision":f.repair.revision, "verdict":"uncertain", "rationale":"..."
                    })).collect::<Vec<_>>());
                    "review.verify_prompt"
                }
            };
            let linkage = serde_json::to_string_pretty(follow_up)
                .unwrap()
                .lines()
                .map(|line| format!("    {line}\n"))
                .collect::<String>();
            context = conduit::i18n::format(key, &[("linkage", linkage)]);
        }
        context.push_str(&conduit::i18n::format(
            "review.ai_format",
            &[("example", serde_json::to_string_pretty(&example).unwrap())],
        ));
        context
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    version: u32,
    review_id: String,
    fingerprint: String,
    #[serde(default)]
    evidence_fingerprint: Option<String>,
    #[serde(default)]
    follow_up_fingerprint: Option<String>,
    #[serde(default)]
    assessments: Vec<Assessment>,
    findings: Vec<Finding>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finding {
    path: String,
    side: WireSide,
    start_line: usize,
    end_line: usize,
    priority: Priority,
    title: String,
    body: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum WireSide {
    Old,
    New,
}

struct Candidate {
    anchor: Anchor,
    priority: Priority,
    title: String,
    body: String,
}

fn parse(review: &Review, text: &str) -> Result<(Vec<Candidate>, Vec<Assessment>), Rejection> {
    if text.len() > MAX_REPLY_BYTES {
        return Err(Rejection::TooLarge);
    }
    let trimmed = text.trim();
    // Accept a single full JSON response or a single fenced block. Do not search prose,
    // tool output or quoted code for fragments that merely resemble findings.
    let json = if trimmed.starts_with("```") {
        let (opening, rest) = trimmed.split_once('\n').ok_or(Rejection::Format)?;
        if !matches!(opening.trim_end(), "```json" | "```conduit-review" | "```") {
            return Err(Rejection::Format);
        }
        let (body, closing) = rest.rsplit_once('\n').ok_or(Rejection::Format)?;
        if closing.trim() != "```" {
            return Err(Rejection::Format);
        }
        body
    } else {
        trimmed
    };
    let report: Report = serde_json::from_str(json).map_err(|_| Rejection::Format)?;
    let evidence_matches = match &review.evidence {
        Some(evidence) => {
            report.version == if review.follow_up.is_some() { 3 } else { 2 }
                && report.evidence_fingerprint.as_deref() == Some(&evidence.fingerprint)
                && evidence.valid(&review.target, &review.fingerprint)
        }
        None => {
            report.version == 1
                && report.evidence_fingerprint.is_none()
                && review.follow_up.is_none()
        }
    };
    if !evidence_matches
        || report.follow_up_fingerprint != review.follow_up.as_ref().map(FollowUp::fingerprint)
        || report.review_id != review.key
        || report.fingerprint != review.fingerprint
        || fingerprint(&review.patch) != review.fingerprint
    {
        return Err(Rejection::Snapshot);
    }
    if report.findings.len() > MAX_FINDINGS {
        return Err(Rejection::TooLarge);
    }
    if let Some(FollowUp::CrossCheck(parent)) = &review.follow_up
        && review
            .reviewer
            .as_ref()
            .is_none_or(|r| r.provider == parent.reviewer.provider)
    {
        return Err(Rejection::Snapshot);
    }
    match &review.follow_up {
        Some(FollowUp::Verify(expected)) => {
            let mut seen = HashSet::new();
            if expected.is_empty()
                || expected.len() > MAX_FINDINGS
                || report.assessments.len() != expected.len()
                || report.assessments.iter().any(|assessment| {
                    !seen.insert(assessment.comment_id)
                        || assessment.rationale.trim().is_empty()
                        || assessment.rationale.len() > MAX_COMMENT_BYTES
                        || !expected.iter().any(|finding| {
                            finding.id == assessment.comment_id
                                && finding.fingerprint == assessment.finding_fingerprint
                                && finding.repair.revision == assessment.repair_revision
                        })
                })
            {
                return Err(Rejection::VerificationChanged);
            }
        }
        _ if !report.assessments.is_empty() => return Err(Rejection::Format),
        _ => {}
    }
    let mut result = Vec::new();
    let mut seen = HashSet::new();
    for (index, finding) in report.findings.into_iter().enumerate() {
        let index = index + 1;
        let title = finding.title.trim();
        let body = finding.body.trim();
        if finding.path != review.target.path
            || title.is_empty()
            || title.len() > 256
            || title.chars().any(char::is_control)
            || body.is_empty()
            || body.len() > MAX_COMMENT_BYTES
        {
            return Err(Rejection::Finding(index));
        }
        if finding.start_line == 0 || finding.start_line > finding.end_line {
            return Err(Rejection::Range(index));
        }
        let side = match finding.side {
            WireSide::Old => Side::Original,
            WireSide::New => Side::Modified,
        };
        let anchor = Anchor::capture(&review.patch, side, finding.start_line, finding.end_line)
            .map_err(|_| Rejection::Range(index))?;
        let identity = (
            matches!(side, Side::Original),
            anchor.start,
            anchor.end,
            finding.priority,
            title.to_owned(),
            body.to_owned(),
        );
        if seen.insert(identity) {
            result.push(Candidate {
                anchor,
                priority: finding.priority,
                title: title.into(),
                body: body.into(),
            });
        }
    }
    Ok((result, report.assessments))
}

impl Reviews {
    /// Ignore observations from removed/replaced reports and superseded background checks.
    pub fn finish_evidence_check(
        &mut self,
        key: &str,
        identity: &str,
        generation: u64,
        result: super::evidence::Checked,
        checked_at: u64,
    ) -> bool {
        let Some(review) = self.ai.iter_mut().find(|r| {
            r.key == key
                && r.check.running
                && r.check.generation == generation
                && r.evidence
                    .as_ref()
                    .is_some_and(|e| e.fingerprint == identity)
        }) else {
            return false;
        };
        review.check.running = false;
        review.check.result = Some(result.patch);
        review.check.worktree = result.worktree;
        review.check.checked_at = checked_at;
        true
    }

    pub fn can_capture_ai(&self, bytes: usize) -> Result<(), String> {
        let total = self
            .ai
            .iter()
            .try_fold(bytes, |sum, r| sum.checked_add(r.storage_bytes()));
        if self.ai.len() >= MAX_REPORTS || total.is_none_or(|total| total > MAX_PATCH_BYTES) {
            return Err(problem("review.ai_storage_limit"));
        }
        Ok(())
    }

    /// Validate the whole report and reserve IDs before writing any comment. Repeated delivery
    /// cannot duplicate findings, reopen resolved notes or change a viewed marker.
    pub fn accept_ai(
        &mut self,
        key: &str,
        message: Option<String>,
        reply: Result<&str, Rejection>,
    ) -> Option<String> {
        let position = self
            .ai
            .iter()
            .position(|r| r.key == key && !r.state.complete())?;
        let review = &self.ai[position];
        let candidates = reply.and_then(|text| parse(review, text));
        let candidates = candidates.and_then(|(candidates, assessments)| {
            if let Some(FollowUp::Verify(findings)) = &review.follow_up {
                for finding in findings {
                    let note = self
                        .comments
                        .iter()
                        .find(|c| c.id == finding.id && c.target == review.target)
                        .ok_or(Rejection::VerificationChanged)?;
                    if note.finding_fingerprint() != finding.fingerprint
                        || note.repair.as_ref() != Some(&finding.repair)
                    {
                        return Err(Rejection::VerificationChanged);
                    }
                    if note.verifications.len() >= super::follow_up::MAX_VERIFICATIONS {
                        return Err(Rejection::Storage);
                    }
                }
            }
            let last = self
                .comments
                .iter()
                .map(|c| c.id)
                .max()
                .unwrap_or(0)
                .max(self.next_id);
            if self.comments.len().saturating_add(candidates.len()) > MAX_COMMENTS
                || last.checked_add(candidates.len() as u64).is_none()
            {
                return Err(Rejection::Storage);
            }
            Ok((candidates, assessments, last))
        });
        let state = match candidates {
            Err(reason) => ReportState::Rejected(reason),
            Ok((candidates, assessments, mut last)) => {
                let verified = assessments.len();
                if let Some(FollowUp::Verify(findings)) = &review.follow_up {
                    for assessment in assessments {
                        let finding = findings
                            .iter()
                            .find(|f| f.id == assessment.comment_id)
                            .unwrap();
                        let note = self
                            .comments
                            .iter_mut()
                            .find(|c| c.id == finding.id)
                            .unwrap();
                        note.verifications.push(Verification {
                            review: review.key.clone(),
                            session: review.session,
                            session_created_at: review.session_created_at,
                            message: message.clone().unwrap_or_default(),
                            request_fingerprint: review.request_fingerprint.clone(),
                            follow_up_fingerprint: review.follow_up.as_ref().unwrap().fingerprint(),
                            reviewer: review.reviewer.clone(),
                            evidence: review.evidence.clone().expect("validated bound report"),
                            finding_fingerprint: finding.fingerprint.clone(),
                            repair: finding.repair.clone(),
                            verdict: assessment.verdict,
                            rationale: assessment.rationale.trim().into(),
                            recorded_at: super::evidence::now(),
                        });
                    }
                }
                let count = candidates.len();
                for candidate in candidates {
                    last += 1;
                    self.comments.push(Comment {
                        id: last,
                        target: review.target.clone(),
                        anchor: candidate.anchor,
                        text: candidate.body,
                        status: Status::NeedsReview,
                        ai: Some(Origin {
                            review: review.key.clone(),
                            session: review.session,
                            session_created_at: review.session_created_at,
                            message: message.clone().unwrap_or_default(),
                            priority: candidate.priority,
                            title: candidate.title,
                            evidence: review.evidence.clone(),
                            request_fingerprint: review.request_fingerprint.clone(),
                            reviewer: review.reviewer.clone(),
                            parent: match &review.follow_up {
                                Some(FollowUp::CrossCheck(parent)) => Some(parent.clone()),
                                _ => None,
                            },
                            follow_up_fingerprint: review
                                .follow_up
                                .as_ref()
                                .map(FollowUp::fingerprint),
                        }),
                        repair: None,
                        verifications: Vec::new(),
                    });
                }
                self.next_id = last;
                if verified > 0 {
                    ReportState::Verified(verified)
                } else if count == 0 {
                    ReportState::NoFindings
                } else {
                    ReportState::Imported(count)
                }
            }
        };
        let label = state.label();
        self.ai[position].state = state;
        self.ai[position].message = message;
        Some(label)
    }
}

#[cfg(all(test, windows))]
mod live_tests;
#[cfg(test)]
mod tests;
