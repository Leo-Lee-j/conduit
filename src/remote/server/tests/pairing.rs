use super::*;

fn submit(fixture: &Fixture, link: &str) -> u16 {
    fixture.host.identity().next_pair_attempt = None;
    fixture
        .agent
        .post(fixture.api("/auth/pair"))
        .header("Origin", fixture.host.origin())
        .send_json(
            json!({"secret": link.split_once("#pair=").unwrap().1, "device_name": "QR phone"}),
        )
        .unwrap()
        .status()
        .as_u16()
}

#[test]
fn pairing_links_share_deadline_refresh_invalidates_and_success_consumes() {
    let fixture = Fixture::new();
    let first = fixture.host.pairing_link(false).unwrap();
    let initial = fixture.host.identity().pair.as_ref().unwrap().expires;
    assert_eq!(fixture.host.link().unwrap(), first.url());
    assert_eq!(
        fixture.host.identity().pair.as_ref().unwrap().expires,
        initial
    );
    assert!(
        fixture
            .host
            .pairing_remaining(&first)
            .is_some_and(|n| n > 0 && n <= PAIR_LIFETIME)
    );
    let refreshed = fixture.host.pairing_link(true).unwrap();
    assert_ne!(first.url(), refreshed.url());
    assert!(fixture.host.pairing_remaining(&first).is_none());
    assert_eq!(submit(&fixture, first.url()), 401);
    assert_eq!(submit(&fixture, refreshed.url()), 200);
    assert!(fixture.host.pairing_remaining(&refreshed).is_none());
    assert_eq!(submit(&fixture, refreshed.url()), 401);
    assert_eq!(fixture.host.paired_devices().len(), 1);
    let next = fixture.host.pairing_link(false).unwrap();
    assert_ne!(next.url(), refreshed.url());
    fixture.host.stop();
    assert!(fixture.host.pairing_remaining(&next).is_none());
    assert!(fixture.host.pairing_link(false).is_err());
    assert!(fixture.host.pairing_link(true).is_err());
}

#[test]
fn pairing_expiry_never_renews_by_observation_or_accepts_an_expired_code() {
    let fixture = Fixture::new();
    let first = fixture.host.pairing_link(false).unwrap();
    let expired_at = now();
    fixture.host.identity().pair.as_mut().unwrap().expires = expired_at;
    assert!(fixture.host.pairing_remaining(&first).is_none());
    assert_eq!(submit(&fixture, first.url()), 401);
    assert_eq!(
        fixture.host.identity().pair.as_ref().unwrap().expires,
        expired_at
    );
    let next = fixture.host.pairing_link(false).unwrap();
    assert_ne!(next.url(), first.url());
    assert!(fixture.host.pairing_remaining(&next).is_some());
    fixture.host.revoke().unwrap();
    assert!(fixture.host.pairing_remaining(&next).is_none());
}

