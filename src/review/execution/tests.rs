use super::*;
use serde_json::json;

pub(crate) fn source() -> SessionRecord {
    let mut session = crate::app::tests::session();
    session.provider = Provider::Codex;
    session.messages = serde_json::from_value(json!([
        {"key":"old-user", "kind":"User", "text":"Old request"},
        {"key":"old-test", "kind":"Tool", "text":"cargo test", "status":"已完成",
         "input":json!({"command":"cargo test", "cwd":"C:/old"}).to_string(),
         "detail":json!({"exitCode":0,"output":"old result"}).to_string()},
        {"key":"user", "kind":"User", "text":"Verify the repair"},
        {"key":"test", "kind":"Tool", "created_at":42, "text":"cargo test", "status":"已完成",
         "input":json!({"command":"cargo test", "cwd":"C:/project"}).to_string(),
         "detail":json!({"exitCode":0,"output":"3 passed"}).to_string()},
        {"key":"reply", "kind":"Assistant", "text":"All tests passed, including unrecorded tests"}
    ]))
    .unwrap();
    session
}

#[test]
fn records_only_process_results_from_the_latest_user_turn() {
    let mut source = source();
    let capture = Commands::capture(&source);
    assert_eq!(capture.user_message.as_deref(), Some("user"));
    assert_eq!(capture.records.len(), 1);
    let record = &capture.records[0];
    assert_eq!(record.message, "test");
    assert_eq!(record.command, "cargo test");
    assert_eq!(record.cwd.as_deref(), Some("C:/project"));
    assert_eq!(record.observed_at, Some(42));
    assert_eq!(record.exit_code, 0);
    assert_eq!(record.output.as_deref(), Some("3 passed"));
    assert!(record.matches(&source));
    assert!(record.matches_turn(&source, "user"));
    assert!(!record.matches_turn(&source, "old-user"));
    source.messages[3].detail = json!({"exitCode":2,"output":"failed"}).to_string();
    source.messages[3].status = ToolStatus::Failed;
    let failed = Commands::capture(&source);
    assert_eq!(failed.records[0].exit_code, 2);
    assert_eq!(failed.records[0].status, ToolStatus::Failed);
    assert!(!record.matches(&source));
    // Envelope failure is retained even with exit code zero; no success verdict is invented.
    source.messages[3].detail = json!({"exitCode":0}).to_string();
    assert_eq!(
        Commands::capture(&source).records[0].status,
        ToolStatus::Failed
    );
}

#[test]
fn completed_envelopes_prose_cancellation_and_missing_exit_codes_are_not_process_evidence() {
    for detail in [
        "tests passed".into(),
        json!({"output":"tests passed"}).to_string(),
        json!({"exitCode":"0"}).to_string(),
        json!({"exitCode":0,"exit_code":1}).to_string(),
        json!({"exitCode":0,"session_id":45}).to_string(),
    ] {
        let mut source = source();
        source.messages[3].detail = detail;
        let capture = Commands::capture(&source);
        assert!(capture.records.is_empty());
        assert_eq!(capture.unavailable, 1);
    }
    for status in [
        "运行中",
        "输出中",
        "已取消",
        "已中断",
        "已拒绝",
        "未返回结果",
        "aborted",
        "future",
    ] {
        let mut source = source();
        source.messages[3].status = status.into();
        assert!(Commands::capture(&source).records.is_empty(), "{status}");
    }
    let mut source = source();
    source.messages[3].approval = Some(
        serde_json::from_value(json!({
            "request":"approval", "status":"已拒绝", "title":"Run command", "detail":""
        }))
        .unwrap(),
    );
    assert!(Commands::capture(&source).records.is_empty());
}

