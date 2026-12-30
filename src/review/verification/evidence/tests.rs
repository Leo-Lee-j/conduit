use super::*;
use crate::git::FileDiffScope;
use crate::review::{
    Target,
    evidence::{CodeQuery, Evidence, Freshness},
    fingerprint,
    verification::ResultRecord,
};
use serde_json::json;

pub(crate) fn ledger(workspace: &Path) -> Ledger {
    let record = Record {
        id: "controlled-check".into(),
        workspace: workspace.into(),
        name: "Check fixture".into(),
        command: "test.exe --check".into(),
        cwd: "".into(),
        configuration: "configuration".into(),
        config_id: None,
        requested_at_ms: 10,
        requirements: None,
        result: Some(ResultRecord {
            snapshot: Some(Snapshot {
                root: workspace.into(),
                head: "head".into(),
                fingerprint: "tree".into(),
                files: 1,
                bytes: 4,
            }),
            copy_root: Some("C:/copy".into()),
            inputs: Some("manifest".into()),
            executable: Some("C:/test.exe".into()),
            args: vec!["--check".into()],
            launch_cwd: Some("C:/copy".into()),
            started_at_ms: Some(20),
            finished_at_ms: 30,
            outcome: Outcome::Exited(1),
            failure_stage: None,
            stdout: "failure output".into(),
            stderr: "error detail".into(),
            output_truncated: false,
            inputs_unchanged: Some(true),
            cleanup_error: None,
        }),
    };
    serde_json::from_value(json!({"records":[record]})).unwrap()
}

fn capture(ledger: &Ledger) -> (Evidence, String) {
    Evidence::capture(
        Target {
            workspace: "C:/repo".into(),
            path: "a.rs".into(),
            source: "working-tree:All".into(),
        },
        fingerprint("patch"),
        None,
        &[],
        Some(CodeQuery::WorkingTree {
            scope: FileDiffScope::All,
        }),
        50,
        ledger,
    )
    .unwrap()
}

#[test]
fn controlled_binding_preserves_failures_after_ledger_removal_and_rejects_tampering() {
    let _locale = crate::test_support::scoped("en");
    let mut staged_ledger = ledger(Path::new("C:/repo"));
    let mut ledger = ledger(Path::new("C:/repo"));
    let (evidence, context) = capture(&ledger);
    assert!(context.contains("failure output"));
    assert!(context.contains("configuration"));
    assert!(context.contains(&evidence.fingerprint));
    assert!(ledger.remove(Path::new("C:/repo"), "controlled-check"));
    let restored: Evidence =
        serde_json::from_str(&serde_json::to_string(&evidence).unwrap()).unwrap();
    assert!(restored.valid(&restored.binding.target, &restored.binding.patch));
    let run = &restored.binding.controlled.as_ref().unwrap().records[0];
    assert_eq!(
        run.record.result.as_ref().unwrap().outcome,
        Outcome::Exited(1)
    );
    assert_eq!(
        run.fingerprint,
        super::super::digest(&serde_json::to_vec(&run.record).unwrap())
    );
    for field in ["stdout", "inputs", "finished_at_ms"] {
        let mut altered = serde_json::to_value(&restored).unwrap();
        let value = &mut altered["binding"]["controlled"]["records"][0]["record"]["result"][field];
        *value = if field == "finished_at_ms" {
            json!(31)
        } else {
            json!("altered")
        };
        let altered: Evidence = serde_json::from_value(altered).unwrap();
        assert!(
            !altered.valid(&altered.binding.target, &altered.binding.patch),
            "{field}"
        );
    }
    let (legacy, _) = capture(&Ledger::default());
    let encoded = serde_json::to_string(&legacy.binding).unwrap();
    assert!(!encoded.contains("controlled"));
    assert_eq!(legacy.fingerprint, fingerprint(&encoded));
    assert_ne!(legacy.fingerprint, evidence.fingerprint);

    let result = staged_ledger.records[0].result.as_mut().unwrap();
    result.outcome = Outcome::Failed("launch failed".into());
    result.failure_stage = Some(crate::review::verification::FailureStage::CommandLaunch);
    let (_, context) = capture(&staged_ledger);
    assert!(context.contains("Failure occurred during: command preparation or launch"));
}