#[test]
fn pairing_permissions_invalidate_old_links_and_cannot_be_escalated_by_clients() {
    let fixture = Fixture::new();
    let _ = fixture.pair();
    let existing = fixture.host.paired_devices()[0].id.clone();
    assert!(fixture.host.pairing_control());
    let old = fixture.host.pairing_link(false).unwrap();
    assert!(fixture.host.set_pairing_control(true, false));
    assert!(fixture.host.pairing_remaining(&old).is_none());
    assert!(
        fixture.host.identity().pair.is_none(),
        "changing the choice must not mint a new secret"
    );
    assert_eq!(submit(&fixture, old.url()), 401);

    for native in [false, true] {
        let link = fixture.host.pairing_link(native).unwrap();
        assert!(
            !fixture.host.set_pairing_control(true, true),
            "reject a stale host callback"
        );
        assert!(
            !fixture.host.set_pairing_control(false, false),
            "reselecting must not rotate the link"
        );
        assert_eq!(fixture.host.link().unwrap(), link.url());
        let body = json!({"secret":link.url().split_once("#pair=").unwrap().1,
            "device_name":"Same name", "client":if native {"native"} else {"browser"}});
        // Neither a top-level flag nor a permissions object can override the host grant.
        for (key, value) in [
            ("control", json!(true)),
            ("configure", json!(true)),
            ("device_permissions", json!({"control":true})),
            ("device_permissions", json!({"configure":true})),
        ] {
            let mut injected = body.clone();
            injected[key] = value;
            assert_eq!(
                fixture
                    .agent
                    .post(fixture.api("/auth/pair"))
                    .header("Origin", fixture.host.origin())
                    .send_json(injected)
                    .unwrap()
                    .status(),
                422
            );
            assert!(fixture.host.pairing_remaining(&link).is_some());
        }
        fixture.host.identity().next_pair_attempt = None;
        let mut response = fixture
            .agent
            .post(fixture.api("/auth/pair"))
            .header("Origin", fixture.host.origin())
            .send_json(body)
            .unwrap();
        assert_eq!(response.status(), 200);
        let cookie = response.headers().get("set-cookie").map(|value| {
            value
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap()
                .to_owned()
        });
        let data: Value = response.body_mut().read_json().unwrap();
        assert_eq!(
            data["device_permissions"],
            json!({"read":true,"control":false,"configure":false})
        );
        let id = data["device_id"].as_str().unwrap();
        assert_eq!(fixture.host.device_control(id), Some(false));
        assert!(fixture.host.pairing_remaining(&link).is_none());
        let (header, credential) = if native {
            (
                "Authorization",
                format!("Bearer {}", data["token"].as_str().unwrap()),
            )
        } else {
            ("Cookie", cookie.unwrap())
        };
        let session: Value = fixture
            .agent
            .get(fixture.api("/auth/session"))
            .header(header, &credential)
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap();
        assert_eq!(session["device_permissions"]["control"], false);
        // The very first command is already read only, without a later downgrade.
        let mut response = fixture
            .agent
            .post(fixture.api("/sessions/42/runs"))
            .header(header, &credential)
            .header("Origin", fixture.host.origin())
            .header("X-CSRF-Token", data["csrf_token"].as_str().unwrap_or(""))
            .header("X-Conduit-Epoch", fixture.host.epoch())
            .header("X-Conduit-Request-Expires", (now() + 180).to_string())
            .header("Idempotency-Key", "first-read-only-command")
            .header("If-Match", "\"version\"")
            .send_json(json!({"text":"must not run"}))
            .unwrap();
        assert_eq!(response.status(), 403);
        assert_eq!(
            response.body_mut().read_json::<Value>().unwrap()["code"],
            "read_only"
        );
        assert!(fixture.requests.try_recv().is_err());
    }
    assert_eq!(fixture.host.device_control(&existing), Some(true));
    let old = fixture.host.pairing_link(false).unwrap();
    assert!(fixture.host.set_pairing_control(false, true));
    assert_eq!(submit(&fixture, old.url()), 401);
    assert_eq!(
        fixture
            .host
            .paired_devices()
            .iter()
            .filter(|device| !device.control)
            .count(),
        2
    );
    fixture.host.identity().next_pair_attempt = None;
    let _ = fixture.pair();
    assert!(fixture.host.paired_devices().last().unwrap().control);
    fixture.host.stop();
    assert!(!fixture.host.set_pairing_control(true, false));
}

#[test]
fn initial_read_only_pairing_persists_and_failed_save_creates_no_grant() {
    let path = access_path("initial-read-only");
    let (host, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(host.set_pairing_control(true, false));
    let link = host.pairing_link(false).unwrap();
    let blocker = path.with_extension("json.tmp");
    std::fs::create_dir(&blocker).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let failure = runtime
        .block_on(pair(
            State(host.clone()),
            Json(Pair {
                secret: link.url().split_once("#pair=").unwrap().1.into(),
                device_name: "Read-only phone".into(),
                client: PairClient::Browser,
            }),
        ))
        .err()
        .unwrap();
    assert_eq!(failure.code, "save_failed");
    assert!(host.paired_devices().is_empty());
    assert!(
        super::super::super::access::load(&path)
            .unwrap()
            .devices
            .is_empty()
    );
    assert!(host.pairing_remaining(&link).is_some());
    std::fs::remove_dir(&blocker).unwrap();
    host.identity().next_pair_attempt = None;
    let token = pair_directly(&host);
    assert!(!host.paired_devices()[0].control);
    host.stop();
    let (restarted, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(
        !auth(&restarted, &cookie_headers(&restarted, &token))
            .unwrap()
            .control
    );
    assert!(
        restarted.pairing_control(),
        "new pairing choices reset, saved device grants do not"
    );
    restarted.revoke().unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}
