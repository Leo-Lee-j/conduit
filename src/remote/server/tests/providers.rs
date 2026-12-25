use super::*;

fn configure(fixture: &Fixture) -> (String, String, String) {
    let (cookie, csrf) = fixture.pair();
    let device = fixture.host.paired_devices()[0].id.clone();
    fixture
        .host
        .set_device_configure(&device, false, true)
        .unwrap();
    (cookie, csrf, device.to_string())
}

#[test]
fn provider_routes_require_configure_even_when_device_has_control() {
    let fixture = Fixture::new();
    let (cookie, _) = fixture.pair();
    let device = fixture.host.paired_devices()[0].id.clone();
    fixture
        .host
        .set_device_control(&device, false, true)
        .unwrap();

    let response = fixture
        .agent
        .get(&fixture.api("/providers"))
        .header("Cookie", &cookie)
        .call()
        .unwrap();
    assert_eq!(response.status(), 403);
    assert!(fixture.requests.try_recv().is_err());
}

#[test]
fn catalog_is_readable_without_configuration_permission() {
    let fixture = Fixture::new();
    let (cookie, _) = fixture.pair();
    let agent = fixture.agent.clone();
    let url = fixture.api("/catalog");
    let reader = std::thread::spawn(move || {
        let mut response = agent.get(&url).header("Cookie", cookie).call().unwrap();
        let status = response.status();
        let body = response.body_mut().read_json::<Value>().unwrap();
        (status, body)
    });
    let Request::Read {
        query: Read::Catalog { full },
        reply,
        ..
    } = fixture.requests.recv_blocking().unwrap()
    else {
        panic!("catalog read expected");
    };
    assert!(!full);
    reply
        .send(Ok(json!({"version":"\"catalog\"","engines":[]})))
        .unwrap();
    let (status, body) = reader.join().unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["version"], "\"catalog\"");
}

#[test]
fn provider_list_uses_bounded_desktop_projection() {
    let fixture = Fixture::new();
    let (cookie, _, _) = configure(&fixture);
    let agent = fixture.agent.clone();
    let url = fixture.api("/providers?cursor=25&limit=80");
    let reader = std::thread::spawn(move || {
        let mut response = agent.get(&url).header("Cookie", cookie).call().unwrap();
        let status = response.status();
        let etag = response
            .headers()
            .get("etag")
            .map(|value| value.to_str().unwrap().to_owned());
        let body = response.body_mut().read_json::<Value>().unwrap();
        (status, etag, body)
    });

    let Request::Read {
        query: Read::Providers { offset, limit },
        reply,
        ..
    } = fixture.requests.recv_blocking().unwrap()
    else {
        panic!("provider list read expected");
    };
    assert_eq!((offset, limit), (25, 80));
    reply
        .send(Ok(
            json!({"items":[{"id":"safe","version":"\"v1\"","credential":{
            "mode":"stored","configured":true,"environment_name":null}}],"next_cursor":null}),
        ))
        .unwrap();
    let (status, etag, body) = reader.join().unwrap();
    assert_eq!(status, 200);
    assert_eq!(etag, None);
    assert_eq!(body["items"][0]["credential"]["configured"], true);
    assert!(body.to_string().find("protected_api_key").is_none());
}

#[test]
fn provider_create_keeps_secret_out_of_operation_receipt() {
    let fixture = Fixture::new();
    let (cookie, csrf, device) = configure(&fixture);
    let secret = "remote-test-api-key-value";
    let mut response = fixture
        .agent
        .post(&fixture.api("/providers"))
        .header("Origin", fixture.host.origin())
        .header("Cookie", &cookie)
        .header("X-CSRF-Token", &csrf)
        .header("X-Conduit-Epoch", fixture.host.epoch())
        .header("Idempotency-Key", "provider-create-request-0001")
        .header("X-Conduit-Request-Expires", (now() + 120).to_string())
        .send_json(json!({
            "engine":"codex",
            "name":"Remote proxy",
            "base_url":"https://proxy.example/v1",
            "models":["model-a"],
            "credential":{"action":"set","value":secret}
        }))
        .unwrap();
    assert_eq!(response.status(), 202);
    let accepted = response.body_mut().read_json::<Value>().unwrap();
    let operation_id = accepted["operation_id"].as_str().unwrap();
    let operation_key = format!("{device}:{operation_id}");
    let Request::Write {
        operation,
        command: Write::CreateProvider(patch),
        ..
    } = fixture.requests.recv_blocking().unwrap()
    else {
        panic!("provider create expected");
    };
    match patch.credential {
        crate::remote::settings::CredentialWrite::Set { value } => assert_eq!(value, secret),
        _ => panic!("credential set action expected"),
    }
    assert_eq!(operation, operation_key);
    fixture.host.complete(
        &operation,
        Ok(json!({"provider_id":"remote-service","saved":true})),
    );

    let mut response = fixture
        .agent
        .get(&fixture.api(&format!("/operations/{operation_id}")))
        .header("Cookie", &cookie)
        .call()
        .unwrap();
    assert_eq!(response.status(), 200);
    let receipt = response.body_mut().read_json::<Value>().unwrap();
    assert!(!receipt.to_string().contains(secret));
    assert_eq!(
        fixture.host.identity().operations[&operation_key]
            .fingerprint
            .len(),
        32
    );
}
