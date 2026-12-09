use super::*;
use serde_json::{Value, json};

const PATCH: &str = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -10,3 +10,4 @@\n keep\n-old\n+new\n+second\n end\n@@ -30 +31 @@\n-tail\n+last\n";

fn request() -> Review {
    let mut review = Review::capture(
        Target {
            workspace: PathBuf::from("C:/repo"),
            path: "a.rs".into(),
            source: "unstaged".into(),
        },
        PATCH,
    )
    .unwrap();
    review.session = 42;
    review.session_created_at = 123;
    review
}

fn finding() -> Value {
    json!({"path":"a.rs","side":"new","start_line":11,"end_line":12,
        "priority":"P1","title":"Check empty input","body":"Empty input can panic. Verify an empty-input case."})
}

fn report(review: &Review, findings: Vec<Value>) -> Value {
    json!({"version":1,"review_id":review.key,"fingerprint":review.fingerprint,"findings":findings})
}

fn bound_request() -> Review {
    let mut review = request();
    let source = crate::app::tests::session();
    let tasks = serde_json::from_value::<Vec<crate::workflow::WorkItem>>(json!([{
        "id":3, "workspace":review.target.workspace, "title":"Fix", "goal":"Keep drafts",
        "branch":null, "sessions":[source.id], "criteria":[{"id":7,"text":"Cancel preserves the draft", "done":false}],
        "status":"Active", "archived":false, "created_at":10, "acceptance_revision":2
    }])).unwrap();
    let mut ledger = serde_json::to_value(crate::review::verification::evidence::tests::ledger(
        &review.target.workspace,
    ))
    .unwrap();
    ledger["records"][0]["requirements"] = serde_json::to_value(
        crate::review::verification::requirements::Requirements::capture(
            &review.target.workspace,
            Some(&source),
            &tasks,
        )
        .unwrap(),
    )
    .unwrap();
    let ledger = serde_json::from_value(ledger).unwrap();
    let (evidence, _) = super::super::evidence::Evidence::capture(
        review.target.clone(),
        review.fingerprint.clone(),
        Some(&source),
        &tasks,
        None,
        50,
        &ledger,
    )
    .unwrap();
    let snapshot = evidence.binding.controlled.as_ref().unwrap().records[0]
        .record
        .result
        .as_ref()
        .unwrap()
        .snapshot
        .clone()
        .unwrap();
    let (evidence, _) = evidence
        .with_prepared_check(
            crate::review::evidence::PreparedCheck {
                checked_at: 60,
                observed: crate::review::evidence::Checked {
                    patch: Ok(review.fingerprint.clone()),
                    worktree: Some(Ok(snapshot)),
                },
            },
            &tasks,
        )
        .unwrap();
    review.evidence = Some(std::sync::Arc::new(evidence));
    review
}