#[test]
fn native_results_do_not_invent_cwd_or_trust_stdout_json_and_mcp_data() {
    let mut source = source();
    source.messages[3].input = json!({"command":"cargo test"}).to_string();
    source.messages[3].detail = json!({"exitCode":0}).to_string();
    let capture = Commands::capture(&source);
    assert_eq!(capture.records.len(), 1);
    assert!(capture.records[0].cwd.is_none());
    assert!(capture.records[0].output.is_none());
    source.provider = Provider::Claude;
    source.messages[3].text = "Bash".into();
    let capture = Commands::capture(&source);
    assert!(
        capture.records.is_empty(),
        "JSON printed to stdout is not an exit code"
    );
    assert_eq!(capture.unavailable, 1);
    source.messages[3].input = json!({"command":"cargo test","server":"mcp"}).to_string();
    assert!(Commands::capture(&source).records.is_empty());
    source.messages[3].input = json!({"command":"cargo test"}).to_string();
    source.messages[3].text = "arbitrary_tool".into();
    assert!(Commands::capture(&source).records.is_empty());
    source.messages[3].text = "Bash".into();
    source.messages[3].kind = ItemKind::Assistant;
    assert!(Commands::capture(&source).records.is_empty());
}

#[test]
fn bounded_previews_preserve_full_result_fingerprints_and_count_omissions() {
    let mut source = source();
    source.messages[3].detail = json!({"exitCode":0,"output":"中".repeat(1000)}).to_string();
    let capture = Commands::capture(&source);
    let record = &capture.records[0];
    assert!(record.output_truncated);
    assert_eq!(record.output_bytes, 3000);
    assert_eq!(record.output.as_ref().unwrap().len(), MAX_OUTPUT_BYTES);
    assert_eq!(
        record.result_fingerprint,
        fingerprint(&source.messages[3].detail)
    );
    source.messages[3].detail.push(' ');
    assert!(!record.matches(&source));
    source.messages[3].detail = json!({"exitCode":0,"output":"short"}).to_string();
    for i in 0..MAX_RECORDS + 3 {
        let mut record = source.messages[3].clone();
        record.key = format!("test-{i}");
        source.messages.push(record);
    }
    let capture = Commands::capture(&source);
    assert_eq!(capture.records.len(), MAX_RECORDS);
    assert_eq!(capture.omitted, 4);
    assert_eq!(capture.records.last().unwrap().message, "test-10");
    assert!(serde_json::to_vec(&capture).unwrap().len() <= MAX_RECORD_BYTES);
    source.messages.truncate(4);
    source.messages[3].detail = "x".repeat(MAX_PAYLOAD_BYTES + 1);
    let capture = Commands::capture(&source);
    assert!(capture.records.is_empty());
    assert_eq!(capture.omitted, 1);
}

#[test]
fn missing_history_and_duplicate_ids_never_establish_provenance() {
    let mut source = source();
    source.messages.push(source.messages[3].clone());
    assert!(Commands::capture(&source).records.is_empty());
    source.messages.pop();
    let record = Commands::capture(&source).records.remove(0);
    source.messages.push(source.messages[3].clone());
    assert!(!record.matches(&source));
    source.messages.pop();
    source.messages.push(source.messages[2].clone());
    assert!(!record.matches_turn(&source, "user"));
    source.transcript.loaded = false;
    assert_eq!(Commands::capture(&source), Commands::default());
    source.transcript.loaded = true;
    source.messages.retain(|m| m.kind != ItemKind::User);
    assert_eq!(Commands::capture(&source), Commands::default());
}

#[test]
fn scan_and_serialized_budgets_are_bounded_and_report_incomplete_coverage() {
    let mut source = source();
    source.messages.truncate(4);
    for i in 0..300 {
        let mut record = source.messages[3].clone();
        record.key = format!("tool-{i}");
        record.input = json!({"command":"x".repeat(MAX_COMMAND_BYTES)}).to_string();
        record.text = "x".repeat(MAX_COMMAND_BYTES);
        record.detail = json!({"exitCode":0,"output":"x".repeat(8000)}).to_string();
        source.messages.push(record);
    }
    let capture = Commands::capture(&source);
    assert_eq!(capture.skipped_messages, 45);
    assert!(capture.omitted > 240);
    assert!(!capture.records.is_empty());
    assert!(serde_json::to_vec(&capture).unwrap().len() <= MAX_RECORD_BYTES);
}
