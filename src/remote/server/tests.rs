use super::*;
mod devices;
mod diffs;
mod execution_permissions;
mod native_commands;
mod native_models;
mod pairing;
mod permissions;
mod providers;
mod session_management;
mod workspace_scope;

struct Fixture {
    host: Host,
    requests: async_channel::Receiver<Request>,
    agent: ureq::Agent,
}

impl Fixture {
    fn new() -> Self {
        let (host, requests) = Host::bind("", 0, None).unwrap();
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(5)))
            .build()
            .into();
        Self {
            host,
            requests,
            agent,
        }
    }

    fn api(&self, path: &str) -> String {
        format!("{}/api/remote/v1{path}", self.host.origin())
    }

    fn pair(&self) -> (String, String) {
        let link = self.host.link().unwrap();
        let secret = link.split_once("#pair=").unwrap().1;
        let mut response = self
            .agent
            .post(self.api("/auth/pair"))
            .header("Origin", self.host.origin())
            .send_json(json!({"secret": secret, "device_name": "test browser"}))
            .unwrap();
        assert_eq!(response.status(), 200);
        let cookie = response
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(cookie.contains("HttpOnly; SameSite=Strict"));
        let cookie = cookie.split(';').next().unwrap().to_owned();
        let data: Value = response.body_mut().read_json().unwrap();
        (cookie, data["csrf_token"].as_str().unwrap().to_owned())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.host.stop();
    }
}

#[test]
fn bundled_mobile_shell_assets_are_complete_and_fit_the_budget() {
    use std::io::Read;

    const MAX_BUNDLED_BYTES: usize = 160 * 1024;
    let assets: [(&str, &str, &[u8]); 5] = [
        (
            "/",
            "text/html; charset=utf-8",
            include_str!("../../../web/remote/index.html").as_bytes(),
        ),
        (
            "/app.js",
            "text/javascript; charset=utf-8",
            include_str!("../../../web/remote/app.js").as_bytes(),
        ),
        (
            "/app.css",
            "text/css; charset=utf-8",
            include_str!("../../../web/remote/app.css").as_bytes(),
        ),
        (
            "/manifest.webmanifest",
            "application/manifest+json",
            include_str!("../../../web/remote/manifest.webmanifest").as_bytes(),
        ),
        (
            "/icon.png",
            "image/png",
            include_bytes!("../../../assets/app-icons/Square150x150Logo.png"),
        ),
    ];
    let bundled_bytes = assets.iter().map(|(_, _, body)| body.len()).sum::<usize>()
        + include_str!("../../../web/remote/service-worker.js").len();
    assert!(
        bundled_bytes <= MAX_BUNDLED_BYTES,
        "remote shell assets use {bundled_bytes} bytes; budget is {MAX_BUNDLED_BYTES}"
    );
    let html = include_str!("../../../web/remote/index.html");
    assert!(html.contains("href=\"/manifest.webmanifest\""));
    assert!(html.contains("href=\"/icon.png\""));
    assert!(
        include_str!("../../../web/remote/app.js")
            .contains("serviceWorker.register(\"/service-worker.js\"")
    );
    let manifest: Value =
        serde_json::from_str(include_str!("../../../web/remote/manifest.webmanifest")).unwrap();
    assert_eq!(manifest["start_url"], "/");
    assert_eq!(manifest["scope"], "/");
    assert_eq!(manifest["icons"][0]["src"], "/icon.png");
    assert_eq!(manifest["icons"][0]["sizes"], "150x150");
    let icon = include_bytes!("../../../assets/app-icons/Square150x150Logo.png");
    assert_eq!(&icon[..8], b"\x89PNG\r\n\x1a\n");
    assert_eq!(u32::from_be_bytes(icon[16..20].try_into().unwrap()), 150);
    assert_eq!(u32::from_be_bytes(icon[20..24].try_into().unwrap()), 150);

    let fixture = Fixture::new();
    for (path, content_type, expected) in assets {
        let response = fixture
            .agent
            .get(format!("{}{path}", fixture.host.origin()))
            .call()
            .unwrap();
        assert_eq!(response.status(), 200, "{path}");
        assert_eq!(
            response.headers()[header::CONTENT_TYPE].to_str().unwrap(),
            content_type,
            "{path}"
        );
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            HeaderValue::from_static("no-store"),
            "{path}"
        );
        assert!(
            response.headers().contains_key("content-security-policy"),
            "{path}"
        );

        let mut body = Vec::new();
        response
            .into_body()
            .into_reader()
            .read_to_end(&mut body)
            .unwrap();
        assert_eq!(body, expected, "{path}");
    }
    let worker = fixture
        .agent
        .get(format!("{}/service-worker.js", fixture.host.origin()))
        .call()
        .unwrap();
    assert_eq!(worker.status(), 200);
    assert_eq!(worker.headers()[header::CACHE_CONTROL], "no-store");
    assert_eq!(worker.headers()["service-worker-allowed"], "/");
    let mut worker_body = Vec::new();
    worker
        .into_body()
        .into_reader()
        .read_to_end(&mut worker_body)
        .unwrap();
    let worker_source = include_str!("../../../web/remote/service-worker.js");
    assert_eq!(worker_body, worker_source.as_bytes());
    assert!(
        worker_source.contains("const SHELL = [\"/\", \"/app.js\", \"/app.css\", \"/icon.png\"]")
    );
    assert!(worker_source.contains("event.respondWith"));
    assert!(!worker_source.contains("/api/remote/v1"));
    assert!(!worker_source.contains("/events"));
}

