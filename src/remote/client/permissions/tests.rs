use super::*;
use crate::remote::client::commands::Command;
use serde_json::json;

fn value() -> Value {
    json!({"session_id":"42","version":"\"p1\"","engine":"codex","permission":"workspace_write",
        "choices":["read_only","workspace_write","full_access"],"confined":false,"can_change":true})
}

#[test]
fn execution_permission_snapshots_reject_invalid_and_inconsistent_policies() {
    let parsed = Permissions::parse(value(), "42").unwrap();
    assert_eq!(parsed.provider(), Some(Provider::Codex));
    for (key, invalid) in [
        ("session_id", json!("43")),
        ("engine", json!("unknown")),
        ("version", json!("bad\nversion")),
        ("permission", json!("invented")),
        ("permission", json!(null)),
        (
            "choices",
            json!(["read_only", "full_access", "full_access"]),
        ),
        ("choices", json!(["read_only"])),
        ("confined", json!(true)),
    ] {
        let mut data = value();
        data[key] = invalid;
        assert!(Permissions::parse(data, "42").is_err(), "{key}");
    }
    let mut confined = value();
    confined["confined"] = json!(true);
    confined["choices"] = json!(["workspace_write"]);
    confined["can_change"] = json!(false);
    assert!(Permissions::parse(confined.clone(), "42").is_ok());
    confined["permission"] = json!("read_only");
    confined["choices"] = json!(["read_only"]);
    assert!(Permissions::parse(confined.clone(), "42").is_ok());
    confined["choices"] = json!(["full_access"]);
    confined["permission"] = json!("full_access");
    assert!(Permissions::parse(confined, "42").is_err());
    let mut busy = parsed.clone();
    busy.can_change = false;
    assert!(parsed.same_selection(&busy));
    busy.version = "\"p2\"".into();
    assert!(!parsed.same_selection(&busy));
}

#[test]
fn execution_permission_commands_require_control_and_preserve_action_identity() {
    let mut system =
        json!({"api_version":"v1","host_epoch":"epoch","writable":true,"server_time":1000});
    let mut state = Permissions::parse(value(), "42").unwrap();
    let command = Command::permission(&system, &state, PermissionLevel::FullAccess).unwrap();
    assert!(command.edits_permission());
    assert!(!command.edits_model());
    assert!(!command.edits_metadata());
    assert!(command.sent_text().is_none());
    // Read-only devices cannot turn a session setting into a device control grant.
    system["writable"] = json!(false);
    assert!(Command::permission(&system, &state, PermissionLevel::FullAccess).is_err());
    system["writable"] = json!(true);
    state.can_change = false;
    assert!(Command::permission(&system, &state, PermissionLevel::FullAccess).is_err());
    state.can_change = true;
    state.confined = true;
    assert!(Command::permission(&system, &state, PermissionLevel::WorkspaceWrite).is_err());
    // A ticket named permission is still an approval, never a settings write.
    let approval = Command::new(
        &system,
        &json!({"id":"42","run_id":"run"}),
        Some("permission"),
        crate::remote::client::commands::Action::Decide(true),
    )
    .unwrap();
    assert!(!approval.edits_permission());
}
