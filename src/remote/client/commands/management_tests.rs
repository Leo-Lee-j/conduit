use super::*;

fn system() -> Value {
    json!({"api_version":"v1","host_epoch":"epoch","server_time":1000,"writable":true,
        "session_management":{"version":1},"engines":[{"id":"codex"}]})
}

#[test]
fn create_receipts_require_saved_session_and_exact_workspace_engine() {
    let command = Command::create(&system(), "workspace-1", "codex").unwrap();
    let mut receipt = json!({"id":command.key,"host_epoch":"epoch","state":"succeeded",
        "result":{"session_id":"42","saved":true,"workspace_id":"workspace-1","engine":"codex"}});
    assert_eq!(
        command.progress(&receipt).unwrap(),
        Progress::Created("42".into())
    );
    for (key, value) in [
        ("saved", json!(false)),
        ("workspace_id", json!("other")),
        ("engine", json!("claude")),
        ("session_id", json!("invalid/id")),
    ] {
        let mut changed = receipt.clone();
        changed["result"][key] = value;
        assert!(command.progress(&changed).is_err());
    }
    receipt["host_epoch"] = json!("restarted");
    assert_eq!(command.progress(&receipt).unwrap(), Progress::NeedsReview);
    assert!(Command::create(&system(), "workspace-1", "unknown").is_err());
    assert!(Command::create(&system(), "../other", "codex").is_err());
    let mut legacy = system();
    legacy["session_management"] = Value::Null;
    assert!(Command::create(&legacy, "workspace-1", "codex").is_err());
}

#[test]
fn metadata_uses_its_own_version_single_field_and_saved_receipt() {
    let metadata = json!({"session_id":"42","version":"\"metadata-3\""});
    for edit in [
        SessionEdit::Rename("  新名称 🙂  ".into()),
        SessionEdit::Pin(true),
        SessionEdit::Archive(false),
    ] {
        let command = Command::metadata(&system(), &metadata, edit).unwrap();
        assert_eq!(command.method, "PATCH");
        assert_eq!(command.version.as_deref(), Some("\"metadata-3\""));
        assert_eq!(command.path, "/sessions/42/metadata");
        assert_eq!(command.body.as_object().unwrap().len(), 1);
        assert!(command.sent_text().is_none());
        let mut receipt = json!({"id":command.key,"host_epoch":"epoch","state":"succeeded",
            "result":{"session_id":"42","saved":true}});
        assert_eq!(command.progress(&receipt).unwrap(), Progress::Succeeded);
        receipt["result"]["session_id"] = json!("43");
        assert!(command.progress(&receipt).is_err());
        receipt["result"]["session_id"] = json!("42");
        receipt["result"]["saved"] = json!(false);
        assert!(command.progress(&receipt).is_err());
    }
    for title in [
        "".into(),
        " \n ".into(),
        "two\nlines".into(),
        "a".repeat(81),
    ] {
        assert!(Command::metadata(&system(), &metadata, SessionEdit::Rename(title)).is_err());
    }
    assert!(Command::metadata(&system(), &metadata, SessionEdit::Rename("中".repeat(80))).is_ok());
}