#[test]
fn catalog_scope_comes_from_device_permission_and_is_rechecked_after_read() {
    let fixture = Fixture::new();
    let (cookie, _) = fixture.pair();
    let device = fixture.host.paired_devices()[0].id.clone();
    let get_catalog = || {
        let agent = fixture.agent.clone();
        let cookie = cookie.clone();
        let url = format!("{}/api/remote/v1/catalog", fixture.host.origin());
        std::thread::spawn(move || agent.get(url).header("Cookie", cookie).call().unwrap())
    };

    let limited_request = get_catalog();
    let Request::Read {
        query: Read::Catalog { full },
        reply,
        ..
    } = fixture.requests.recv_blocking().unwrap()
    else {
        panic!("expected a limited catalog read")
    };
    assert!(!full);
    reply
        .send(Ok(json!({"version":"limited", "engines":[]})))
        .unwrap();
    let limited = limited_request.join().unwrap();
    assert_eq!(limited.status(), 200);
    assert_eq!(
        limited.into_body().read_json::<Value>().unwrap()["version"],
        "limited"
    );

    assert!(
        fixture
            .host
            .set_device_configure(&device, false, true)
            .unwrap()
    );
    let full_request = get_catalog();
    let Request::Read {
        query: Read::Catalog { full },
        reply,
        ..
    } = fixture.requests.recv_blocking().unwrap()
    else {
        panic!("expected a full catalog read")
    };
    assert!(full);
    reply
        .send(Ok(json!({"version":"full", "engines":[]})))
        .unwrap();
    let full = full_request.join().unwrap();
    assert_eq!(full.status(), 200);
    assert_eq!(
        full.into_body().read_json::<Value>().unwrap()["version"],
        "full"
    );

    assert!(
        fixture
            .host
            .set_device_configure(&device, true, false)
            .unwrap()
    );
    assert!(
        fixture
            .host
            .set_device_configure(&device, false, true)
            .unwrap()
    );
    let revoked_request = get_catalog();
    let Request::Read {
        query: Read::Catalog { full },
        reply,
        ..
    } = fixture.requests.recv_blocking().unwrap()
    else {
        panic!("expected a full catalog read before revocation")
    };
    assert!(full);
    assert!(
        fixture
            .host
            .set_device_configure(&device, true, false)
            .unwrap()
    );
    reply
        .send(Ok(json!({"version":"must-not-leak", "engines":[]})))
        .unwrap();
    let mut revoked = revoked_request.join().unwrap();
    assert_eq!(revoked.status(), 403);
    assert_eq!(
        revoked.body_mut().read_json::<Value>().unwrap()["code"],
        "configure_denied"
    );
}