#[test]
fn cross_review_preserves_snapshot_and_brief_but_uses_new_identity_and_engine() {
    use crate::{
        domain::Provider,
        review::follow_up::{Brief, Reviewer},
    };
    let mut original = bound_request();
    original.state = ReportState::NoFindings;
    original.reviewer = Some(Reviewer {
        provider: Provider::Claude,
        model: Some("model-a".into()),
    });
    original.brief = Some(Brief::new(
        "Original patch and acceptance requirements".into(),
    ));
    assert!(original.cross_check(Provider::Claude).is_err());
    let mut next = original.cross_check(Provider::Codex).unwrap();
    assert_ne!(next.key, original.key);
    assert_eq!(next.session, 0);
    assert_eq!(next.patch, original.patch);
    assert_eq!(
        next.brief.as_ref().unwrap().text,
        original.brief.as_ref().unwrap().text
    );
    assert_eq!(
        next.evidence.as_ref().unwrap().fingerprint,
        original.evidence.as_ref().unwrap().fingerprint
    );
    assert!(
        serde_json::to_string(&next.evidence)
            .unwrap()
            .contains("Cancel preserves the draft")
    );
    next.reviewer = Some(Reviewer {
        provider: Provider::Codex,
        model: None,
    });
    let mut output = report(&next, vec![finding()]);
    output["version"] = json!(3);
    output["evidence_fingerprint"] = json!(next.evidence.as_ref().unwrap().fingerprint);
    output["follow_up_fingerprint"] = json!(next.follow_up.as_ref().unwrap().fingerprint());
    let mut reviews = Reviews {
        ai: vec![next.clone()],
        ..Default::default()
    };
    reviews.accept_ai(
        &next.key,
        Some("cross-result".into()),
        Ok(&output.to_string()),
    );
    assert_eq!(reviews.comments.len(), 1);
    let origin = reviews.comments[0].ai.as_ref().unwrap();
    assert_eq!(origin.parent.as_ref().unwrap().key, original.key);
    assert_eq!(origin.reviewer.as_ref().unwrap().provider, Provider::Codex);
    next.reviewer = original.reviewer.clone();
    assert_eq!(rejection(&next, output), Rejection::Snapshot);
    original
        .brief
        .as_mut()
        .unwrap()
        .text
        .push_str(" edited later");
    assert!(original.cross_check(Provider::Codex).is_err());
    original.brief = None;
    assert!(original.cross_check(Provider::Codex).is_err());
}

fn verification_request() -> (Reviews, Review, Value) {
    use crate::review::follow_up::Repair;
    let mut reviews = Reviews::default();
    let mut request = bound_request();
    let id = reviews
        .add(
            request.target.clone(),
            Anchor::capture(PATCH, Side::Modified, 11, 12).unwrap(),
            "Check empty input",
        )
        .unwrap();
    reviews.comments[0].repair = Some(Repair {
        revision: 2,
        session: 7,
        session_created_at: 20,
        prepared_at: 30,
        reported_at: Some(40),
    });
    request.follow_up = Some(
        reviews
            .verification_targets(&request.target, &[id])
            .unwrap(),
    );
    let finding = &reviews.comments[0];
    let mut output = report(&request, vec![]);
    output["version"] = json!(3);
    output["evidence_fingerprint"] = json!(request.evidence.as_ref().unwrap().fingerprint);
    output["follow_up_fingerprint"] = json!(request.follow_up.as_ref().unwrap().fingerprint());
    output["assessments"] = json!([{"comment_id":id,"finding_fingerprint":finding.finding_fingerprint(),
        "repair_revision":2,"verdict":"fixed","rationale":"The captured patch guards empty input; execution is not verified."}]);
    reviews.ai.push(request.clone());
    (reviews, request, output)
}

#[test]
fn verification_opinions_are_atomic_deduplicated_and_never_resolve_or_mark_viewed() {
    let (mut reviews, request, output) = verification_request();
    reviews.comments[0].status = Status::Resolved; // A human may resolve while the review is running.
    reviews.accept_ai(
        &request.key,
        Some("verify-result".into()),
        Ok(&output.to_string()),
    );
    assert!(matches!(reviews.ai[0].state, ReportState::Verified(1)));
    assert_eq!(reviews.comments[0].status, Status::Resolved);
    assert_eq!(reviews.comments[0].verifications.len(), 1);
    assert!(reviews.viewed.is_empty());
    assert!(
        reviews
            .accept_ai(&request.key, None, Ok(&output.to_string()))
            .is_none()
    );
    assert_eq!(reviews.comments[0].verifications.len(), 1);
    reviews.ai.clear();
    let mut restored: Reviews =
        serde_json::from_str(&serde_json::to_string(&reviews).unwrap()).unwrap();
    let note = &mut restored.comments[0];
    let record = &note.verifications[0];
    assert_eq!(record.message, "verify-result");
    assert_eq!(
        record
            .evidence
            .binding
            .controlled
            .as_ref()
            .unwrap()
            .records
            .len(),
        1
    );
    assert_eq!(
        record.evidence.fingerprint,
        request.evidence.as_ref().unwrap().fingerprint
    );
    assert_eq!(
        record.evidence.binding.controlled.as_ref().unwrap().records[0]
            .record
            .requirements
            .as_ref()
            .unwrap()
            .tasks[0]
            .criteria[0]
            .1,
        "Cancel preserves the draft"
    );
    assert!(note.verification_current(record));
    note.repair.as_mut().unwrap().revision += 1;
    assert!(!note.verification_current(&note.verifications[0]));
}

