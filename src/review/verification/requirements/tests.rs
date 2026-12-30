use super::*;
use crate::review::{
    Target,
    evidence::Evidence,
    fingerprint,
    verification::{Ledger, ResultRecord, evidence::Runs},
};
use serde_json::json;

fn session() -> SessionRecord {
    crate::app::tests::session()
}

fn task(session: &SessionRecord) -> WorkItem {
    serde_json::from_value(json!({"id":3,"workspace":"C:/repo", "title":"Fix", "goal":"Keep drafts",
        "branch":"feature/fix", "sessions":[session.id], "criteria":[{"id":7,"text":"Cancel preserves the draft", "done":false}],
        "status":"Active", "archived":false, "created_at":10, "acceptance_revision":2})).unwrap()
}

fn capture(source: Option<&SessionRecord>, tasks: &[WorkItem]) -> Requirements {
    Requirements::capture(Path::new("C:/repo"), source, tasks).unwrap()
}

fn evidence(source: &SessionRecord, tasks: &[WorkItem], ledger: &Ledger) -> (Evidence, String) {
    Evidence::capture(
        Target {
            workspace: "C:/repo".into(),
            path: "a.rs".into(),
            source: "remote".into(),
        },
        fingerprint("patch"),
        Some(source),
        tasks,
        None,
        50,
        ledger,
    )
    .unwrap()
}

fn status(requirements: &Requirements, source: &SessionRecord, tasks: &[WorkItem]) -> Status {
    let (evidence, _) = evidence(source, tasks, &Ledger::default());
    requirements.status(
        evidence.binding.source.as_ref(),
        &evidence.binding.requirements,
    )
}

#[test]
fn controlled_requirements_preserve_text_and_match_review_scope_without_acceptance_marks() {
    let source = session();
    let mut tasks = vec![task(&source)];
    for field in ["workspace", "archived", "sessions"] {
        let mut excluded = tasks[0].clone();
        excluded.id += tasks.len() as u64;
        match field {
            "workspace" => excluded.workspace = "C:/other".into(),
            "archived" => excluded.archived = true,
            _ => excluded.sessions.clear(),
        }
        tasks.push(excluded);
    }
    let captured = capture(Some(&source), &tasks);
    assert_eq!(captured.tasks.len(), 1);
    assert_eq!(
        captured.tasks[0].criteria,
        vec![(7, "Cancel preserves the draft".into())]
    );
    assert_eq!(status(&captured, &source, &tasks), Status::Matches);
    tasks[0].criteria[0].done = true;
    tasks[0].criteria[0].accepted_at = Some(100);
    tasks[0].status = crate::workflow::TaskStatus::Done;
    tasks[0].title = "Renamed display title".into();
    assert_eq!(captured, capture(Some(&source), &tasks));
    assert_eq!(status(&captured, &source, &tasks), Status::Matches);
    let encoded = serde_json::to_string(&captured).unwrap();
    assert!(!encoded.contains("accepted_at") && !encoded.contains("done"));
    let restored: Requirements = serde_json::from_str(&encoded).unwrap();
    assert_eq!(restored, captured);
}

#[test]
fn controlled_requirements_detect_edits_reversions_membership_and_reused_identities() {
    let source = session();
    let task = task(&source);
    let captured = capture(Some(&source), std::slice::from_ref(&task));
    for change in 0..9 {
        let mut tasks = vec![task.clone()];
        match change {
            0 => tasks[0].goal.push('!'),
            1 => tasks[0].criteria[0].text.push('!'),
            2 => tasks[0].criteria[0].id += 1,
            3 => tasks[0].branch = None,
            4 => tasks[0].created_at += 1,
            5 => tasks[0].acceptance_revision += 1, // Edit then revert is still a new revision.
            6 => tasks[0].sessions.clear(),
            7 => tasks[0].archived = true,
            _ => {
                let mut added = task.clone();
                added.id += 1;
                tasks.push(added);
            }
        }
        assert_eq!(
            status(&captured, &source, &tasks),
            Status::Changed,
            "change {change}"
        );
    }
    let mut reused = source.clone();
    reused.created_at += 1;
    assert_eq!(status(&captured, &reused, &[task]), Status::DifferentSource);
    assert_eq!(captured.tasks[0].goal, "Keep drafts");
}

#[test]
fn controlled_requirements_distinguish_empty_unknown_and_invalid_snapshots() {
    let source = session();
    let empty = capture(Some(&source), &[]);
    assert_eq!(status(&empty, &source, &[]), Status::Empty);
    assert_eq!(
        status(&capture(None, &[task(&source)]), &source, &[]),
        Status::Unknown
    );
    let mut archived = source.clone();
    archived.archived = true;
    assert!(Requirements::capture(Path::new("C:/repo"), Some(&archived), &[]).is_err());
    let captured = capture(Some(&source), &[task(&source)]);
    let mut altered = captured.clone();
    altered.tasks[0].criteria[0].1.push('!');
    assert!(altered.validate().is_err());
    assert_eq!(status(&altered, &source, &[task(&source)]), Status::Unknown);
    let mut duplicate = captured.clone();
    duplicate.tasks.push(duplicate.tasks[0].clone());
    assert!(duplicate.validate().is_err());
}

