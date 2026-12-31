use super::*;
use crate::{task_list, workflow::TaskStatus};
use serde_json::json;

fn session(messages: Value) -> SessionRecord {
    let mut session = crate::app::tests::session();
    session.messages = serde_json::from_value(messages).unwrap();
    session
}

fn task(session: &SessionRecord) -> WorkItem {
    WorkItem {
        id: 7,
        workspace: "C:/project".into(),
        title: "Repair handoff".into(),
        goal: "Keep the original constraints".into(),
        branch: Some("feature/handoff".into()),
        sessions: vec![session.id],
        criteria: vec![super::super::Criterion {
            id: 3,
            text: "Do not change the database schema".into(),
            done: true,
            accepted_at: Some(123),
        }],
        status: TaskStatus::Review,
        archived: false,
        created_at: 1,
        origin: None,
        check_source: None,
        acceptance_revision: 2,
        acceptance_history: vec![],
    }
}

#[test]
fn handoff_preserves_requests_tasks_and_unknown_verification_with_sources() {
    let _locale = crate::test_support::scoped("en");
    let mut session = session(json!([
        {"key":"u1","kind":"User","text":"Fix the bug.\n\nKeep public APIs unchanged.","created_at":1700000000},
        {"key":"cmd1","kind":"Tool","text":"Bash","input":"{\"command\":\"cargo test\"}","detail":"all tests passed","status":"已完成"},
        {"key":"cmd2","kind":"Tool","text":"shell","input":"{\"command\":\"cargo check\",\"cwd\":\"C:/project\"}","detail":"{\"exitCode\":1,\"output\":\"private compiler output\"}","status":"已失败"},
        {"key":"write","kind":"Tool","text":"Write","input":"{\"file_path\":\"src/main.rs\",\"content\":\"private file body\"}","status":"已拒绝"},
        {"key":"reason","kind":"Reasoning","text":"private reasoning"},
        {"key":"mcp","kind":"Tool","text":"mcp__server__exec","input":"{\"server\":\"remote\",\"command\":\"private remote command\"}"},
        {"key":"assistant","kind":"Assistant","text":"I chose to keep the existing API."},
        {"key":"u2","kind":"User","text":"Also preserve drafts."}
    ]));
    session.task_list = Some(task_list::Snapshot {
        persistent: true,
        steps: vec![task_list::Task {
            id: "todo-2".into(),
            text: "Confirm cancellation".into(),
            status: task_list::Status::Pending,
            blocked_by: vec!["todo-1".into()],
            ..Default::default()
        }],
        ..Default::default()
    });
    let own = task(&session);
    let mut other_workspace = own.clone();
    other_workspace.workspace = "C:/other".into();
    other_workspace.goal = "unrelated workspace".into();
    let mut other_session = own.clone();
    other_session.sessions = vec![session.id + 99];
    other_session.goal = "unrelated session".into();
    let mut archived = own.clone();
    archived.archived = true;
    archived.goal = "archived requirement".into();
    let output = handoff(
        Path::new("C:/project"),
        &session,
        7,
        &[own, other_workspace, other_session, archived],
        "Keep migrations reversible.\n## Pending checks",
    )
    .unwrap();
    for expected in [
        "> Fix the bug.\n> \n> Keep public APIs unchanged.",
        "> Also preserve drafts.",
        "> Keep migrations reversible.\n> ## Pending checks",
        "Message 1 · ID \"u1\" · Unix time 1700000000",
        "Task #7 · acceptance revision 2",
        "- [x] #3\n> Do not change the database schema",
        "Confirm cancellation",
        "Blocked by task IDs: [\"todo-1\"]",
        "Recorded exit code: Unknown / not recorded",
        "Recorded exit code: 1",
        "src/main.rs",
        "I chose to keep the existing API.",
        "The code revision at execution was not captured",
    ] {
        assert!(output.contains(expected), "Missing {expected}: {output}");
    }
    for excluded in [
        "private compiler output",
        "private file body",
        "private reasoning",
        "private remote command",
        "unrelated workspace",
        "unrelated session",
        "archived requirement",
        "all tests passed",
    ] {
        assert!(!output.contains(excluded), "Leaked {excluded}");
    }
    assert!(output.contains("Tool/error records not transferred: 1"));
}