#[test]
fn incomplete_mismatched_and_stale_verifications_import_nothing_including_new_findings() {
    let (baseline, request, output) = verification_request();
    let mut cases = vec![];
    let mut missing = output.clone();
    missing["assessments"] = json!([]);
    cases.push(("missing", missing));
    let mut duplicate = output.clone();
    duplicate["assessments"]
        .as_array_mut()
        .unwrap()
        .push(output["assessments"][0].clone());
    cases.push(("duplicate", duplicate));
    for (field, value) in [
        ("comment_id", json!(500)),
        ("finding_fingerprint", json!("other")),
        ("repair_revision", json!(1)),
        ("verdict", json!("passed")),
        ("rationale", json!(" ")),
    ] {
        let mut invalid = output.clone();
        invalid["assessments"][0][field] = value;
        cases.push((field, invalid));
    }
    let mut linkage = output.clone();
    linkage["follow_up_fingerprint"] = json!("old");
    cases.push(("linkage", linkage));
    for (case, mut invalid) in cases {
        invalid["findings"] = json!([finding()]);
        let mut reviews = baseline.clone();
        reviews.accept_ai(&request.key, None, Ok(&invalid.to_string()));
        assert!(
            matches!(reviews.ai[0].state, ReportState::Rejected(_)),
            "{case}"
        );
        assert_eq!(reviews.comments.len(), 1, "{case}");
        assert!(reviews.comments[0].verifications.is_empty(), "{case}");
    }
    for change in ["revision", "text", "missing", "capacity"] {
        let mut reviews = baseline.clone();
        match change {
            "revision" => reviews.comments[0].repair.as_mut().unwrap().revision += 1,
            "text" => reviews.comments[0].text.push_str(" Changed concern"),
            "missing" => reviews.comments.clear(),
            "capacity" => {
                reviews.accept_ai(&request.key, None, Ok(&output.to_string()));
                let record = reviews.comments[0].verifications[0].clone();
                reviews.comments[0].verifications =
                    vec![record; super::super::follow_up::MAX_VERIFICATIONS];
                reviews.ai[0].state = ReportState::Waiting;
            }
            _ => unreachable!(),
        }
        let before = reviews.comments.len();
        let mut reply = output.clone();
        reply["findings"] = json!([finding()]);
        reviews.accept_ai(&request.key, None, Ok(&reply.to_string()));
        assert!(
            matches!(reviews.ai[0].state, ReportState::Rejected(_)),
            "{change}"
        );
        assert_eq!(reviews.comments.len(), before);
    }
}

