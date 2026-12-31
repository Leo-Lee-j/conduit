use super::*;
use crate::remote::client::{
    Client, HostConfig, Transport,
    commands::{Action, Command, Progress},
    events::Event,
};

fn native(fixture: &Fixture) -> (Client, String, String) {
    fixture.host.identity().next_pair_attempt = None;
    let client = Client::new(HostConfig {
        id: "permissions".into(),
        name: "Work".into(),
        origin: fixture.host.origin().into(),
        transport: Transport::Manual,
        credential_id: "test".into(),
    })
    .unwrap();
    let link = fixture.host.link().unwrap();
    let (id, token) = client
        .pair(link.split_once("#pair=").unwrap().1, "test browser")
        .unwrap();
    (client, id, token)
}

fn command(fixture: &Fixture, text: &str) -> Command {
    Command::new(&json!({"api_version":"v1", "host_epoch":fixture.host.epoch(), "server_time":now(), "writable":true}),
        &json!({"id":"42", "version":"\"version\"", "run_id":"turn"}), None, Action::Send(text.into())).unwrap()
}

#[test]
fn device_permissions_block_all_writes_preserve_reads_streams_and_cancel_queued_commands() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    let browser = fixture.host.paired_devices()[0].id.clone();
    let (client, native, token) = native(&fixture);
    let queued = command(&fixture, "queued");
    assert_eq!(
        queued.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    let Request::Write {
        device, operation, ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("write expected");
    };
    assert!(fixture.host.can_apply(&device, &operation));
    assert!(!fixture.host.can_apply(&browser, &operation));
    let saving = command(&fixture, "already applied");
    assert_eq!(
        saving.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    let Request::Write {
        operation: saving_id,
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("write expected");
    };
    fixture.host.saving(&saving_id, json!({"session_id":"42"}));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let stream = client.events(token.clone(), "42".into()).unwrap();
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5), stream.recv()).await.unwrap().unwrap(), Event::Refresh { .. }));
        // Downgrade while a system read is in flight; projection uses the current grant.
        let reader = client.clone(); let credential = token.clone();
        let pending = std::thread::spawn(move || reader.get_json("/system", &credential).unwrap());
        let Request::Read { reply, .. } = tokio::time::timeout(Duration::from_secs(5), fixture.requests.recv()).await.unwrap().unwrap() else { panic!("read expected"); };
        assert!(fixture.host.set_device_control(&native, true, false).unwrap());
        reply.send(Ok(json!({"writable":true, "host_epoch":fixture.host.epoch()}))).unwrap();
        let system = pending.join().unwrap();
        assert_eq!(system["writable"], false);
        assert_eq!(system["device_permissions"], json!({"read":true,"control":false,"configure":false}));
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5), stream.recv()).await.unwrap().unwrap(), Event::Refresh { .. }));
        fixture.host.publish_live(HashMap::from([(42, LiveMessage { workspace: "unrestricted-fixture".into(), id:"reply".into(), run:"turn".into(), text:"still reading".into(), truncated:false })]));
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5), stream.recv()).await.unwrap().unwrap(), Event::Live { item, .. } if item["text_preview"] == "still reading"));
    });
    assert!(fixture.host.authorized(&native));
    assert_eq!(fixture.host.device_control(&browser), Some(true));
    assert!(!fixture.host.can_apply(&device, &operation));
    fixture.host.fail_queued(&operation, Fault::unavailable());
    assert_eq!(
        fixture.host.identity().operations[&operation]
            .error
            .as_ref()
            .unwrap()
            .code,
        "read_only"
    );
    assert!(matches!(
        queued.advance(&client, &token, false).unwrap(),
        Progress::Failed(_)
    ));
    assert_eq!(
        saving.advance(&client, &token, false).unwrap(),
        Progress::Saving
    );
    fixture
        .host
        .complete(&saving_id, Ok(json!({"session_id":"42","saved":true})));
    assert_eq!(
        saving.advance(&client, &token, false).unwrap(),
        Progress::Succeeded
    );
    assert!(
        fixture
            .host
            .set_device_control(&browser, true, false)
            .unwrap()
    );

    // Exercise every mutating route with both browser and native credentials.
    for native_request in [false, true] {
        for (index, (method, path, body)) in [
            (
                "POST",
                "/sessions",
                json!({"workspace_id":"w", "engine":"codex"}),
            ),
            ("POST", "/sessions/42/runs", json!({"text":"blocked"})),
            ("POST", "/sessions/42/runs/turn/cancel", json!(null)),
            (
                "POST",
                "/sessions/42/runs/turn/approvals/ticket",
                json!({"kind":"decision","allow":true}),
            ),
            (
                "POST",
                "/sessions/42/runs/turn/approvals/question",
                json!({"kind":"answer","answers":{"q":["yes"]}}),
            ),
            ("PATCH", "/sessions/42/metadata", json!({"title":"blocked"})),
            (
                "PATCH",
                "/sessions/42/permission",
                json!({"permission":"full_access"}),
            ),
            (
                "PATCH",
                "/sessions/42/models",
                json!({"channel":"cli","model":null}),
            ),
            (
                "PATCH",
                "/sessions/42/models",
                json!({"channel":"cli","model":null,"reasoning_effort":"high"}),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let headers = |request: ureq::RequestBuilder<ureq::typestate::WithBody>| {
                let request = request
                    .header("Origin", fixture.host.origin())
                    .header("X-Conduit-Epoch", fixture.host.epoch())
                    .header("Idempotency-Key", format!("permission-route-{index}"))
                    .header("X-Conduit-Request-Expires", (now() + 180).to_string())
                    .header("If-Match", "\"version\"");
                if native_request {
                    request.header("Authorization", format!("Bearer {token}"))
                } else {
                    request
                        .header("Cookie", &cookie)
                        .header("X-CSRF-Token", &csrf)
                }
            };
            let mut response = if method == "PATCH" {
                headers(fixture.agent.patch(fixture.api(path)))
                    .send_json(body)
                    .unwrap()
            } else {
                headers(fixture.agent.post(fixture.api(path)))
                    .send_json(body)
                    .unwrap()
            };
            assert_eq!(response.status(), 403, "{method} {path}");
            assert_eq!(
                response.body_mut().read_json::<Value>().unwrap()["code"],
                "read_only"
            );
        }
    }
    assert!(fixture.requests.try_recv().is_err());
    assert!(
        !fixture
            .host
            .set_device_control(&native, true, true)
            .unwrap()
    );
    assert!(
        fixture
            .host
            .set_device_control(&native, false, true)
            .unwrap()
    );
    assert!(!fixture.host.can_apply(&device, &operation));
    assert!(matches!(
        queued.advance(&client, &token, true).unwrap(),
        Progress::Failed(_)
    ));
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(
        command(&fixture, "newly allowed")
            .advance(&client, &token, true)
            .unwrap(),
        Progress::Queued
    );
    assert_eq!(fixture.host.device_control(&browser), Some(false));
    // Read-only clients can still log out.
    assert_eq!(
        fixture
            .agent
            .post(fixture.api("/auth/logout"))
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", &csrf)
            .send_empty()
            .unwrap()
            .status(),
        204
    );
}