#[test]
fn controlled_binding_bounds_output_and_counts_pending_oversized_and_ambiguous_records() {
    let seed = ledger(Path::new("C:/repo"));
    let mut records = vec![];
    for index in 0..6 {
        let mut record = seed.records()[0].clone();
        record.id = index.to_string();
        record.result.as_mut().unwrap().stdout = "中文🙂".repeat(1000);
        records.push(record);
    }
    let mut pending = records[0].clone();
    pending.id = "pending".into();
    pending.result = None;
    records.push(pending);
    let mut oversized = records[0].clone();
    oversized.id = "oversized".into();
    oversized.command = "x".repeat(MAX_BYTES);
    records.push(oversized);
    let mut other = records[0].clone();
    other.workspace = "C:/other".into();
    records.push(other);
    let mut duplicate = records[0].clone();
    duplicate.id = "ambiguous".into();
    records.extend([duplicate.clone(), duplicate]);
    let ledger: Ledger = serde_json::from_value(json!({"records":records})).unwrap();
    let captured = Runs::capture(&ledger, Path::new("C:/repo")).unwrap();
    assert_eq!(captured.records.len(), 2);
    assert_eq!(captured.pending, 1);
    assert_eq!(captured.omitted, 7);
    assert_eq!(
        captured
            .records
            .iter()
            .map(|r| r.record.id.as_str())
            .collect::<Vec<_>>(),
        ["4", "5"]
    );
    assert!(captured.bytes() <= MAX_BYTES);
    for run in captured.records {
        let result = run.record.result.as_ref().unwrap();
        assert!(result.stdout.len() <= MAX_OUTPUT && result.output_truncated);
        assert!(run.stdout_bytes > result.stdout.len());
        assert_ne!(
            run.fingerprint,
            super::super::digest(&serde_json::to_vec(&run.record).unwrap())
        );
    }
    assert!(Runs::capture(&ledger, Path::new("C:/unrelated")).is_none());
}

#[test]
fn controlled_applicability_never_equates_matching_inputs_with_success() {
    let runs = Runs::capture(&ledger(Path::new("C:/repo")), Path::new("C:/repo")).unwrap();
    let run = &runs.records[0];
    let current = run
        .record
        .result
        .as_ref()
        .unwrap()
        .snapshot
        .as_ref()
        .unwrap();
    assert_eq!(run.applicability(None), Applicability::Unknown);
    // Nonzero exit remains a failure even when inputs match.
    assert_eq!(run.applicability(Some(current)), Applicability::Matches);
    let mut changed = current.clone();
    changed.fingerprint.push('x');
    assert_eq!(run.applicability(Some(&changed)), Applicability::Changed);
    changed = current.clone();
    changed.root = "C:/other".into();
    assert_eq!(run.applicability(Some(&changed)), Applicability::Changed);
    for (change, expected) in [
        ("copy", Applicability::CopyChanged),
        ("cancel", Applicability::Incomplete),
        ("timeout", Applicability::Incomplete),
        ("descendants", Applicability::Incomplete),
        ("cleanup", Applicability::Incomplete),
        ("launch", Applicability::Incomplete),
        ("manifest", Applicability::Incomplete),
        ("unknown_inputs", Applicability::Incomplete),
        ("snapshot", Applicability::Unknown),
    ] {
        let mut run = run.clone();
        let result = run.record.result.as_mut().unwrap();
        match change {
            "copy" => result.inputs_unchanged = Some(false),
            "cancel" => result.outcome = Outcome::Cancelled,
            "timeout" => result.outcome = Outcome::TimedOut,
            "descendants" => result.outcome = Outcome::Descendants(0),
            "cleanup" => result.cleanup_error = Some("busy".into()),
            "launch" => result.started_at_ms = None,
            "manifest" => result.inputs = None,
            "unknown_inputs" => result.inputs_unchanged = None,
            "snapshot" => result.snapshot = None,
            _ => unreachable!(),
        }
        assert_eq!(run.applicability(Some(current)), expected, "{change}");
    }
}

#[test]
fn controlled_binding_does_not_override_changed_acceptance_requirements() {
    let source = crate::app::tests::session();
    let task = json!({"id":1,"workspace":"C:/repo","title":"Fix","goal":"Old goal","sessions":[source.id],
        "criteria":[],"status":"Active","archived":false,"created_at":10,"acceptance_revision":1});
    let mut task: crate::workflow::WorkItem = serde_json::from_value(task).unwrap();
    let (evidence, _) = Evidence::capture(
        Target {
            workspace: "C:/repo".into(),
            path: "a.rs".into(),
            source: "working-tree:All".into(),
        },
        fingerprint("patch"),
        Some(&source),
        &[task.clone()],
        None,
        50,
        &ledger(Path::new("C:/repo")),
    )
    .unwrap();
    task.goal = "Changed goal".into();
    assert_eq!(
        evidence.context_status(Some(&source), &[task]),
        Freshness::RequirementsChanged
    );
}
