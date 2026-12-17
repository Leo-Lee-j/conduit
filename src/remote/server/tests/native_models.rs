use super::*;
use crate::providers::ModelChannel;
use crate::remote::client::{
    Client, HostConfig, Transport,
    commands::{Command, Progress},
};

#[test]
fn native_models_fetch_validate_and_recover_patch_without_duplicate_execution() {
    let fixture = Fixture::new();
    let client = Client::new(HostConfig {
        id: "model-client".into(),
        name: "Controller".into(),
        origin: fixture.host.origin().into(),
        transport: Transport::Manual,
        credential_id: "fixture".into(),
    })
    .unwrap();
    let link = fixture.host.link().unwrap();
    let (_, token) = client
        .pair(link.split_once("#pair=").unwrap().1, "Controller")
        .unwrap();
    let worker = std::thread::spawn({
        let client = client.clone();
        let token = token.clone();
        move || client.models("42", &token).unwrap()
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let request = loop {
        if let Ok(request) = fixture.requests.try_recv() {
            break request;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    let Request::Read {
        query: Read::Models(id),
        reply,
        ..
    } = request
    else {
        panic!("model read expected")
    };
    assert_eq!(id, 42);
    reply.send(Ok(json!({"session_id":"42","version":"\"model-1\"","engine":"codex","channel":"cli","model":null,
        "reasoning_effort":"default","can_change":true,"channels":[{"id":"cli","name":"CLI","models":[],"reasoning":{"levels":[],"default":null}},
            {"id":{"provider":"work"},"name":"Work","reasoning":{"levels":["ultra"],"default":null},
            "models":[{"id":"model/a","name":"Model A","reasoning":{"levels":["ultra"],"default":null}}]}]}))).unwrap();
    let catalog = worker.join().unwrap();
    let system = json!({"api_version":"v1","host_epoch":fixture.host.epoch(),"writable":true,"server_time":now()});
    let command = Command::model(
        &system,
        &catalog,
        &ModelChannel::Provider("work".into()),
        Some("model/a"),
        Some(crate::providers::ReasoningEffort::Ultra),
    )
    .unwrap();
    // Recovery before the first submission exercises a lost/missing receipt.
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Queued
    );
    let Request::Write {
        operation,
        command:
            Write::Model {
                session,
                version,
                channel,
                model,
                reasoning_effort,
            },
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("model write expected")
    };
    assert_eq!(session, 42);
    assert_eq!(version, "\"model-1\"");
    assert_eq!(channel, ModelChannel::Provider("work".into()));
    assert_eq!(model.as_deref(), Some("model/a"));
    assert_eq!(
        reasoning_effort,
        Some(crate::providers::ReasoningEffort::Ultra)
    );
    assert_eq!(
        command.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    assert!(fixture.requests.try_recv().is_err());
    fixture.host.saving(&operation, json!({"session_id":"42"}));
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Saving
    );
    fixture
        .host
        .complete(&operation, Ok(json!({"session_id":"42","saved":true})));
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Succeeded
    );
    let mut restarted = system.clone();
    restarted["host_epoch"] = json!("old-epoch");
    let expired = Command::model(&restarted, &catalog, &ModelChannel::Cli, None, None).unwrap();
    assert_eq!(
        expired.advance(&client, &token, false).unwrap(),
        Progress::NeedsReview
    );
    assert!(fixture.requests.try_recv().is_err());
    let failure = Command::model(&system, &catalog, &ModelChannel::Cli, None, None).unwrap();
    assert_eq!(
        failure.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    let Request::Write { operation, .. } = fixture.requests.try_recv().unwrap() else {
        panic!("write expected")
    };
    fixture.host.complete(
        &operation,
        Err(Fault::new(412, "stale", "Refresh the model selection.")),
    );
    assert_eq!(
        failure.advance(&client, &token, false).unwrap(),
        Progress::Failed("Refresh the model selection.".into())
    );
}

#[test]
fn reasoning_http_rejects_unknown_levels_and_conflicting_retries() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    let expires = (now() + 180).to_string();
    let send = |effort: Value| {
        fixture
            .agent
            .patch(fixture.api("/sessions/42/models"))
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", &csrf)
            .header("X-Conduit-Epoch", fixture.host.epoch())
            .header("Idempotency-Key", "reasoning-retry-fixture")
            .header("X-Conduit-Request-Expires", &expires)
            .header("If-Match", "\"model-1\"")
            .send_json(json!({"channel":"cli","model":null,"reasoning_effort":effort}))
            .unwrap()
    };
    for invalid in [json!("invented"), json!(true), json!(["high"])] {
        assert_eq!(send(invalid).status(), 400);
    }
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(send(json!("none")).status(), 202);
    assert_eq!(send(json!("none")).status(), 202);
    assert_eq!(send(json!("default")).status(), 409);
    assert!(matches!(
        fixture.requests.try_recv().unwrap(),
        Request::Write {
            command: Write::Model {
                reasoning_effort: Some(crate::providers::ReasoningEffort::None),
                ..
            },
            ..
        }
    ));
    assert!(fixture.requests.try_recv().is_err());
}