#[test]
fn evidence_bound_reports_reject_replayed_or_modified_bindings_and_keep_provenance() {
    let review = bound_request();
    let mut output = report(&review, vec![finding()]);
    assert_eq!(rejection(&review, output.clone()), Rejection::Snapshot);
    output["version"] = json!(2);
    output["evidence_fingerprint"] = json!(review.evidence.as_ref().unwrap().fingerprint);
    assert_eq!(parse(&review, &output.to_string()).unwrap().0.len(), 1);
    let mut changed = review.clone();
    std::sync::Arc::make_mut(changed.evidence.as_mut().unwrap())
        .binding
        .captured_at += 1;
    assert_eq!(rejection(&changed, output.clone()), Rejection::Snapshot);
    let mut wrong = output.clone();
    wrong["evidence_fingerprint"] = json!("other request with the same patch");
    assert_eq!(rejection(&review, wrong), Rejection::Snapshot);
    let mut reviews = Reviews {
        ai: vec![review.clone()],
        ..Default::default()
    };
    reviews.accept_ai(
        &review.key,
        Some("review-turn-reply".into()),
        Ok(&output.to_string()),
    );
    assert_eq!(reviews.comments[0].status, Status::NeedsReview);
    reviews.ai.clear();
    let restored: Reviews =
        serde_json::from_str(&serde_json::to_string(&reviews).unwrap()).unwrap();
    let origin = restored.comments[0].ai.as_ref().unwrap();
    assert_eq!(origin.message, "review-turn-reply");
    assert_eq!(
        origin.evidence.as_ref().unwrap().fingerprint,
        review.evidence.as_ref().unwrap().fingerprint
    );
    assert!(
        restored
            .feedback(&review.target, &[restored.comments[0].id], "")
            .unwrap()
            .contains(&origin.evidence.as_ref().unwrap().fingerprint)
    );
}

#[test]
fn evidence_checks_ignore_late_callbacks_and_do_not_restore_cached_matches() {
    let checked = |patch: String| super::super::evidence::Checked {
        patch: Ok(patch),
        worktree: Some(Ok(crate::git::observation::Snapshot {
            root: "C:/repo".into(),
            head: "head".into(),
            fingerprint: "tree".into(),
            files: 1,
            bytes: 4,
        })),
    };
    let mut review = bound_request();
    review.check.generation = 2;
    review.check.running = true;
    let key = review.key.clone();
    let identity = review.evidence.as_ref().unwrap().fingerprint.clone();
    let mut reviews = Reviews {
        ai: vec![review],
        ..Default::default()
    };
    assert!(!reviews.finish_evidence_check(&key, &identity, 1, checked("old".into()), 10));
    assert!(!reviews.finish_evidence_check(
        &key,
        "different binding",
        2,
        checked("old".into()),
        10
    ));
    assert!(reviews.ai[0].check.worktree.is_none());
    assert!(reviews.finish_evidence_check(&key, &identity, 2, checked(fingerprint(PATCH)), 20));
    assert!(reviews.ai[0].check.worktree.as_ref().unwrap().is_ok());
    assert!(!reviews.finish_evidence_check(&key, &identity, 2, checked("duplicate".into()), 30));
    let restored: Reviews =
        serde_json::from_str(&serde_json::to_string(&reviews).unwrap()).unwrap();
    assert!(restored.ai[0].check.result.is_none());
    assert!(restored.ai[0].check.worktree.is_none());
    assert!(!restored.ai[0].check.running);
    reviews.ai.clear();
    assert!(!reviews.finish_evidence_check(&key, &identity, 2, checked("removed".into()), 40));
}

fn rejection(review: &Review, value: Value) -> Rejection {
    parse(review, &value.to_string())
        .err()
        .expect("must reject report")
}

#[test]
fn exact_snapshots_preserve_sides_ranges_and_accept_only_entire_json() {
    let review = request();
    let mut old = finding();
    old["side"] = json!("old");
    old["end_line"] = json!(11);
    let text = report(&review, vec![finding(), old]).to_string();
    for text in [
        text.clone(),
        format!("```json\r\n{text}\r\n```"),
        format!("```conduit-review\n{text}\n```"),
    ] {
        let (found, _) = parse(&review, &text).unwrap();
        assert_eq!(found[0].anchor.snippet, "new\nsecond");
        assert_eq!(found[1].anchor.snippet, "old");
        assert_eq!(found[1].anchor.side, Side::Original);
        assert_eq!(found[0].anchor.fingerprint, fingerprint(PATCH));
    }
    for text in [
        format!("Here is the report: {text}"),
        format!("```json\n{text}\n```\nDone"),
        format!("```js\n{text}\n```"),
        "{}\n{}".into(),
    ] {
        assert_eq!(parse(&review, &text).err(), Some(Rejection::Format));
    }
}