#[test]
fn browser_scope_and_revocation() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    let auth = fixture.api("/auth/session");
    assert_eq!(fixture.agent.get(&auth).call().unwrap().status(), 401);
    assert_eq!(
        fixture
            .agent
            .get(&auth)
            .header("Cookie", &cookie)
            .header("Host", "other.test")
            .call()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        fixture
            .agent
            .get(&auth)
            .header("Cookie", &cookie)
            .header("Tailscale-Funnel-Request", "?1")
            .call()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        fixture
            .agent
            .get(&auth)
            .header("Cookie", &cookie)
            .call()
            .unwrap()
            .status(),
        200
    );
    let logout = fixture.api("/auth/logout");
    assert_eq!(
        fixture
            .agent
            .post(&logout)
            .header("Origin", "https://other.test")
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", &csrf)
            .send_empty()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        fixture
            .agent
            .post(&logout)
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .send_empty()
            .unwrap()
            .status(),
        403
    );
    assert_eq!(
        fixture
            .agent
            .post(&logout)
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", &csrf)
            .send_empty()
            .unwrap()
            .status(),
        204
    );
    assert_eq!(
        fixture
            .agent
            .get(&auth)
            .header("Cookie", &cookie)
            .call()
            .unwrap()
            .status(),
        401
    );
}

#[test]
fn native_pairing_coexists_with_browser_and_only_revokes_its_own_device() {
    use crate::remote::client::{Client, HostConfig, Transport};
    let fixture = Fixture::new();
    let (cookie, _) = fixture.pair();
    fixture.host.identity().next_pair_attempt = None;
    let link = fixture.host.link().unwrap();
    let client = Client::new(HostConfig {
        id: "native".into(),
        name: "Work".into(),
        origin: format!("{}/", fixture.host.origin()),
        transport: Transport::Manual,
        credential_id: "test".into(),
    })
    .unwrap();
    let (device, token) = client
        .pair(link.split_once("#pair=").unwrap().1, "Desktop")
        .unwrap();
    assert_eq!(fixture.host.identity().devices.len(), 2);
    let auth_url = fixture.api("/auth/session");
    assert_eq!(
        client.get_json("/auth/session", &token).unwrap()["device_id"],
        device
    );
    assert_eq!(
        fixture
            .agent
            .get(&auth_url)
            .header("Cookie", &cookie)
            .call()
            .unwrap()
            .status(),
        200
    );
    for authorization in [format!("Bearer {token}"), "Bearer invalid".into()] {
        assert_eq!(
            fixture
                .agent
                .get(&auth_url)
                .header("Cookie", &cookie)
                .header("Authorization", &authorization)
                .call()
                .unwrap()
                .status(),
            401
        );
    }
    // Browser tokens cannot be presented as native credentials.
    let browser_token = cookie.split_once('=').unwrap().1;
    assert!(matches!(
        client.get_json("/auth/session", browser_token),
        Err(crate::remote::client::Error::Http(401))
    ));
    // Native commands still require epoch, expiry, idempotency and resource version,
    // but never a browser CSRF token.
    let submit = |epoch: &str| {
        fixture
            .agent
            .post(fixture.api("/sessions/42/runs"))
            .header("Authorization", format!("Bearer {token}"))
            .header("X-Conduit-Epoch", epoch)
            .header("Idempotency-Key", "native-test-request-key")
            .header("X-Conduit-Request-Expires", (now() + 180).to_string())
            .header("If-Match", "\"version\"")
            .send_json(json!({"text":"native message"}))
            .unwrap()
    };
    assert_eq!(submit("old-epoch").status(), 409);
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(submit(fixture.host.epoch()).status(), 202);
    let Request::Write {
        device: actor,
        operation,
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("expected native command")
    };
    assert_eq!(actor.as_ref(), device);
    assert!(fixture.host.can_apply(&actor, &operation));
    let logout = fixture
        .agent
        .post(fixture.api("/auth/logout"))
        .header("Authorization", format!("Bearer {token}"))
        .send_empty()
        .unwrap();
    assert_eq!(logout.status(), 204);
    assert!(!logout.headers().contains_key("set-cookie"));
    assert!(!fixture.host.can_apply(&actor, &operation));
    assert!(matches!(
        client.get_json("/auth/session", &token),
        Err(crate::remote::client::Error::Http(401))
    ));
    assert_eq!(
        fixture
            .agent
            .get(auth_url)
            .header("Cookie", cookie)
            .call()
            .unwrap()
            .status(),
        200
    );
    assert_eq!(fixture.host.identity().devices.len(), 1);
}

