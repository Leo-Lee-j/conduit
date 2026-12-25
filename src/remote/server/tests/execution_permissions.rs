use super::*;
use crate::domain::PermissionLevel;
use crate::remote::client::{
    Client, HostConfig, Transport,
    commands::{Command, Progress},
};

#[test]
fn execution_permission_http_reads_and_retries_keep_one_saved_operation() {
    let fixture = Fixture::new();
    let client = Client::new(HostConfig {
        id: "permissions".into(),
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
        move || client.permissions("42", &token).unwrap()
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
        query: Read::Permission(id),
        reply,
        ..
    } = request
    else {
        panic!("permission read expected")
    };
    assert_eq!(id, 42);
    reply.send(Ok(json!({"session_id":"42","version":"\"p1\"","engine":"codex","permission":"workspace_write",
        "choices":["read_only","workspace_write","full_access"],"can_change":true,"confined":false}))).unwrap();
    let state = worker.join().unwrap();
    let system = json!({"api_version":"v1","host_epoch":fixture.host.epoch(),"writable":true,"server_time":now()});
    let command = Command::permission(&system, &state, PermissionLevel::FullAccess).unwrap();
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Queued
    );
    let Request::Write {
        operation,
        command:
            Write::Permission {
                session,
                version,
                permission,
            },
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("permission write expected")
    };
    assert_eq!(session, 42);
    assert_eq!(version, "\"p1\"");
    assert_eq!(permission, PermissionLevel::FullAccess);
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
        .complete(&operation, Ok(json!({"session_id":"43","saved":true})));
    assert!(command.advance(&client, &token, false).is_err());
    fixture
        .host
        .complete(&operation, Ok(json!({"session_id":"42","saved":false})));
    assert!(command.advance(&client, &token, false).is_err());
    fixture
        .host
        .complete(&operation, Ok(json!({"session_id":"42","saved":true})));
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Succeeded
    );
    assert!(fixture.requests.try_recv().is_err());
    let failure = Command::permission(&system, &state, PermissionLevel::ReadOnly).unwrap();
    assert_eq!(
        failure.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    let Request::Write { operation, .. } = fixture.requests.try_recv().unwrap() else {
        panic!("write expected")
    };
    fixture.host.complete(&operation, Err(Fault::save_failed()));
    assert!(matches!(
        failure.advance(&client, &token, false).unwrap(),
        Progress::Failed(_)
    ));
    let mut old = system.clone();
    old["host_epoch"] = json!("restarted");
    let expired = Command::permission(&old, &state, PermissionLevel::ReadOnly).unwrap();
    assert_eq!(
        expired.advance(&client, &token, false).unwrap(),
        Progress::NeedsReview
    );
    assert!(fixture.requests.try_recv().is_err());
}

#[test]
fn execution_permission_http_rejects_invalid_values_and_conflicting_retries() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    let expires = (now() + 180).to_string();
    let send = |body: Value| {
        fixture
            .agent
            .patch(fixture.api("/sessions/42/permission"))
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", &csrf)
            .header("X-Conduit-Epoch", fixture.host.epoch())
            .header("Idempotency-Key", "execution-permission-retry")
            .header("X-Conduit-Request-Expires", &expires)
            .header("If-Match", "\"p1\"")
            .send_json(body)
            .unwrap()
    };
    for body in [
        json!({}),
        json!({"permission":null}),
        json!({"permission":"invented"}),
        json!({"permission":true}),
        json!({"permission":"full_access","control":true}),
    ] {
        assert_eq!(send(body).status(), 400);
    }
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(send(json!({"permission":"read_only"})).status(), 202);
    assert_eq!(send(json!({"permission":"read_only"})).status(), 202);
    assert_eq!(send(json!({"permission":"full_access"})).status(), 409);
    assert!(matches!(
        fixture.requests.try_recv().unwrap(),
        Request::Write {
            command: Write::Permission {
                permission: PermissionLevel::ReadOnly,
                ..
            },
            ..
        }
    ));
    assert!(fixture.requests.try_recv().is_err());
}