#[test]
fn mismatched_identity_schema_and_captured_content_are_rejected() {
    let review = request();
    for (field, value) in [
        ("version", json!(2)),
        ("review_id", json!("other")),
        ("fingerprint", json!("wrong")),
    ] {
        let mut output = report(&review, vec![finding()]);
        output[field] = value;
        assert_eq!(rejection(&review, output), Rejection::Snapshot);
    }
    let output = report(&review, vec![finding()]);
    let mut changed = review.clone();
    changed.patch.push_str("changed");
    assert_eq!(rejection(&changed, output), Rejection::Snapshot);
    for (field, value) in [
        ("side", json!("right")),
        ("priority", json!("P4")),
        ("start_line", json!(-1)),
        ("extra", json!(true)),
    ] {
        let mut invalid = finding();
        invalid[field] = value;
        assert_eq!(
            rejection(&review, report(&review, vec![invalid])),
            Rejection::Format
        );
    }
    let mut unknown = report(&review, vec![]);
    unknown["passed"] = json!(true);
    assert_eq!(rejection(&review, unknown), Rejection::Format);
}

#[test]
fn absent_lines_sparse_hunks_and_invalid_finding_content_fail_atomically() {
    let review = request();
    for (start, end) in [(0, 1), (12, 11), (1, 1), (11, 31), (100, 100), (1, 201)] {
        let mut bad = finding();
        bad["start_line"] = json!(start);
        bad["end_line"] = json!(end);
        assert_eq!(
            rejection(&review, report(&review, vec![finding(), bad])),
            Rejection::Range(2)
        );
    }
    for (field, value) in [
        ("path", "../a.rs".into()),
        ("path", "other.rs".into()),
        ("title", "  ".into()),
        ("title", "bad\ntitle".into()),
        ("title", "x".repeat(257)),
        ("body", " ".into()),
        ("body", "x".repeat(MAX_COMMENT_BYTES + 1)),
    ] {
        let mut bad = finding();
        bad[field] = json!(value);
        let text = report(&review, vec![finding(), bad]).to_string();
        let mut reviews = Reviews {
            ai: vec![review.clone()],
            ..Default::default()
        };
        reviews.accept_ai(&review.key, Some("reply".into()), Ok(&text));
        assert!(reviews.comments.is_empty());
        assert!(matches!(
            reviews.ai[0].state,
            ReportState::Rejected(Rejection::Finding(2))
        ));
    }
}

#[test]
fn imports_are_deduplicated_persistent_suggestions_and_do_not_reopen_resolved_notes() {
    let review = request();
    let text = report(&review, vec![finding(), finding()]).to_string();
    let mut reviews = Reviews {
        ai: vec![review.clone()],
        ..Default::default()
    };
    reviews.set_viewed(review.target.clone(), review.fingerprint.clone(), true);
    reviews
        .accept_ai(&review.key, Some("turn-final".into()), Ok(&text))
        .unwrap();
    assert_eq!(reviews.comments.len(), 1);
    let note = &reviews.comments[0];
    assert_eq!(note.status, Status::NeedsReview);
    let origin = note.ai.as_ref().unwrap();
    assert_eq!((origin.session, origin.session_created_at), (42, 123));
    assert_eq!(origin.review, review.key);
    assert_eq!(origin.message, "turn-final");
    assert_eq!(origin.priority, Priority::P1);
    assert!(note.display_text().contains("Check empty input"));
    assert!(reviews.is_viewed(&review.target, &review.fingerprint));
    assert!(!reviews.is_viewed(&review.target, &fingerprint("changed")));
    let feedback = reviews
        .feedback(&review.target, &[note.id], "changed")
        .unwrap();
    assert!(feedback.contains("Check empty input"));
    assert!(feedback.contains("    new\n    second"));
    reviews.comments[0].status = Status::Resolved;
    let mut restored: Reviews =
        serde_json::from_str(&serde_json::to_string(&reviews).unwrap()).unwrap();
    assert!(
        restored
            .accept_ai(&review.key, Some("other".into()), Ok(&text))
            .is_none()
    );
    assert_eq!(restored.comments.len(), 1);
    assert_eq!(restored.comments[0].status, Status::Resolved);
    assert_eq!(restored.ai[0].message.as_deref(), Some("turn-final"));
}