#[test]
fn native_client_reads_all_pages_and_history_without_local_session_state() {
    use crate::remote::{
        client::{Client, HostConfig, Transport},
        hosts::{HostId, HostProfile, RemoteHostState},
    };
    let fixture = Fixture::new();
    let profile = HostProfile {
        id: HostId("host".into()),
        name: "Work".into(),
        origin: fixture.host.origin().into(),
        transport: Transport::Lan,
        credential_id: "test".into(),
    };
    let client = Client::new(HostConfig::from(&profile)).unwrap();
    let link = fixture.host.link().unwrap();
    let (_, token) = client
        .pair(link.split_once("#pair=").unwrap().1, "Desktop")
        .unwrap();
    let epoch = fixture.host.epoch().to_owned();
    let worker = std::thread::spawn(move || {
        let state = client
            .sync_readonly(&token, RemoteHostState::new(profile))
            .unwrap();
        assert_eq!(state.snapshot.workspaces.len(), 2);
        assert_eq!(state.snapshot.sessions["w1"].len(), 2);
        assert_eq!(state.snapshot.sessions["w2"].len(), 1);
        let page = client.messages("1", &token, Some(15), true).unwrap();
        assert_eq!(page["items"][0]["text_preview"], "older");
    });
    for _ in 0..8 {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let request = loop {
            if let Ok(request) = fixture.requests.try_recv() {
                break request;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "client did not issue the expected page request"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        let Request::Read { query, reply, .. } = request else {
            panic!("read-only client issued a write")
        };
        let value = match query {
            Read::System => json!({"api_version":"v1", "host_epoch":epoch}),
            Read::Workspaces { offset: 0 } => json!({"items":[{"id":"w1"}], "next_cursor":"1"}),
            Read::Workspaces { offset: 1 } => json!({"items":[{"id":"w2"}], "next_cursor":null}),
            Read::Sessions {
                workspace, offset, ..
            } => {
                if workspace == "w1" && offset == 0 {
                    json!({"items":[{"id":"1"}], "next_cursor":"1"})
                } else if workspace == "w1" {
                    json!({"items":[{"id":"1"},{"id":"2"}], "next_cursor":null})
                } else {
                    json!({"items":[{"id":"2"}], "next_cursor":null})
                }
            }
            Read::Messages {
                session: 1,
                before: Some(15),
                tools: true,
                full: true,
            } => {
                json!({"items":[{"id":"old", "text_preview":"older"}], "next_cursor":null, "transcript_state":"ready"})
            }
            _ => panic!("unexpected read"),
        };
        reply.send(Ok(value)).unwrap();
    }
    worker.join().unwrap();
}

#[test]
fn browser_tool_history_requires_an_explicit_query() {
    let fixture = Fixture::new();
    let (cookie, _) = fixture.pair();
    let url = fixture.api("/sessions/42/messages");
    let worker = std::thread::spawn(move || {
        for suffix in ["", "?tools=false", "?tools=true&cursor=5"] {
            let response = ureq::get(format!("{url}{suffix}"))
                .header("Cookie", &cookie)
                .call()
                .unwrap();
            assert_eq!(response.status(), 200);
        }
    });
    for (expected, cursor) in [(false, None), (false, None), (true, Some(5))] {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let request = loop {
            if let Ok(request) = fixture.requests.try_recv() {
                break request;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "missing history request"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        let Request::Read {
            query:
                Read::Messages {
                    session,
                    before,
                    tools,
                    ..
                },
            reply,
            ..
        } = request
        else {
            panic!("expected history read")
        };
        assert_eq!(session, 42);
        assert_eq!(before, cursor);
        assert_eq!(tools, expected);
        reply
            .send(Ok(
                json!({"items":[],"next_cursor":null,"transcript_state":"ready"}),
            ))
            .unwrap();
    }
    worker.join().unwrap();
}

#[test]
fn repeated_http_send_recovers_the_original_receipt() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    let expires = (now() + 180).to_string();
    let submit = |text: &str| {
        fixture
            .agent
            .post(fixture.api("/sessions/42/runs"))
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", &csrf)
            .header("X-Conduit-Epoch", fixture.host.epoch())
            .header("Idempotency-Key", "test-original-request-key")
            .header("X-Conduit-Request-Expires", &expires)
            .header("If-Match", "\"version\"")
            .send_json(json!({"text": text}))
            .unwrap()
    };
    assert_eq!(submit("hello").status(), 202);
    assert_eq!(submit("hello").status(), 202);
    assert_eq!(submit("changed").status(), 409);
    let Request::Write {
        device,
        operation,
        command: Write::Send {
            session: 42, text, ..
        },
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("expected the original desktop command");
    };
    assert_eq!(text, "hello");
    assert!(fixture.requests.try_recv().is_err());
    assert!(fixture.host.can_apply(&device, &operation));
    fixture.host.saving(&operation, json!({"run_id": "run"}));
    let read = || -> Value {
        fixture
            .agent
            .get(fixture.api("/operations/test-original-request-key"))
            .header("Cookie", &cookie)
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap()
    };
    assert_eq!(read()["state"], "saving");
    fixture
        .host
        .complete(&operation, Ok(json!({"saved": true})));
    let done = read();
    assert_eq!(done["state"], "succeeded");
    assert_eq!(done["result"]["saved"], true);
}

#[test]
fn run_approval_route_queues_only_the_decoded_action() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    let expires = (now() + 180).to_string();
    let path = fixture.api("/sessions/42/runs/run-7/approvals/ticket-3");
    let submit = |key: &str, body: Value| {
        fixture
            .agent
            .post(&path)
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", &csrf)
            .header("X-Conduit-Epoch", fixture.host.epoch())
            .header("Idempotency-Key", key)
            .header("X-Conduit-Request-Expires", &expires)
            .send_json(body)
            .unwrap()
    };
    assert_eq!(
        submit(
            "test-approval-action",
            json!({"kind":"decision","allow":true})
        )
        .status(),
        202
    );
    let Request::Write {
        command:
            Write::Approval {
                session,
                run,
                ticket,
                action: ApprovalAction::Decide { allow },
            },
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("expected a run-bound approval decision");
    };
    assert_eq!(
        (session, run.as_str(), ticket.as_str(), allow),
        (42, "run-7", "ticket-3", true)
    );

    assert_eq!(
        submit(
            "test-question-answer",
            json!({"kind":"answer","answers":{"choice":["A"]}})
        )
        .status(),
        202
    );
    let Request::Write {
        command:
            Write::Approval {
                action: ApprovalAction::Answer { answers },
                ..
            },
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("expected a structured answer");
    };
    assert_eq!(answers["choice"], vec!["A"]);
    let operation: Value = fixture
        .agent
        .get(fixture.api("/operations/test-question-answer"))
        .header("Cookie", &cookie)
        .call()
        .unwrap()
        .body_mut()
        .read_json()
        .unwrap();
    assert!(!operation.to_string().contains("answers"));
    assert_eq!(
        submit(
            "test-invalid-action",
            json!({"kind":"decision","allow":false,"extra":true})
        )
        .status(),
        400
    );
    assert!(fixture.requests.try_recv().is_err());
}

#[test]
fn local_http_transport_pairs_without_secure_cookie() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (host, _requests) = Host::launch(listener, &origin, false, None).unwrap();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let link = host.link().unwrap();
    let secret = link.split_once("#pair=").unwrap().1;
    let response = agent
        .post(format!("{origin}/api/remote/v1/auth/pair"))
        .header("Origin", &origin)
        .send_json(json!({"secret": secret, "device_name": "lan browser"}))
        .unwrap();
    assert_eq!(response.status(), 200);
    let cookie = response
        .headers()
        .get("set-cookie")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(cookie.contains("HttpOnly; SameSite=Strict"));
    assert!(!cookie.contains("Secure"));
    host.stop();
}

#[test]
fn model_selection_requires_version_and_deduplicates_the_session_command() {
    let fixture = Fixture::new();
    let (cookie, csrf) = fixture.pair();
    let expires = (now() + 180).to_string();
    let body = json!({"channel": crate::providers::ModelChannel::Cli, "model": "fixture-model"});
    let submit = |version: Option<&str>, token: &str, body: Value| {
        let request = fixture
            .agent
            .patch(fixture.api("/sessions/42/models"))
            .header("Origin", fixture.host.origin())
            .header("Cookie", &cookie)
            .header("X-CSRF-Token", token)
            .header("X-Conduit-Epoch", fixture.host.epoch())
            .header("Idempotency-Key", "test-model-selection")
            .header("X-Conduit-Request-Expires", &expires);
        let request = if let Some(version) = version {
            request.header("If-Match", version)
        } else {
            request
        };
        request.send_json(body).unwrap()
    };
    assert_eq!(submit(None, &csrf, body.clone()).status(), 428);
    assert_eq!(
        submit(Some("\"models-1\""), "invalid", body.clone()).status(),
        403
    );
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(
        submit(Some("\"models-1\""), &csrf, body.clone()).status(),
        202
    );
    assert_eq!(
        submit(Some("\"models-1\""), &csrf, body.clone()).status(),
        202
    );
    assert_eq!(submit(Some("\"models-2\""), &csrf, body).status(), 409);
    let Request::Write {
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
        panic!("expected one session-specific model selection");
    };
    assert_eq!(session, 42);
    assert_eq!(version, "\"models-1\"");
    assert_eq!(channel, crate::providers::ModelChannel::Cli);
    assert_eq!(model.as_deref(), Some("fixture-model"));
    assert!(reasoning_effort.is_none()); // Older controllers omit the new field.
    assert!(fixture.requests.try_recv().is_err());
}

#[test]
fn lan_listener_rejects_non_private_addresses() {
    assert!(Host::bind_lan(Ipv4Addr::LOCALHOST, 0).is_err());
    assert!(Host::bind_lan(Ipv4Addr::new(203, 0, 113, 8), 0).is_err());
}

fn access_path(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!(
        "conduit-remote-{name}-{}-{}",
        std::process::id(),
        now()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    directory.join("remote-control.json")
}

/// Pairs through the real handler and returns the cookie token.
fn pair_directly(host: &Host) -> String {
    let link = host.link().unwrap();
    let secret = link.split_once("#pair=").unwrap().1.to_owned();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let response = runtime
        .block_on(pair(
            State(host.clone()),
            Json(Pair {
                secret,
                device_name: "phone".into(),
                client: PairClient::Browser,
            }),
        ))
        .unwrap_or_else(|fault| panic!("pairing failed: {}", fault.code))
        .into_response();
    let cookie = response.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(cookie.contains(&format!("Max-Age={DEVICE_LIFETIME}")));
    let pair = cookie.split(';').next().unwrap();
    pair.split_once('=').unwrap().1.to_owned()
}

fn cookie_headers(host: &Host, token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{}={token}", host.0.cookie)).unwrap(),
    );
    headers
}

const TAILNET: &str = "https://desk.example.ts.net";

#[test]
fn tailscale_pairing_survives_restart_until_revoked() {
    let path = access_path("restore");
    let (first, _requests) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(
        super::super::access::load(&path)
            .unwrap()
            .devices
            .is_empty()
    );
    let token = pair_directly(&first);
    let saved = super::super::access::load(&path).unwrap();
    assert_eq!(saved.origin, TAILNET);
    assert_eq!(saved.devices.first().unwrap().name, "phone");
    assert!(!std::fs::read_to_string(&path).unwrap().contains(&token));
    let epoch = first.epoch().to_owned();
    first.stop();

    let (second, _requests) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert_ne!(second.epoch(), epoch);
    let device = auth(&second, &cookie_headers(&second, &token)).unwrap();
    assert_eq!(device.name, "phone");
    assert_eq!(second.paired_devices()[0].name, "phone");
    assert!(auth(&second, &cookie_headers(&second, &"x".repeat(43))).is_err());

    second.revoke().unwrap();
    assert!(!second.active());
    assert!(!path.exists());
    let (third, _requests) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(auth(&third, &cookie_headers(&third, &token)).is_err());
    third.revoke().unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn saved_pairing_is_dropped_when_idle_or_for_another_origin() {
    let path = access_path("expiry");
    let (host, _requests) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let token = pair_directly(&host);
    host.stop();

    let mut saved = super::super::access::load(&path).unwrap();
    saved.devices.first_mut().unwrap().last_seen = now() - DEVICE_LIFETIME - 1;
    super::super::access::save(&path, &saved).unwrap();
    let (idle, _requests) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    assert!(auth(&idle, &cookie_headers(&idle, &token)).is_err());
    assert!(
        super::super::access::load(&path)
            .unwrap()
            .devices
            .is_empty()
    );
    idle.stop();

    let (host, _requests) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let token = pair_directly(&host);
    host.stop();
    let (other, _requests) =
        Host::bind("https://other.example.ts.net", 0, Some(path.clone())).unwrap();
    assert!(auth(&other, &cookie_headers(&other, &token)).is_err());
    other.revoke().unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn sliding_expiry_renews_after_a_day_of_use() {
    let path = access_path("renew");
    let (host, _requests) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let token = pair_directly(&host);
    let stale = now() + DEVICE_LIFETIME - RENEW_INTERVAL - 10;
    host.identity().devices.first_mut().unwrap().expires = stale;
    assert!(auth(&host, &cookie_headers(&host, &token)).unwrap().expires > stale);
    let saved = super::super::access::load(&path).unwrap();
    assert!(saved.devices.first().unwrap().last_seen + DEVICE_LIFETIME > stale);
    host.revoke().unwrap();
    let _ = std::fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn local_and_lan_hosts_never_persist_access() {
    let path = access_path("local");
    let (host, _requests) = Host::bind("", 0, Some(path.clone())).unwrap();
    pair_directly(&host);
    assert!(!path.exists());
    host.revoke().unwrap();
}

#[test]
fn event_stream_pushes_only_the_open_chats_generated_reply() {
    use std::io::{BufRead, BufReader};
    let fixture = Fixture::new();
    let (cookie, _) = fixture.pair();
    let live = |text: &str| LiveMessage {
        workspace: "unrestricted-fixture".into(),
        id: "reply".into(),
        run: "turn-1".into(),
        text: text.into(),
        truncated: false,
    };
    fixture.host.publish_live(HashMap::from([
        (7, live("first")),
        (8, live("another session")),
    ]));
    let response = fixture
        .agent
        .get(fixture.api("/events?session=7"))
        .header("Cookie", &cookie)
        .call()
        .unwrap();
    assert_eq!(response.status(), 200);
    let mut lines = BufReader::new(response.into_body().into_reader()).lines();
    let mut next_live = || -> Value {
        let mut live_event = false;
        loop {
            let line = lines.next().unwrap().unwrap();
            if line == "event: live" {
                live_event = true;
            } else if live_event && let Some(data) = line.strip_prefix("data: ") {
                return serde_json::from_str(data).unwrap();
            }
        }
    };
    let first = next_live();
    assert_eq!(first["session_id"], "7");
    assert_eq!(first["id"], "reply");
    assert_eq!(first["text_preview"], "first");
    // Republishing identical text must not wake the stream; the next event is the new text.
    fixture
        .host
        .publish_live(HashMap::from([(7, live("first"))]));
    fixture
        .host
        .publish_live(HashMap::from([(7, live("first, then more"))]));
    assert_eq!(next_live()["text_preview"], "first, then more");
}

#[test]
fn event_stream_slots_are_bounded_per_device_and_globally() {
    let fixture = Fixture::new();
    let first = Arc::<str>::from("device-a");
    let second = Arc::<str>::from("device-b");
    let third = Arc::<str>::from("device-c");
    let fourth = Arc::<str>::from("device-d");
    let fifth = Arc::<str>::from("device-e");
    let mut held = Vec::new();

    for device in [&first, &second, &third, &fourth] {
        for _ in 0..4 {
            held.push(fixture.host.event_permits(device).unwrap());
        }
    }
    assert!(fixture.host.event_permits(&first).is_err());
    assert!(fixture.host.event_permits(&fifth).is_err());

    drop(held);
    assert!(fixture.host.0.event_device_slots.lock().unwrap().is_empty());
    let permit = fixture.host.event_permits(&fifth).unwrap();
    assert_eq!(
        fixture.host.0.event_device_slots.lock().unwrap().len(),
        1,
        "only active devices should occupy per-device quota state"
    );
    drop(permit);
    assert!(fixture.host.0.event_device_slots.lock().unwrap().is_empty());
}