#[test]
fn configuration_grant_is_independent_of_control_and_revocation_cancels_queued_preferences() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    let device = fixture.host.paired_devices()[0].id.clone();
    assert!(
        fixture
            .host
            .set_device_control(&device, true, false)
            .unwrap()
    );
    assert!(
        fixture
            .host
            .set_device_configure(&device, false, true)
            .unwrap()
    );
    assert_eq!(fixture.host.device_control(&device), Some(false));

    let agent = fixture.agent.clone();
    let url = fixture.api("/settings");
    let cookie_header = cookie.clone();
    let reader = std::thread::spawn(move || {
        let mut response = agent
            .get(&url)
            .header("Cookie", cookie_header)
            .call()
            .unwrap();
        let value = response.body_mut().read_json::<Value>().unwrap();
        (response.status(), value)
    });
    let Request::Read {
        query: Read::Settings,
        reply,
        ..
    } = fixture.requests.recv_blocking().unwrap()
    else {
        panic!("settings read expected");
    };
    reply
        .send(Ok(json!({"version":"\"settings-version\"","language":"en",
        "auto_rename":true,"default_session_permission":"workspace_write",
        "languages":[{"id":"en","name":"English"}]})))
        .unwrap();
    let (status, settings) = reader.join().unwrap();
    assert_eq!(status, 200);
    assert_eq!(settings["language"], "en");

    let mut response = fixture
        .agent
        .patch(fixture.api("/settings"))
        .header("Origin", fixture.host.origin())
        .header("Cookie", &cookie)
        .header("X-CSRF-Token", &csrf)
        .header("X-Conduit-Epoch", fixture.host.epoch())
        .header("Idempotency-Key", "settings-request-0001")
        .header("X-Conduit-Request-Expires", (now() + 120).to_string())
        .header("If-Match", "\"settings-version\"")
        .send_json(json!({"language":"zh-CN", "auto_rename":false}))
        .unwrap();
    assert_eq!(response.status(), 202);
    let body = response.body_mut().read_json::<Value>().unwrap();
    let operation = format!("{}:{}", device, body["operation_id"].as_str().unwrap());
    let Request::Write {
        command: Write::Settings { patch, .. },
        ..
    } = fixture.requests.recv_blocking().unwrap()
    else {
        panic!("settings write expected");
    };
    assert_eq!(patch.language.as_deref(), Some("zh-CN"));
    assert!(patch.validate().is_ok());
    assert!(fixture.host.can_apply(&device, &operation));
    assert!(
        fixture
            .host
            .set_device_configure(&device, true, false)
            .unwrap()
    );
    assert!(!fixture.host.can_apply(&device, &operation));
    assert_eq!(
        fixture.host.identity().operations[&operation].state,
        "failed"
    );
    assert_eq!(fixture.host.device_control(&device), Some(false));
}

#[test]
fn device_permissions_persist_and_failed_save_stops_access() {
    let path = access_path("permission-persistence");
    let (host, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let token = pair_directly(&host);
    host.identity().next_pair_attempt = None;
    let peer = pair_directly(&host);
    let id = host.paired_devices()[0].id.clone();
    assert!(host.set_device_control(&id, true, false).unwrap());
    assert!(host.set_device_configure(&id, false, true).unwrap());
    host.stop();
    let (host, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(!auth(&host, &cookie_headers(&host, &token)).unwrap().control);
    assert!(auth(&host, &cookie_headers(&host, &peer)).unwrap().control);
    assert_eq!(host.device_configure(&id), Some(true));
    assert_eq!(host.device_control("missing"), None);
    assert!(!host.set_device_control("missing", true, false).unwrap());
    assert!(host.set_device_configure(&id, true, false).unwrap());
    assert!(host.set_device_control(&id, false, true).unwrap());
    let blocker = path.with_extension("json.tmp");
    std::fs::create_dir(&blocker).unwrap();
    assert!(host.set_device_control(&id, true, false).is_err());
    assert!(!host.active());
    assert!(!path.exists());
    std::fs::remove_dir(&blocker).unwrap();
    let (restarted, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(auth(&restarted, &cookie_headers(&restarted, &token)).is_err());
    restarted.revoke().unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}