#[test]
fn empty_report_and_failed_reports_never_mark_viewed_and_failures_can_be_corrected() {
    let review = request();
    let mut reviews = Reviews {
        ai: vec![review.clone()],
        ..Default::default()
    };
    reviews.accept_ai(&review.key, None, Err(Rejection::Incomplete));
    assert!(matches!(
        reviews.ai[0].state,
        ReportState::Rejected(Rejection::Incomplete)
    ));
    reviews.accept_ai(
        &review.key,
        Some("reply".into()),
        Ok(&report(&review, vec![]).to_string()),
    );
    assert!(matches!(reviews.ai[0].state, ReportState::NoFindings));
    assert!(reviews.comments.is_empty());
    assert!(reviews.viewed.is_empty());
}

#[test]
fn count_byte_and_id_limits_reject_the_whole_batch() {
    let review = request();
    assert_eq!(
        parse(&review, &" ".repeat(MAX_REPLY_BYTES + 1)).err(),
        Some(Rejection::TooLarge)
    );
    assert_eq!(
        rejection(&review, report(&review, vec![finding(); 101])),
        Rejection::TooLarge
    );
    let mut reviews = Reviews {
        ai: vec![review.clone()],
        next_id: u64::MAX,
        ..Default::default()
    };
    let text = report(&review, vec![finding()]).to_string();
    reviews.accept_ai(&review.key, None, Ok(&text));
    assert!(reviews.comments.is_empty());
    assert!(matches!(
        reviews.ai[0].state,
        ReportState::Rejected(Rejection::Storage)
    ));
    reviews.next_id = 0;
    reviews
        .add(
            review.target.clone(),
            Anchor::capture(PATCH, Side::Modified, 11, 11).unwrap(),
            "manual",
        )
        .unwrap();
    reviews.comments = vec![reviews.comments[0].clone(); MAX_COMMENTS];
    reviews.accept_ai(&review.key, None, Ok(&text));
    assert_eq!(reviews.comments.len(), MAX_COMMENTS);
    assert!(reviews.comments.iter().all(|c| c.ai.is_none()));
    assert!(matches!(
        reviews.ai[0].state,
        ReportState::Rejected(Rejection::Storage)
    ));
}

#[test]
fn capture_capacity_and_old_saved_comments_remain_compatible() {
    let review = request();
    assert_ne!(review.key, request().key);
    assert!(Review::capture(review.target.clone(), "").is_err());
    assert!(Review::capture(review.target.clone(), &"x".repeat(MAX_FEEDBACK_BYTES + 1)).is_err());
    let mut reviews = Reviews::default();
    assert!(reviews.can_capture_ai(MAX_PATCH_BYTES).is_ok());
    assert!(reviews.can_capture_ai(MAX_PATCH_BYTES + 1).is_err());
    reviews.ai = vec![review.clone(); MAX_REPORTS];
    assert!(reviews.can_capture_ai(1).is_err());
    reviews.ai.truncate(1);
    assert!(reviews.can_capture_ai(MAX_PATCH_BYTES).is_err());
    let legacy = json!({"comments":[{"id":1,"target":review.target,
        "anchor":Anchor::capture(PATCH, Side::Modified, 11, 11).unwrap(),"text":"manual","status":"Open"}]});
    let restored: Reviews = serde_json::from_value(legacy).unwrap();
    assert!(restored.ai.is_empty());
    assert!(restored.comments[0].ai.is_none());
    assert_eq!(restored.comments[0].display_text(), "manual");
}
