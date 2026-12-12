use super::*;
use crate::remote::client::{Client, HostConfig, Transport};
use std::time::Instant;

fn client(fixture: &Fixture) -> (Client, String) {
    let client = Client::new(HostConfig {
        id: "diff-test".into(),
        name: "Work".into(),
        origin: fixture.host.origin().into(),
        transport: Transport::Manual,
        credential_id: "test".into(),
    })
    .unwrap();
    let link = fixture.host.link().unwrap();
    let (_, token) = client
        .pair(link.split_once("#pair=").unwrap().1, "Desktop")
        .unwrap();
    (client, token)
}

fn request(fixture: &Fixture) -> Request {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(request) = fixture.requests.try_recv() {
            return request;
        }
        assert!(Instant::now() < deadline, "missing Diff request");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn diff_route_authenticates_binds_epoch_and_encodes_message_identity() {
    let fixture = Fixture::new();
    let (client, token) = client(&fixture);
    let revision = "a".repeat(64);
    let url = fixture.api(&format!(
        "/sessions/42/diff?message=tool&revision={revision}&epoch={}",
        fixture.host.epoch()
    ));
    assert_eq!(fixture.agent.get(&url).call().unwrap().status(), 401);
    assert!(fixture.requests.try_recv().is_err());
    assert_eq!(
        fixture
            .agent
            .get(fixture.api(&format!(
                "/sessions/42/diff?message=t&revision={revision}&epoch=old"
            )))
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .unwrap()
            .status(),
        409
    );
    assert_eq!(
        fixture
            .agent
            .get(fixture.api(&format!(
                "/sessions/42/diff?message=t&revision=bad&epoch={}",
                fixture.host.epoch()
            )))
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .unwrap()
            .status(),
        400
    );
    assert!(fixture.requests.try_recv().is_err());
    let epoch = fixture.host.epoch().to_owned();
    let worker = std::thread::spawn(move || {
        client
            .tool_diff("42", &token, &epoch, "tool /?&..中", &revision)
            .unwrap()
    });
    let Request::Read {
        query: Read::ToolDiff(target),
        reply,
        ..
    } = request(&fixture)
    else {
        panic!("expected tool Diff read");
    };
    assert_eq!(target.session, 42);
    assert_eq!(target.message, "tool /?&..中");
    assert_eq!(target.epoch, fixture.host.epoch());
    reply
        .send(Ok(
            json!({"version":1,"host_epoch":target.epoch,"session_id":"42",
        "message_id":target.message,"revision":target.revision,"files":[],"truncated":false}),
        ))
        .unwrap();
    assert!(worker.join().unwrap().files.is_empty());
}

#[test]
fn diff_client_rejects_mismatched_identity_and_revocation_during_read() {
    for revoke in [false, true] {
        let fixture = Fixture::new();
        let (client, token) = client(&fixture);
        let epoch = fixture.host.epoch().to_owned();
        let worker = std::thread::spawn(move || {
            client.tool_diff("42", &token, &epoch, "t", &"a".repeat(64))
        });
        let Request::Read {
            query: Read::ToolDiff(target),
            reply,
            ..
        } = request(&fixture)
        else {
            panic!("expected tool Diff read");
        };
        if revoke {
            fixture.host.identity().devices.clear();
        }
        reply
            .send(Ok(
                json!({"version":1,"host_epoch":target.epoch,"session_id":"other-session",
            "message_id":target.message,"revision":target.revision,"files":[],"truncated":false}),
            ))
            .unwrap();
        let error = worker.join().unwrap().unwrap_err();
        if revoke {
            assert!(matches!(error, crate::remote::client::Error::Http(401)));
        } else {
            assert!(matches!(
                error,
                crate::remote::client::Error::InvalidResponse
            ));
        }
    }
}
