use super::*;
use crate::remote::client::{
    Client, HostConfig, Transport,
    commands::{Action, Command, Progress},
    events::Event,
};

#[test]
fn host_revokes_one_device_and_rejects_its_stream_pending_read_and_queued_write() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    fixture.host.identity().next_pair_attempt = None;
    let client = Client::new(HostConfig {
        id: "native".into(),
        name: "Work".into(),
        origin: fixture.host.origin().into(),
        transport: Transport::Manual,
        credential_id: "test".into(),
    })
    .unwrap();
    let link = fixture.host.link().unwrap();
    let (id, token) = client
        .pair(link.split_once("#pair=").unwrap().1, "Desktop")
        .unwrap();
    let devices = fixture.host.paired_devices();
    assert_eq!(devices.len(), 2);
    assert!(!devices[0].native);
    assert_eq!(devices[1].id.as_ref(), id);
    assert!(devices[1].native);
    let command = Command::new(
        &json!({"api_version":"v1", "host_epoch":fixture.host.epoch(), "server_time":now(), "writable":true}),
        &json!({"id":"42", "version":"\"version\"", "run_id":"turn-1"}),
        None,
        Action::Send("queued message".into()),
    )
    .unwrap();
    assert_eq!(
        command.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    let Request::Write {
        device, operation, ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("expected queued write");
    };
    assert!(fixture.host.can_apply(&device, &operation));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let stream = client.events(token.clone(), "42".into()).unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(5), stream.recv())
                .await
                .unwrap()
                .unwrap(),
            Event::Refresh { .. }
        ));
        let agent = fixture.agent.clone();
        let path = fixture.api("/sessions/42");
        let credential = token.clone();
        let pending_read = std::thread::spawn(move || {
            agent
                .get(path)
                .header("Authorization", format!("Bearer {credential}"))
                .call()
                .unwrap()
                .status()
        });
        let Request::Read { reply, .. } =
            tokio::time::timeout(Duration::from_secs(5), fixture.requests.recv())
                .await
                .unwrap()
                .unwrap()
        else {
            panic!("expected pending read");
        };
        assert!(fixture.host.revoke_device(&id).unwrap());
        assert!(!fixture.host.can_apply(&device, &operation));
        assert!(fixture.host.active());
        reply
            .send(Ok(json!({"id":"42", "text":"must not escape"})))
            .unwrap();
        assert_eq!(pending_read.join().unwrap(), 401);
        assert!(
            tokio::time::timeout(Duration::from_secs(5), stream.recv())
                .await
                .unwrap()
                .is_err()
        );
        let reconnect = client.events(token.clone(), "42".into()).unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(5), reconnect.recv())
                .await
                .unwrap(),
            Err(crate::remote::client::Error::Http(401))
        ));
    });
    assert!(matches!(
        client.get_json("/auth/session", &token),
        Err(crate::remote::client::Error::Http(401))
    ));
    assert_eq!(
        fixture
            .agent
            .get(fixture.api("/auth/session"))
            .header("Cookie", &cookie)
            .call()
            .unwrap()
            .status(),
        200
    );
    assert_eq!(fixture.host.paired_devices(), vec![devices[0].clone()]);
    assert!(!fixture.host.revoke_device(&id).unwrap());
    assert!(!fixture.host.revoke_device("unknown").unwrap());
    // The remaining browser can still enqueue work with its own authorization.
    assert_eq!(
        fixture
            .agent
            .post(fixture.api("/sessions/42/runs"))
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", &csrf)
            .header("X-Conduit-Epoch", fixture.host.epoch())
            .header("Idempotency-Key", "surviving-browser-command")
            .header("X-Conduit-Request-Expires", (now() + 180).to_string())
            .header("If-Match", "\"version\"")
            .send_json(json!({"text":"still authorized"}))
            .unwrap()
            .status(),
        202
    );
    let Request::Write {
        device, operation, ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("expected surviving browser write");
    };
    assert!(fixture.host.can_apply(&device, &operation));
}

#[test]
fn host_device_revocation_persists_without_revoking_same_named_peer() {
    let path = access_path("device-revocation");
    let (first, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let removed = pair_directly(&first);
    first.identity().next_pair_attempt = None;
    let kept = pair_directly(&first);
    let devices = first.paired_devices();
    assert_eq!(devices[0].name, devices[1].name);
    assert_ne!(devices[0].id, devices[1].id);
    assert!(first.revoke_device(&devices[0].id).unwrap());
    assert_eq!(
        super::super::super::access::load(&path)
            .unwrap()
            .devices
            .len(),
        1
    );
    first.stop();
    let (second, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(auth(&second, &cookie_headers(&second, &removed)).is_err());
    assert_eq!(
        auth(&second, &cookie_headers(&second, &kept)).unwrap().id,
        devices[1].id
    );
    assert!(!first.revoke_device(&devices[1].id).unwrap());
    assert_eq!(second.paired_devices(), vec![devices[1].clone()]);
    assert!(second.revoke_device(&devices[1].id).unwrap());
    assert!(second.active());
    assert!(second.paired_devices().is_empty());
    // Removing the last device keeps the host available for a new pairing.
    let fresh = pair_directly(&second);
    assert!(auth(&second, &cookie_headers(&second, &fresh)).is_ok());
    second.revoke().unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}

#[test]
fn device_list_hides_expired_pairings_and_stopped_hosts() {
    let fixture = Fixture::new();
    let _ = fixture.pair();
    let id = fixture.host.paired_devices()[0].id.clone();
    fixture.host.identity().devices[0].expires = now();
    assert!(fixture.host.paired_devices().is_empty());
    assert!(!fixture.host.authorized(&id));
    fixture.host.stop();
    assert!(fixture.host.paired_devices().is_empty());
}

#[test]
fn device_revocation_save_failure_stops_host_and_clears_saved_grants() {
    let path = access_path("device-save-failure");
    let (host, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let token = pair_directly(&host);
    let id = host.paired_devices()[0].id.clone();
    let blocker = path.with_extension("json.tmp");
    std::fs::create_dir(&blocker).unwrap();
    assert!(host.revoke_device(&id).is_err());
    assert!(!host.active());
    assert!(host.paired_devices().is_empty());
    assert!(!path.exists());
    std::fs::remove_dir(&blocker).unwrap();
    let (restarted, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(auth(&restarted, &cookie_headers(&restarted, &token)).is_err());
    restarted.revoke().unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}

#[test]
fn device_revocation_reports_failure_to_clear_saved_grants() {
    use std::os::windows::fs::OpenOptionsExt;
    let path = access_path("device-clear-failure");
    let (host, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let _ = pair_directly(&host);
    let id = host.paired_devices()[0].id.clone();
    let locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let error = host.revoke_device(&id).unwrap_err();
    assert!(error.to_string().contains("Could not clear saved pairings"));
    assert!(!host.active());
    assert!(!host.authorized(&id));
    drop(locked);
    host.revoke().unwrap();
    let temp = path.with_extension("json.tmp");
    if temp.exists() {
        std::fs::remove_file(temp).unwrap();
    }
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}
