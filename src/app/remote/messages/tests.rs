use super::*;
use std::prelude::v1::test;

fn item(id: &str, kind: &str, text: &str) -> ChatItem {
    serde_json::from_value(json!({"key":id,"kind":kind,"text":text})).unwrap()
}

#[test]
fn tool_history_is_opt_in_and_keeps_source_order_and_cursor() {
    let mut messages = vec![item("u", "User", "work")];
    for n in 0..35 {
        let mut tool = item(&format!("t{n}"), "Tool", "exec_command");
        tool.input = "{\"cmd\":\"cargo test\"}".into();
        tool.status = ToolStatus::Completed;
        messages.push(tool);
    }
    messages.push(item("a", "Assistant", "done"));
    let legacy = page(&messages, None, false);
    assert_eq!(legacy["items"].as_array().unwrap().len(), 2);
    assert_eq!(legacy["items"][0]["id"], "u");
    assert_eq!(legacy["items"][1]["id"], "a");
    assert!(legacy["next_cursor"].is_null());

    let tail = page(&messages, None, true);
    assert_eq!(tail["items"].as_array().unwrap().len(), 30);
    assert_eq!(tail["items"][0]["id"], "t6");
    assert_eq!(tail["items"][29]["id"], "a");
    let cursor = tail["next_cursor"].as_str().unwrap().parse().unwrap();
    let earlier = page(&messages, Some(cursor), true);
    assert_eq!(earlier["items"].as_array().unwrap().len(), 7);
    assert_eq!(earlier["items"][6]["id"], "t5");
    assert!(earlier["next_cursor"].is_null());
}

#[test]
fn tool_projection_bounds_unicode_formats_output_and_separates_approval() {
    let mut message = item("tool", "Tool", "Bash");
    message.input = "中".repeat(20_000);
    message.detail = "\x1b[31merror\x1b[0m\r\n\t<script>literal</script>".into();
    message.status = ToolStatus::Failed;
    message.approval = Some(crate::domain::ToolApproval {
        request: "private-wire-id".into(),
        status: ApprovalStatus::Allowed,
        questions: vec![],
    });
    let result = tool(&message);
    assert_eq!(result["state"], "failed");
    assert_eq!(result["approval"], "allowed");
    assert_eq!(result["input"]["truncated"], true);
    assert!(result["input"]["text"].as_str().unwrap().len() <= MAX_TOOL_TEXT);
    assert_eq!(
        result["output"]["text"],
        "error\n    <script>literal</script>"
    );
    assert_eq!(result["output"]["truncated"], false);
    assert!(!result.to_string().contains("private-wire-id"));

    message.input = "\t".repeat(8192);
    message.detail = "x".repeat(50_000);
    let result = tool(&message);
    assert_eq!(
        result["input"]["text"].as_str().unwrap().len(),
        MAX_TOOL_TEXT
    );
    assert_eq!(result["input"]["truncated"], true);
    assert_eq!(result["output"]["truncated"], true);
}

#[test]
fn states_never_infer_success_from_approval_or_missing_result() {
    let cases = [
        ("running", "running"),
        ("输出中", "running"),
        ("completed", "completed"),
        ("已失败", "failed"),
        ("cancelled", "cancelled"),
        ("已中断", "interrupted"),
        ("denied", "denied"),
        ("未返回结果", "missing_result"),
        ("future", "unknown"),
        ("", "unknown"),
    ];
    for (status, state) in cases {
        let mut message = item("t", "Tool", "SomeProviderTool");
        message.status = status.into();
        assert_eq!(tool(&message)["state"], state);
    }
}

#[test]
fn secret_question_payload_and_answer_records_are_withheld() {
    let mut message = item("q", "Tool", "AskUserQuestion");
    message.input = "private question input".into();
    message.detail = "private answer output".into();
    message.approval = Some(crate::domain::ToolApproval {
        request: "secret-ticket".into(),
        status: ApprovalStatus::Answered,
        questions: vec![crate::domain::QuestionRecord {
            id: "secret-q".into(),
            header: "Secret".into(),
            question: "Password?".into(),
            options: vec![],
            multiple: false,
            secret: true,
            selected: vec![],
            answers: vec!["secret-answer".into()],
        }],
    });
    let result = tool(&message);
    assert_eq!(result["details_withheld"], true);
    assert_eq!(result["approval"], "answered");
    assert_eq!(result["input"]["text"], "");
    assert_eq!(result["output"]["text"], "");
    assert!(!result.to_string().contains("private"));
    assert!(!result.to_string().contains("secret-"));
}

#[test]
fn escaped_large_pages_fit_client_limit_and_do_not_skip_messages() {
    let messages: Vec<_> = (0..65)
        .map(|n| item(&n.to_string(), "Assistant", &"\0".repeat(32 * 1024)))
        .collect();
    let mut before = None;
    let mut collected = Vec::new();
    loop {
        let result = page(&messages, before, true);
        assert!(result.to_string().len() < MAX_PAGE_BYTES + 1024);
        let batch = result["items"].as_array().unwrap();
        assert!(!batch.is_empty());
        let mut ids: Vec<_> = batch
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect();
        ids.append(&mut collected);
        collected = ids;
        let Some(cursor) = result["next_cursor"].as_str() else {
            break;
        };
        let cursor = cursor.parse().unwrap();
        assert!(before.is_none_or(|before| cursor < before));
        before = Some(cursor);
    }
    assert_eq!(
        collected,
        (0..65).map(|n| n.to_string()).collect::<Vec<_>>()
    );
}
