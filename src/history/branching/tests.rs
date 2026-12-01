use crate::branching::{point_for_reply, prepare, record, request};
use crate::domain::{SessionRecord, Workspace};
use crate::history::{ImportedSession, merge_session, parse_codex_lines};
use serde_json::{Value, json};

fn event(kind: &str, turn: &str) -> Value {
    json!({"type":"event_msg","payload":{"type":kind,"turn_id":turn}})
}

fn message(role: &str, text: &str) -> Value {
    json!({"type":"response_item","payload":{"type":"message","role":role,"content":[{"type":"text","text":text}]}})
}

fn imported(events: Vec<Value>) -> ImportedSession {
    parse_codex_lines(
        std::iter::once(
            json!({"type":"session_meta","payload":{"id":"native","cwd":"D:/fixture"}}),
        )
        .chain(events)
        .map(|value| value.to_string()),
        None,
    )
    .unwrap()
    .1
}

fn completed(turn: &str) -> Vec<Value> {
    vec![
        event("task_started", turn),
        message("user", "question"),
        message("assistant", "answer"),
        event("task_complete", turn),
    ]
}

fn workspace() -> Workspace {
    Workspace {
        path: "D:/fixture".into(),
        sessions: vec![],
    }
}

#[test]
fn imported_completed_replies_create_exact_native_prefixes() {
    let _locale = crate::test_support::chinese();
    let mut events = completed("first");
    events.extend(completed("second"));
    events.extend([
        event("task_started", "pending"),
        message("user", "later question"),
        message("assistant", "partial"),
    ]);
    let incoming = imported(events);
    let mut workspace = workspace();
    merge_session(&mut workspace, &mut 1, incoming.clone());
    let source = &workspace.sessions[0];
    assert_eq!(source.branching.points.len(), 2);
    for (reply, turn) in [(1, "first"), (3, "second")] {
        let point = point_for_reply(source, reply).unwrap();
        assert_eq!(point.through, reply + 1);
        let fork = prepare(source, point.through, 99, 100).unwrap();
        assert_eq!(fork.messages.len(), reply + 1);
        assert_eq!(request(&fork).unwrap().last_turn_id, turn);
        assert_eq!(request(&fork).unwrap().thread_id, "native");
    }
    assert!(point_for_reply(source, 5).is_err());

    // Upgrade an already imported transcript whose old parser stored no points.
    workspace.sessions[0].branching.points.clear();
    merge_session(&mut workspace, &mut 2, incoming.clone());
    merge_session(&mut workspace, &mut 2, incoming);
    assert_eq!(workspace.sessions.len(), 1);
    assert_eq!(workspace.sessions[0].branching.points.len(), 2);
}

#[test]
fn incomplete_aborted_stale_and_invalid_turns_never_become_branch_points() {
    for events in [
        vec![
            message("user", "q"),
            message("assistant", "a"),
            event("task_complete", "orphan"),
        ],
        vec![
            event("task_started", "pending"),
            message("assistant", "partial"),
        ],
        vec![
            event("task_started", "aborted"),
            message("assistant", "partial"),
            event("turn_aborted", "aborted"),
            event("task_complete", "aborted"),
        ],
        vec![
            event("task_started", "old"),
            event("task_started", "new"),
            message("assistant", "partial"),
            event("task_complete", "old"),
        ],
        completed(""),
        completed("bad\nturn"),
        vec![
            event("task_started", "empty"),
            message("user", "q"),
            event("task_complete", "empty"),
        ],
    ] {
        assert!(imported(events).branch_points.is_empty());
    }
    let mut events = completed("first");
    events.last_mut().unwrap()["payload"]["root_turn_id"] = json!("other-turn");
    assert!(imported(events).branch_points.is_empty());
    let mut events = completed("first");
    events.push(event("task_complete", "first"));
    events.extend(completed("second"));
    assert_eq!(imported(events.clone()).branch_points.len(), 2);
    events.push(event("thread_rolled_back", ""));
    events.extend(completed("later"));
    assert!(imported(events).branch_points.is_empty());
}

#[test]
fn refresh_preserves_live_boundaries_and_rejects_mismatched_imported_prefixes() {
    let _locale = crate::test_support::chinese();
    let incoming = imported(completed("first"));
    let mut workspace = workspace();
    merge_session(&mut workspace, &mut 1, incoming.clone());
    let source = &mut workspace.sessions[0];
    source.branching.points.clear();
    source.messages[0].key = "local-user".into();
    source.messages[1].key = "local-reply".into();
    record(source, "native".into(), "first".into());
    let live = source.branching.points.clone();
    merge_session(&mut workspace, &mut 2, incoming.clone());
    assert_eq!(workspace.sessions[0].branching.points, live);
    assert!(prepare(&workspace.sessions[0], 2, 99, 100).is_ok());

    // A matching final key alone must not authorize a different earlier prefix.
    let source = &mut workspace.sessions[0];
    source.branching.points.clear();
    source.messages[1].key = incoming.messages[1].key.clone();
    source.messages[0].text = "edited local prompt".into();
    merge_session(&mut workspace, &mut 2, incoming);
    assert!(workspace.sessions[0].branching.points.is_empty());
}