#[test]
fn controlled_requirements_reject_oversized_text_and_metadata_without_truncation() {
    let source = session();
    let mut large = task(&source);
    large.criteria[0].text = "界".repeat(MAX_BYTES);
    assert!(Requirements::capture(Path::new("C:/repo"), Some(&source), &[large]).is_err());
    let mut full = task(&source);
    full.goal = "x".repeat(32 * 1024);
    full.criteria = (1..=50)
        .map(|id| {
            let mut c = full.criteria[0].clone();
            c.id = id;
            c.text = "y".repeat(1024);
            c
        })
        .collect();
    assert!(Requirements::capture(Path::new("C:/repo"), Some(&source), &[full]).is_ok());
    let tasks: Vec<_> = (0..1000)
        .map(|id| {
            let mut t = task(&source);
            t.id = id;
            t.goal.clear();
            t.criteria.clear();
            t
        })
        .collect();
    assert!(Requirements::capture(Path::new("C:/repo"), Some(&source), &tasks).is_err());
}

#[test]
fn controlled_requirements_details_show_text_and_revisions_in_both_languages() {
    let source = session();
    let captured = capture(Some(&source), &[task(&source)]);
    for locale in ["en", "zh-CN"] {
        let _locale = crate::test_support::scoped(locale);
        let details = captured.details();
        assert!(details.contains("Keep drafts"));
        assert!(details.contains("Cancel preserves the draft"));
        assert!(details.contains("feature/fix"));
        assert!(details.contains("#3") && details.contains('2'));
        assert!(!details.contains("%{") && !details.contains("{id}"));
        assert!(!details.contains(&captured.tasks[0].identity.fingerprint));
    }
}

#[test]
fn controlled_requirements_bind_to_model_materials_preserve_history_and_detect_tampering() {
    let _locale = crate::test_support::scoped("en");
    let source = session();
    let task = task(&source);
    let mut ledger = super::super::evidence::tests::ledger(Path::new("C:/repo"));
    ledger.records[0].requirements = Some(capture(Some(&source), std::slice::from_ref(&task)));
    let (bound, context) = evidence(&source, std::slice::from_ref(&task), &ledger);
    assert!(context.contains("Cancel preserves the draft"));
    assert!(context.contains(&Status::Matches.label()));
    let run = &bound.binding.controlled.as_ref().unwrap().records[0];
    assert_eq!(run.requirements_status(&bound.binding), Status::Matches);
    let mut changed = task.clone();
    changed.criteria[0].text = "New acceptance requirement".into();
    let (new_review, context) = evidence(&source, &[changed], &ledger);
    assert!(context.contains(&Status::Changed.label()));
    assert_eq!(
        run.requirements_status(&new_review.binding),
        Status::Changed
    );
    assert!(ledger.remove(Path::new("C:/repo"), &run.record.id));
    let restored: Evidence = serde_json::from_slice(&serde_json::to_vec(&bound).unwrap()).unwrap();
    assert!(restored.valid(&restored.binding.target, &restored.binding.patch));
    let mut altered = restored.clone();
    altered.binding.controlled.as_mut().unwrap().records[0]
        .record
        .requirements
        .as_mut()
        .unwrap()
        .tasks[0]
        .goal
        .push('!');
    assert!(!altered.valid(&altered.binding.target, &altered.binding.patch));
    let legacy = super::super::evidence::tests::ledger(Path::new("C:/repo"));
    let encoded = serde_json::to_value(&legacy.records[0]).unwrap();
    assert!(encoded.get("requirements").is_none());
    let (legacy_review, _) = evidence(&source, &[task], &legacy);
    assert_eq!(
        legacy_review.binding.controlled.as_ref().unwrap().records[0]
            .requirements_status(&legacy_review.binding),
        Status::Unknown
    );
}

#[test]
fn controlled_requirements_respect_existing_bound_run_budget_with_explicit_omission() {
    let source = session();
    let mut task = task(&source);
    task.goal = "x".repeat(3000);
    let mut ledger = super::super::evidence::tests::ledger(Path::new("C:/repo"));
    ledger.records[0].requirements = Some(capture(Some(&source), &[task]));
    let mut second = ledger.records[0].clone();
    second.id.push('2');
    ledger.records.push(second);
    let runs = Runs::capture(&ledger, Path::new("C:/repo")).unwrap();
    assert_eq!(runs.records.len(), 1);
    assert_eq!(runs.omitted, 1);
    assert!(serde_json::to_vec(&runs).unwrap().len() <= 6 * 1024);
    assert_eq!(
        runs.records[0].record.requirements.as_ref().unwrap().tasks[0]
            .goal
            .len(),
        3000
    );
}

#[test]
fn controlled_requirements_prevent_rebinding_completion_and_preserve_request_snapshot() {
    let source = session();
    let config = crate::run_configs::RunConfig {
        id: 0,
        workspace: "C:/repo".into(),
        name: "Check".into(),
        cwd: String::new(),
        env: vec![],
        ready: None,
        template: crate::run_configs::Template::Command {
            program: "test.exe".into(),
            args: vec![],
        },
    };
    let captured = capture(Some(&source), &[task(&source)]);
    let mut ledger = Ledger::default();
    let mut invalid = captured.clone();
    invalid.tasks[0].goal.push('!');
    assert!(ledger.reserve(&config, Some(invalid)).is_err());
    assert!(ledger.records().is_empty());
    let request = ledger.reserve(&config, Some(captured.clone())).unwrap();
    let mut rebound = request.clone();
    rebound.requirements = None;
    assert!(!ledger.finish(&rebound, ResultRecord::empty()));
    assert!(ledger.active(&request.id));
    assert!(ledger.finish(&request, ResultRecord::empty()));
    assert_eq!(ledger.records()[0].requirements.as_ref(), Some(&captured));
}
