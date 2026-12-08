use super::*;
use serde_json::json;

fn session() -> SessionRecord {
    let mut session = crate::app::tests::session();
    session.messages = serde_json::from_value(json!([
        {"key":"turn-7-user", "kind":"User", "text":"Preserve public APIs"},
        {"key":"turn-7-reply", "kind":"Assistant", "text":"Implemented a fix"}
    ]))
    .unwrap();
    session
}

fn task(session: &SessionRecord) -> WorkItem {
    serde_json::from_value(json!({"id":3,"workspace":"C:/project", "title":"Fix", "goal":"Keep drafts",
        "branch":"feature/fix", "sessions":[session.id], "criteria":[{"id":7,"text":"Cancel preserves the draft", "done":false}],
        "status":"Active", "archived":false, "created_at":10, "acceptance_revision":2})).unwrap()
}

fn capture(session: &SessionRecord, tasks: &[WorkItem]) -> Evidence {
    Evidence::capture(
        Target {
            workspace: "C:/project".into(),
            path: "a.rs".into(),
            source: "working-tree:All".into(),
        },
        fingerprint("patch"),
        Some(session),
        tasks,
        Some(CodeQuery::WorkingTree {
            scope: git::FileDiffScope::All,
        }),
        50,
        &Default::default(),
    )
    .unwrap()
    .0
}

#[test]
fn source_identity_boundaries_and_unknown_history_are_distinct() {
    let original = session();
    let evidence = capture(&original, &[]);
    assert_eq!(
        evidence.context_status(Some(&original), &[]),
        Freshness::Matches
    );
    let boundary = evidence
        .binding
        .source
        .as_ref()
        .unwrap()
        .boundary
        .as_ref()
        .unwrap();
    assert_eq!(boundary.user_message.as_deref(), Some("turn-7-user"));
    assert_eq!(boundary.last_message.as_deref(), Some("turn-7-reply"));
    assert!(boundary.native_turn.is_none());
    let mut changed = original.clone();
    changed.created_at += 1;
    assert_eq!(
        evidence.context_status(Some(&changed), &[]),
        Freshness::SourceChanged
    );
    changed = original.clone();
    changed.messages[0].text.push_str(" and preserve ABI");
    assert_eq!(
        evidence.context_status(Some(&changed), &[]),
        Freshness::SourceChanged
    );
    changed = original.clone();
    changed.messages.push(changed.messages[1].clone());
    assert_eq!(
        evidence.context_status(Some(&changed), &[]),
        Freshness::SourceChanged
    );
    changed = original.clone();
    changed.transcript.loaded = false;
    assert_eq!(
        evidence.context_status(Some(&changed), &[]),
        Freshness::SourceUnknown
    );
    assert_eq!(evidence.context_status(None, &[]), Freshness::SourceChanged);
    changed.transcript.loaded = true;
    changed.messages[0].text = "x".repeat(MAX_HISTORY_BYTES + 1);
    assert_eq!(
        evidence.context_status(Some(&changed), &[]),
        Freshness::SourceUnknown
    );
}

#[test]
fn native_turn_provenance_is_recorded_only_from_a_verified_completion() {
    let mut source = session();
    source.provider = Provider::Codex;
    source.native_id = Some("native-thread".into());
    crate::branching::record(&mut source, "native-thread".into(), "native-turn".into());
    let evidence = capture(&source, &[]);
    let boundary = evidence
        .binding
        .source
        .as_ref()
        .unwrap()
        .boundary
        .as_ref()
        .unwrap();
    assert_eq!(
        boundary.native_turn.as_ref().unwrap().last_turn_id,
        "native-turn"
    );
    let mut changed = source.clone();
    changed.messages[0].text.push_str(" altered history");
    assert!(
        capture(&changed, &[])
            .binding
            .source
            .unwrap()
            .boundary
            .unwrap()
            .native_turn
            .is_none()
    );
    // Eviction of an old navigation point does not rewrite captured provenance.
    source.branching.points.clear();
    assert_eq!(
        evidence.context_status(Some(&source), &[]),
        Freshness::Matches
    );
}

#[test]
fn requirements_bind_content_revision_membership_and_identity_but_not_checkmarks() {
    let source = session();
    let original = task(&source);
    let mut unrelated = original.clone();
    unrelated.id = 4;
    unrelated.workspace = "C:/elsewhere".into();
    let evidence = capture(&source, &[original.clone(), unrelated]);
    assert_eq!(evidence.binding.requirements.len(), 1);
    let mut changed = original.clone();
    changed.criteria[0].done = true;
    changed.criteria[0].accepted_at = Some(100);
    changed.title = "Renamed title".into();
    assert_eq!(
        evidence.context_status(Some(&source), &[changed]),
        Freshness::Matches
    );
    for mutate in [
        |t: &mut WorkItem| t.goal.push_str(" exactly"),
        |t: &mut WorkItem| t.criteria[0].text.push_str(" always"),
        |t: &mut WorkItem| t.acceptance_revision += 1,
        |t: &mut WorkItem| t.created_at += 1,
        |t: &mut WorkItem| t.archived = true,
        |t: &mut WorkItem| t.sessions.clear(),
        |t: &mut WorkItem| t.branch = None,
    ] {
        let mut changed = original.clone();
        mutate(&mut changed);
        assert_eq!(
            evidence.context_status(Some(&source), &[changed]),
            Freshness::RequirementsChanged
        );
    }
    let mut additional = original.clone();
    additional.id += 1;
    assert_eq!(
        evidence.context_status(Some(&source), &[original, additional]),
        Freshness::RequirementsChanged
    );
}

