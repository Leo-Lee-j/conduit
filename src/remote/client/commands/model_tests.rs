use super::*;
use crate::{providers::ModelChannel, remote::client::models::Catalog};

#[test]
fn model_command_binds_selection_version_and_saved_receipt() {
    let system =
        json!({"api_version":"v1","host_epoch":"epoch","writable":true,"server_time":1000});
    let mut catalog = Catalog::parse(json!({"session_id":"42","version":"\"model-v1\"","engine":"claude",
        "channel":"cli","model":null,"can_change":true,"channels":[{"id":"cli","name":"CLI","models":[]},
            {"id":{"provider":"work"},"name":"Work","models":[{"id":"model/a","name":"Model A"}]}]}), "42").unwrap();
    let channel = ModelChannel::Provider("work".into());
    let command = Command::model(&system, &catalog, &channel, Some("model/a"), None).unwrap();
    assert_eq!(command.path, "/sessions/42/models");
    assert_eq!(command.method, "PATCH");
    assert_eq!(command.version.as_deref(), Some("\"model-v1\""));
    assert_eq!(
        command.body,
        json!({"channel":{"provider":"work"},"model":"model/a"})
    );
    assert!(command.edits_model());
    assert!(!command.edits_metadata());
    assert!(command.sent_text().is_none());
    assert!(
        Command::model(&system, &catalog, &channel, None, None)
            .unwrap()
            .body["model"]
            .is_null()
    );
    assert!(Command::model(&system, &catalog, &ModelChannel::Cli, Some("model/a"), None).is_err());
    catalog.can_change = false;
    assert!(Command::model(&system, &catalog, &channel, None, None).is_err());
    let mut receipt = json!({"id":command.key,"host_epoch":"epoch","state":"succeeded","result":{"session_id":"42","saved":true}});
    assert_eq!(command.progress(&receipt).unwrap(), Progress::Succeeded);
    receipt["result"]["saved"] = json!(false);
    assert!(command.progress(&receipt).is_err());
    receipt["result"] = json!({"session_id":"43","saved":true});
    assert!(command.progress(&receipt).is_err());
    receipt["host_epoch"] = json!("restarted");
    assert_eq!(command.progress(&receipt).unwrap(), Progress::NeedsReview);
    for ticket in ["models", "metadata"] {
        let approval = Command::new(
            &system,
            &json!({"id":"42","run_id":"run"}),
            Some(ticket),
            Action::Decide(true),
        )
        .unwrap();
        assert!(!approval.edits_metadata());
        assert!(!approval.edits_model());
        let receipt = json!({"id":approval.key,"host_epoch":"epoch","state":"succeeded",
            "result":{"session_id":"42","run_id":"run","ticket":ticket,"submitted":true}});
        assert_eq!(approval.progress(&receipt).unwrap(), Progress::Succeeded);
    }
}

#[test]
fn reasoning_commands_use_exact_levels_and_reject_unadvertised_or_read_only_changes() {
    use crate::providers::ReasoningEffort::{Default, High, Low, None as NoReasoning};
    let mut system =
        json!({"api_version":"v1","host_epoch":"epoch","writable":true,"server_time":1000});
    let mut catalog = Catalog::parse(json!({"session_id":"42","version":"\"m1\"","engine":"codex",
        "channel":"cli","model":null,"can_change":true,"reasoning_effort":"default",
        "channels":[{"id":"cli","name":"CLI","models":[],"reasoning":{"levels":["none","low"],"default":"low"}}]}), "42").unwrap();
    for effort in [Default, NoReasoning, Low] {
        let command =
            Command::model(&system, &catalog, &ModelChannel::Cli, None, Some(effort)).unwrap();
        assert_eq!(command.body["reasoning_effort"], json!(effort));
        assert_eq!(command.version.as_deref(), Some("\"m1\""));
    }
    assert!(Command::model(&system, &catalog, &ModelChannel::Cli, None, Some(High)).is_err());
    system["writable"] = json!(false);
    assert!(Command::model(&system, &catalog, &ModelChannel::Cli, None, Some(Low)).is_err());
    system["writable"] = json!(true);
    catalog.channels[0].reasoning = None;
    catalog.reasoning_effort = None;
    assert!(Command::model(&system, &catalog, &ModelChannel::Cli, None, Some(Default)).is_err());
    assert!(
        Command::model(&system, &catalog, &ModelChannel::Cli, None, None)
            .unwrap()
            .body
            .get("reasoning_effort")
            .is_none()
    );
}
