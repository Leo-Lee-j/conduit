use super::*;

fn snapshot() -> Snapshot {
    Snapshot {
        root: "C:/project".into(),
        head: "a".repeat(40),
        fingerprint: "b".repeat(64),
        files: 2,
        bytes: 12,
    }
}

fn capture(event: u64, start: u64, end: u64) -> Capture {
    Capture {
        event_at_ms: event,
        started_at_ms: Some(start),
        finished_at_ms: Some(end),
        state: Some(Ok(snapshot())),
    }
}

#[test]
fn review_observations_bind_exact_commands_and_survive_roundtrip() {
    let mut source = super::super::tests::source();
    let mut item = source.messages[3].clone();
    item.status = ToolStatus::Running;
    item.detail.clear();
    let running = source
        .command_observations
        .reserve(&item, source.provider)
        .unwrap();
    assert!(
        source
            .command_observations
            .reserve(&item, source.provider)
            .is_none()
    );
    assert!(
        source
            .command_observations
            .finish(&running, capture(running.event_at_ms, 10, 20))
    );
    item = source.messages[3].clone();
    let completed = source
        .command_observations
        .reserve(&item, source.provider)
        .unwrap();
    assert!(
        source
            .command_observations
            .finish(&completed, capture(completed.event_at_ms, 30, 40))
    );
    assert!(
        !source
            .command_observations
            .finish(&completed, capture(completed.event_at_ms, 30, 50))
    );
    let saved = Commands::capture(&source);
    assert!(saved.records[0].observation.is_some());
    let restored: SessionRecord =
        serde_json::from_str(&serde_json::to_string(&source).unwrap()).unwrap();
    assert_eq!(Commands::capture(&restored), saved);
    assert!(saved.records[0].matches(&restored));
    let mut expired = restored.clone();
    expired.command_observations = Ledger::default();
    assert!(saved.records[0].matches_turn(&expired, "user"));
    source.messages[3].detail = "{\"exitCode\":0,\"output\":\"changed\"}".into();
    assert!(!completed.matches(&source));
    assert!(Commands::capture(&source).records[0].observation.is_none());
    assert!(!saved.records[0].matches(&source));
}

#[test]
fn review_observations_exclude_untrusted_missing_and_oversized_inputs() {
    let source = super::super::tests::source();
    let mut ledger = Ledger::default();
    let item = source.messages[3].clone();
    assert!(ledger.reserve(&item, Provider::Claude).is_none());
    for status in [
        ToolStatus::Cancelled,
        ToolStatus::Interrupted,
        ToolStatus::Output,
    ] {
        let mut item = item.clone();
        item.status = status;
        assert!(ledger.reserve(&item, source.provider).is_none());
    }
    let mut absent = item.clone();
    absent.input = "{\"command\":\"cargo test\"}".into();
    assert!(ledger.reserve(&absent, source.provider).is_none());
    absent = item.clone();
    absent.input = " ".repeat(MAX_PAYLOAD_BYTES + 1);
    assert!(ledger.reserve(&absent, source.provider).is_none());
    let ticket = ledger.reserve(&item, source.provider).unwrap();
    let mut changed = source.clone();
    changed.messages.push(item.clone());
    assert!(!ticket.matches(&changed));
    let skipped = ticket.capture(Path::new("unused"), None);
    assert_eq!(skipped.state, Some(Err(Unavailable::Busy)));
}

#[test]
fn review_observations_bound_retention_and_do_not_accept_evicted_jobs() {
    let source = super::super::tests::source();
    let mut ledger = Ledger::default();
    let first = ledger
        .reserve(&source.messages[3], source.provider)
        .unwrap();
    for i in 0..MAX_OBSERVATIONS {
        let mut item = source.messages[3].clone();
        item.key = format!("new-{i}");
        ledger.reserve(&item, source.provider).unwrap();
    }
    assert_eq!(ledger.records.len(), MAX_OBSERVATIONS);
    assert!(!ledger.finish(&first, capture(first.event_at_ms, 10, 20)));
    let legacy: SessionRecord =
        serde_json::from_str(r#"{"id":1,"provider":"Codex","created_at":0,"exit_code":null}"#)
            .unwrap();
    assert!(legacy.command_observations.is_empty());
    assert!(
        !serde_json::to_string(&legacy)
            .unwrap()
            .contains("command_observations")
    );
}

#[test]
fn review_observations_do_not_claim_same_code_for_overlapping_or_missing_scans() {
    let _locale = crate::test_support::scoped("en");
    let mut observation = Observation {
        message: "test".into(),
        input: "i".into(),
        result: Some("r".into()),
        running: Some(capture(1, 2, 3)),
        completed: Some(capture(4, 5, 6)),
    };
    assert_eq!(
        observation.comparison_label(),
        conduit::i18n::text_static("review.snapshot_same")
    );
    observation
        .completed
        .as_mut()
        .unwrap()
        .state
        .as_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .fingerprint = "c".repeat(64);
    assert_eq!(
        observation.comparison_label(),
        conduit::i18n::text_static("review.snapshot_changed")
    );
    observation.running.as_mut().unwrap().finished_at_ms = Some(5);
    assert_eq!(
        observation.comparison_label(),
        conduit::i18n::text_static("review.snapshot_incomplete")
    );
    observation.running = None;
    assert_eq!(
        observation.comparison_label(),
        conduit::i18n::text_static("review.snapshot_incomplete")
    );
}