#[test]
fn bindings_preserve_provenance_and_reject_tampering_after_reload() {
    let source = session();
    let evidence = capture(&source, &[task(&source)]);
    let target = evidence.binding.target.clone();
    let patch = evidence.binding.patch.clone();
    let restored: Evidence =
        serde_json::from_str(&serde_json::to_string(&evidence).unwrap()).unwrap();
    assert!(restored.valid(&target, &patch));
    let mut changed = restored;
    changed.binding.requirements[0].revision += 1;
    assert!(!changed.valid(&target, &patch));
    assert!(!evidence.valid(
        &Target {
            workspace: "C:/other".into(),
            ..target
        },
        &patch
    ));
}

#[test]
fn oversized_requirement_context_fails_without_truncation() {
    let source = session();
    let mut task = task(&source);
    task.goal = "长".repeat(super::super::MAX_FEEDBACK_BYTES);
    assert!(
        Evidence::capture(
            Target {
                workspace: "C:/project".into(),
                path: "a.rs".into(),
                source: "working-tree:All".into()
            },
            fingerprint("patch"),
            Some(&source),
            &[task],
            None,
            50,
            &Default::default(),
        )
        .is_err()
    );
}

#[test]
fn command_results_are_bound_persisted_and_rechecked_without_changing_legacy_hashes() {
    let source = crate::review::execution::tests::source();
    let evidence = capture(&source, &[]);
    let mut restored: Evidence =
        serde_json::from_str(&serde_json::to_string(&evidence).unwrap()).unwrap();
    assert!(restored.valid(&restored.binding.target, &restored.binding.patch));
    assert_eq!(
        restored.binding.commands.as_ref().unwrap().records[0].exit_code,
        0
    );
    let mut changed = source.clone();
    changed.messages[3].detail = json!({"exitCode":1,"output":"failed"}).to_string();
    assert_eq!(
        evidence.context_status(Some(&changed), &[]),
        Freshness::CommandsChanged
    );
    restored.binding.commands.as_mut().unwrap().records[0].exit_code = 1;
    assert!(!restored.valid(&restored.binding.target, &restored.binding.patch));
    let mut legacy = serde_json::to_value(&evidence).unwrap();
    legacy["binding"]
        .as_object_mut()
        .unwrap()
        .remove("commands");
    let mut legacy: Evidence = serde_json::from_value(legacy).unwrap();
    legacy.fingerprint = fingerprint(&serde_json::to_string(&legacy.binding).unwrap());
    assert!(
        !serde_json::to_string(&legacy.binding)
            .unwrap()
            .contains("commands")
    );
    assert!(legacy.valid(&legacy.binding.target, &legacy.binding.patch));
    assert_eq!(
        legacy.context_status(Some(&changed), &[]),
        Freshness::Matches
    );
}

#[test]
fn execution_observations_are_covered_by_evidence_integrity_and_freshness() {
    let mut source = crate::review::execution::tests::source();
    let legacy = capture(&source, &[]);
    let ticket = source
        .command_observations
        .reserve(&source.messages[3], source.provider)
        .unwrap();
    let unavailable = ticket.capture(std::path::Path::new("unused"), None);
    assert!(source.command_observations.finish(&ticket, unavailable));
    assert_eq!(
        legacy.context_status(Some(&source), &[]),
        Freshness::CommandsChanged
    );
    let evidence = capture(&source, &[]);
    let mut restored: Evidence =
        serde_json::from_str(&serde_json::to_string(&evidence).unwrap()).unwrap();
    assert!(restored.valid(&restored.binding.target, &restored.binding.patch));
    restored.binding.commands.as_mut().unwrap().records[0]
        .observation
        .as_mut()
        .unwrap()
        .completed
        .as_mut()
        .unwrap()
        .event_at_ms += 1;
    assert!(!restored.valid(&restored.binding.target, &restored.binding.patch));
    // The previous command-only binding keeps exactly its original encoding.
    assert!(
        !serde_json::to_string(&legacy.binding)
            .unwrap()
            .contains("observation")
    );
    assert!(legacy.valid(&legacy.binding.target, &legacy.binding.patch));
}