#[test]
fn historical_handoff_does_not_leak_later_messages_tasks_or_plans() {
    let _locale = crate::test_support::scoped("en");
    let mut session = session(json!([
        {"key":"first","kind":"User","text":"original request"},
        {"key":"reply","kind":"Assistant","text":"original decision"},
        {"key":"later","kind":"User","text":"future request"},
        {"key":"check","kind":"Tool","text":"Bash","input":"{\"command\":\"future check\"}","detail":"{\"exit_code\":0}"}
    ]));
    session.task_list = Some(task_list::Snapshot {
        persistent: true,
        steps: vec![task_list::Task {
            text: "future plan".into(),
            ..Default::default()
        }],
        ..Default::default()
    });
    let output = handoff(Path::new("C:/project"), &session, 1, &[task(&session)], "").unwrap();
    assert!(output.contains("historical message boundary"));
    assert!(output.contains("original request") && output.contains("original decision"));
    for excluded in [
        "future request",
        "future check",
        "future plan",
        "Keep the original constraints",
    ] {
        assert!(!output.contains(excluded));
    }
    let output = handoff(Path::new("C:/project"), &session, 3, &[], "").unwrap();
    assert!(output.contains("Recorded exit code: 0"));
    assert!(output.contains("future plan"));
    session.task_list.as_mut().unwrap().persistent = false;
    session.task_list.as_mut().unwrap().turn = Some("first".into());
    assert!(
        !handoff(Path::new("C:/project"), &session, 3, &[], "")
            .unwrap()
            .contains("future plan")
    );
}

#[test]
fn handoff_preserves_required_unicode_text_and_reports_optional_omissions() {
    let _locale = crate::test_support::scoped("zh-CN");
    let request = "约束🦀\n".repeat(3000);
    let mut session = session(json!([
        {"key":"first","kind":"User","text":request},
        {"key":"old","kind":"Assistant","text":"文".repeat(MAX_CONTEXT_BYTES)},
        {"key":"recent","kind":"Assistant","text":"keep recent decision"}
    ]));
    for i in 0..60 {
        session.messages.push(
            serde_json::from_value(json!({
                "key":format!("check-{i}"),"kind":"Tool","text":"Bash",
                "input":json!({"command":format!("check-{i}")}).to_string(),
                "detail":"{\"exitCode\":0}","status":"已完成"
            }))
            .unwrap(),
        );
    }
    let last = session.messages.len() - 1;
    let output = handoff(Path::new("C:/project"), &session, last, &[], "").unwrap();
    assert!(output.len() <= MAX_CONTEXT_BYTES);
    assert!(output.contains(&quote(&request)));
    assert!(output.contains("keep recent decision"));
    assert!(output.contains("省略了 1 条消息"));
    assert!(output.contains("未转移的工具／错误记录：12 条"));
    assert!(output.contains("check-59"));
    assert!(!output.contains("check-0\""));
    session.messages[0].text = "长".repeat(MAX_CONTEXT_BYTES);
    assert_eq!(
        handoff(Path::new("C:/project"), &session, last, &[], "").unwrap_err(),
        label("workflow.handoff_required_limit")
    );
    session.transcript.loaded = false;
    assert!(handoff(Path::new("C:/project"), &session, last, &[], "").is_err());
}

#[test]
fn handoff_keeps_failed_unknown_and_denied_statuses_without_inventing_success() {
    let _locale = crate::test_support::scoped("en");
    let session = session(json!([
        {"key":"u","kind":"User","text":"verify"},
        {"key":"denied","kind":"Tool","text":"Bash","input":"{\"cmd\":\"cargo test denied\"}","status":"已拒绝","approval":{"request":"r","status":"已允许","questions":[]}},
        {"key":"running","kind":"Tool","text":"Bash","input":"{\"command\":\"cargo test running\"}","status":"运行中","detail":"{\"exitCode\":null}"},
        {"key":"edit","kind":"Tool","text":"fileChange","input":"[{\"path\":\"src/lib.rs\",\"diff\":\"do not copy diff\"}]","status":"已完成"},
        {"key":"err","kind":"Error","text":"compiler could not start"}
    ]));
    let output = handoff(Path::new("C:/project"), &session, 4, &[], "").unwrap();
    assert_eq!(
        output
            .matches("Recorded exit code: Unknown / not recorded")
            .count(),
        2
    );
    assert!(!output.contains("Recorded exit code: 0"));
    assert!(output.contains("src/lib.rs") && output.contains("compiler could not start"));
    assert!(!output.contains("do not copy diff"));
}