#[test]
fn refreshing_older_history_keeps_the_newest_live_boundary_at_the_point_limit() {
    let events = (0..256)
        .flat_map(|turn| completed(&format!("turn-{turn}")))
        .collect();
    let incoming = imported(events);
    let mut workspace = workspace();
    merge_session(&mut workspace, &mut 1, incoming.clone());
    let source = &mut workspace.sessions[0];
    let mut reply = source.messages.last().unwrap().clone();
    reply.key = "local-latest".into();
    source.messages.push(reply);
    record(source, "native".into(), "latest".into());
    merge_session(&mut workspace, &mut 2, incoming);
    let points = &workspace.sessions[0].branching.points;
    assert_eq!(points.len(), 256);
    assert_eq!(points.last().unwrap().request.last_turn_id, "latest");
    assert!(
        !points
            .iter()
            .any(|point| point.request.last_turn_id == "turn-0")
    );
}

#[test]
fn restored_points_survive_cold_import_and_persistence() {
    let _locale = crate::test_support::chinese();
    let incoming = imported(completed("first"));
    let directory = std::env::temp_dir().join(format!(
        "conduit-import-branches-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let workspace = workspace();
    let (records, warnings) =
        crate::history::prepare_imported(&workspace, vec![incoming.clone()], &directory);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!records[0].transcript.loaded);
    let saved = serde_json::to_string(&records[0]).unwrap();
    let mut source: SessionRecord = serde_json::from_str(&saved).unwrap();
    source.transcript.bind(&directory).unwrap();
    let mut workspace = Workspace {
        sessions: vec![source],
        ..workspace
    };
    workspace.sessions[0].branching.points.clear();
    let (mut restored, warnings) =
        crate::history::prepare_imported(&workspace, vec![incoming], &directory);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert!(!restored[0].transcript.loaded);
    let source = crate::transcript::load(restored.pop().unwrap()).unwrap();
    let point = point_for_reply(&source, 1).unwrap();
    assert_eq!(
        request(&prepare(&source, point.through, 99, 100).unwrap())
            .unwrap()
            .last_turn_id,
        "first"
    );
    assert_eq!(directory.parent(), Some(std::env::temp_dir().as_path()));
    std::fs::remove_dir_all(directory).unwrap();
}

/// Opt-in, read-only diagnosis against explicit paths; no scan, write or model call.
#[test]
#[ignore = "reads an explicit rollout and saved state; set CONDUIT_BRANCH_ROLLOUT and CONDUIT_BRANCH_STATE"]
fn real_imported_branch_probe() {
    let _locale = crate::test_support::chinese();
    let rollout = std::env::var_os("CONDUIT_BRANCH_ROLLOUT").expect("CONDUIT_BRANCH_ROLLOUT");
    let state_path = std::path::PathBuf::from(
        std::env::var_os("CONDUIT_BRANCH_STATE").expect("CONDUIT_BRANCH_STATE"),
    );
    let text = std::fs::read_to_string(rollout).unwrap();
    let incoming = parse_codex_lines(text.lines().map(str::to_owned), None)
        .unwrap()
        .1;
    let parsed = incoming.branch_points.len();
    assert!(parsed > 0, "rollout contains no usable completed turns");
    let state: Value = serde_json::from_slice(&std::fs::read(&state_path).unwrap()).unwrap();
    let saved = state["workspaces"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|workspace| workspace["sessions"].as_array().unwrap())
        .find(|session| session["native_id"] == incoming.native_id)
        .expect("saved native session");
    let mut source: SessionRecord = serde_json::from_value(saved.clone()).unwrap();
    source
        .transcript
        .bind(&crate::transcript::directory(&state_path))
        .unwrap();
    let source = crate::transcript::load(source).unwrap();
    let before = source.branching.points.len();
    let mut workspace = Workspace {
        sessions: vec![source],
        ..workspace()
    };
    merge_session(&mut workspace, &mut 1, incoming);
    let source = &workspace.sessions[0];
    let mut usable = 0;
    for index in 0..source.messages.len() {
        if let Ok(point) = point_for_reply(source, index) {
            request(&prepare(source, point.through, 99, 100).unwrap()).unwrap();
            usable += 1;
        }
    }
    println!(
        "parsed={parsed} before={before} after={} usable_replies={usable}",
        source.branching.points.len()
    );
    assert!(
        usable > 0,
        "saved transcript has no verified native branch after import"
    );
}