#[test]
fn handoff_reserves_evidence_space_for_a_recent_failure_at_the_selected_boundary() {
    let _locale = crate::test_support::scoped("en");
    let mut session = session(json!([
        {"key":"first","kind":"User","text":"first request"},
        {"key":"older","kind":"Error","text":"older failure"},
        {"key":"retry","kind":"User","text":"retry"},
        {"key":"bad","kind":"Tool","text":"Bash","input":"{\"command\":\"cargo check\"}","detail":"{\"exitCode\":1}","status":"已完成"},
        {"key":"later","kind":"User","text":"another request"},
        {"key":"cancel","kind":"Tool","text":"Bash","input":"{\"command\":\"cancelled\"}","detail":"{\"exitCode\":130}","status":"已取消"}
    ]));
    for i in 0..10 {
        session.messages.push(
            serde_json::from_value(json!({
                "key":format!("ok-{i}"), "kind":"Tool", "text":"Bash",
                "input":json!({"command":"x".repeat(4000)}).to_string(),
                "detail":"{\"exitCode\":0}", "status":"已完成"
            }))
            .unwrap(),
        );
    }
    session.messages.push(
        serde_json::from_value(json!({
            "key":"future","kind":"Error","text":"future failure"
        }))
        .unwrap(),
    );
    for through in [5, session.messages.len() - 2] {
        let output = handoff(Path::new("C:/project"), &session, through, &[], "").unwrap();
        assert!(output.contains("Nearest preceding user message: 3"));
        assert_eq!(output.matches("cargo check").count(), 1);
        assert!(output.contains("Recorded exit code: 1"));
        assert!(!output.contains("future failure"));
        if through > 5 {
            assert!(
                output.contains("ok-9") && output.contains("Tool/error records not transferred:")
            );
            assert!(output.len() <= MAX_CONTEXT_BYTES);
        }
    }
}

#[test]
fn handoff_bounds_large_payloads_and_keeps_task_requirements_atomic() {
    let _locale = crate::test_support::scoped("en");
    let mut session = session(json!([
        {"key":"u","kind":"User","text":"Keep the requirements"},
        {"key":"huge","kind":"Tool","text":"Write","input":json!({"file_path":"large.rs","content":"x".repeat(MAX_TOOL_JSON)}).to_string()},
        {"key":"opaque","kind":"Tool","text":"mcp__exec","input":"{\"command\":\"private opaque input\"}"},
        {"key":"check","kind":"Tool","text":"Bash","input":"{\"command\":\"cargo test\"}","detail":json!({"exitCode":0,"output":"x".repeat(MAX_TOOL_JSON)}).to_string(),"status":"已完成"}
    ]));
    let output = handoff(Path::new("C:/project"), &session, 3, &[], "").unwrap();
    assert!(output.contains("Tool/error records not transferred: 2"));
    assert!(output.contains("Recorded exit code: Unknown / not recorded"));
    assert!(!output.contains("large.rs") && !output.contains("private opaque input"));
    let mut requirement = task(&session);
    requirement.goal = "x".repeat(MAX_CONTEXT_BYTES);
    assert_eq!(
        handoff(Path::new("C:/project"), &session, 3, &[requirement], "").unwrap_err(),
        label("workflow.handoff_required_limit")
    );
    session.messages[0].key = "id\n## forged heading".into();
    let output = handoff(Path::new("C:/project"), &session, 3, &[], "").unwrap();
    assert!(output.contains("id\\n## forged heading"));
    assert!(!output.contains("\n## forged heading"));
}
