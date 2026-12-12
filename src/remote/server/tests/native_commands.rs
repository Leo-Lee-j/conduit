use super::*;
use crate::remote::client::{
    Client, HostConfig, Transport,
    commands::{Action, Command, Progress},
};

pub(super) fn native(fixture: &Fixture) -> (Client, String, Value, Value) {
    let client = Client::new(HostConfig {
        id: "native".into(),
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
    let system = json!({"api_version":"v1", "host_epoch":fixture.host.epoch(), "server_time":now(), "writable":true});
    let session = json!({"id":"42", "version":"\"revision-3\"", "run_id":"turn-1"});
    (client, token, system, session)
}

#[test]
fn native_sse_auth_refresh_live_reconnect_and_revocation() {
    use crate::remote::client::events::Event;
    let fixture = Fixture::new();
    let (client, token, _, _) = native(&fixture);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        async fn next(stream: &crate::remote::client::events::Subscription) -> Result<Result<Event, crate::remote::client::Error>, tokio::time::error::Elapsed> {
            tokio::time::timeout(Duration::from_secs(5), stream.recv())
                .await
        }
        let stream = client.events(token.clone(), "42".into()).unwrap();
        assert!(matches!(next(&stream).await.unwrap().unwrap(), Event::Refresh { epoch, .. } if epoch == fixture.host.epoch()));
        let live = |text: &str| LiveMessage { workspace: "unrestricted-fixture".into(), id:"reply".into(), run:"turn-1".into(), text:text.into(), truncated:false };
        fixture.host.publish_live(HashMap::from([(42, live("first")), (99, live("other session"))]));
        assert!(matches!(next(&stream).await.unwrap().unwrap(), Event::Live { run, item, .. } if run == "turn-1" && item["text_preview"] == "first" && item["session_id"] == "42"));
        drop(stream);
        fixture.host.publish_live(HashMap::from([(42, live("after reconnect"))]));
        let reconnected = client.events(token.clone(), "42".into()).unwrap();
        assert!(matches!(next(&reconnected).await.unwrap().unwrap(), Event::Refresh { .. }));
        assert!(matches!(next(&reconnected).await.unwrap().unwrap(), Event::Live { item, .. } if item["text_preview"] == "after reconnect"));
        fixture.agent.post(fixture.api("/auth/logout")).header("Authorization", format!("Bearer {token}")).send_empty().unwrap();
        assert!(next(&reconnected).await.unwrap().is_err());
        let revoked = client.events(token, "42".into()).unwrap();
        assert!(matches!(next(&revoked).await.unwrap(), Err(crate::remote::client::Error::Http(401))));
    });
}

#[test]
fn native_send_recovers_original_receipt_without_duplicate_execution() {
    let fixture = Fixture::new();
    let (client, token, system, session) = native(&fixture);
    let command = Command::new(
        &system,
        &session,
        None,
        Action::Send("keep my draft".into()),
    )
    .unwrap();
    assert_eq!(
        command.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    let Request::Write {
        operation,
        command:
            Write::Send {
                session: id,
                version,
                text,
            },
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("send expected")
    };
    assert_eq!(id, 42);
    assert_eq!(version, "\"revision-3\"");
    assert_eq!(text, "keep my draft");
    // Repeating the same POST and recovering after an ignored response both
    // return the original receipt and must never queue another desktop command.
    assert_eq!(
        command.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Queued
    );
    assert!(fixture.requests.try_recv().is_err());
    fixture
        .host
        .saving(&operation, json!({"session_id":"42", "run_id":"turn-1"}));
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Saving
    );
    fixture.host.complete(
        &operation,
        Ok(json!({"session_id":"42", "run_id":"turn-1", "saved":true})),
    );
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Succeeded
    );
    assert_eq!(command.sent_text(), Some("keep my draft"));
    assert!(fixture.requests.try_recv().is_err());
}

#[test]
fn native_lost_post_response_queries_the_original_operation() {
    use std::{
        io::{Read as _, Write as _},
        net::{TcpListener, TcpStream},
    };
    let fixture = Fixture::new();
    let (client, token, system, session) = native(&fixture);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_origin = format!("http://{}", listener.local_addr().unwrap());
    let upstream_address = fixture
        .host
        .origin()
        .trim_start_matches("http://")
        .to_owned();
    // Forward exactly one POST, wait until the real server accepts it, then
    // close the controller socket without delivering the receipt.
    let proxy = std::thread::spawn(move || {
        let (mut incoming, _) = listener.accept().unwrap();
        incoming
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = Vec::new();
        let mut byte = [0];
        while !bytes.ends_with(b"\r\n\r\n") {
            incoming.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
            assert!(bytes.len() < 16384);
        }
        let header = String::from_utf8(bytes).unwrap();
        assert!(header.starts_with("POST /api/remote/v1/sessions/42/runs "));
        let length = header
            .lines()
            .find_map(|line| {
                line.split_once(':')
                    .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                    .map(|(_, value)| value.trim().parse::<usize>().unwrap())
            })
            .unwrap();
        let mut body = vec![0; length];
        incoming.read_exact(&mut body).unwrap();
        let header = header
            .lines()
            .map(|line| {
                if line.to_ascii_lowercase().starts_with("host:") {
                    format!("Host: {upstream_address}")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\r\n")
            + "\r\n";
        let mut upstream = TcpStream::connect(&upstream_address).unwrap();
        upstream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        upstream.write_all(header.as_bytes()).unwrap();
        upstream.write_all(&body).unwrap();
        let mut status = [0; 12];
        upstream.read_exact(&mut status).unwrap();
        assert_eq!(&status, b"HTTP/1.1 202");
    });
    let lossy = Client::new(HostConfig {
        id: "lossy".into(),
        name: "Lossy".into(),
        origin: proxy_origin,
        transport: Transport::Manual,
        credential_id: "test".into(),
    })
    .unwrap();
    let command = Command::new(
        &system,
        &session,
        None,
        Action::Send("accepted once".into()),
    )
    .unwrap();
    assert!(command.advance(&lossy, &token, true).is_err());
    proxy.join().unwrap();
    let Request::Write { operation, .. } = fixture.requests.try_recv().unwrap() else {
        panic!("write expected")
    };
    fixture.host.complete(
        &operation,
        Ok(json!({"session_id":"42","saved":true,"run_id":"turn-1"})),
    );
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Succeeded
    );
    assert!(fixture.requests.try_recv().is_err());
}

#[test]
fn native_missing_receipt_retries_same_request_but_old_epoch_or_expiry_requires_review() {
    let fixture = Fixture::new();
    let (client, token, system, session) = native(&fixture);
    let command = Command::new(&system, &session, None, Action::Cancel).unwrap();
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Queued
    );
    let Request::Write {
        operation,
        command: Write::Cancel { session: id, run },
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("cancel expected")
    };
    assert_eq!((id, run.as_str()), (42, "turn-1"));
    fixture.host.complete(
        &operation,
        Ok(json!({"session_id":"42", "run_id":run, "cancel_requested":true})),
    );
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::Succeeded
    );
    let mut changed = system.clone();
    changed["host_epoch"] = json!("previous-process");
    let old = Command::new(&changed, &session, None, Action::Cancel).unwrap();
    assert_eq!(
        old.advance(&client, &token, false).unwrap(),
        Progress::NeedsReview
    );
    changed = system;
    changed["server_time"] = json!(now() - 181);
    let expired = Command::new(&changed, &session, None, Action::Cancel).unwrap();
    assert_eq!(
        expired.advance(&client, &token, false).unwrap(),
        Progress::NeedsReview
    );
    assert!(fixture.requests.try_recv().is_err());
}

#[test]
fn native_approvals_encode_ticket_ids_and_preserve_exact_answers_and_failed_receipts() {
    let fixture = Fixture::new();
    let (client, token, system, session) = native(&fixture);
    let ticket = "tool:call/问题?1";
    for action in [
        Action::Decide(true),
        Action::Decide(false),
        Action::Answer(std::collections::BTreeMap::from([(
            "choice".into(),
            vec!["A".into(), "自定义".into()],
        )])),
    ] {
        let command = Command::new(&system, &session, Some(ticket), action).unwrap();
        assert_eq!(
            command.advance(&client, &token, true).unwrap(),
            Progress::Queued
        );
        let Request::Write {
            operation,
            command:
                Write::Approval {
                    session: id,
                    run,
                    ticket: actual,
                    action,
                },
            ..
        } = fixture.requests.try_recv().unwrap()
        else {
            panic!("approval expected")
        };
        assert_eq!((id, run.as_str(), actual.as_str()), (42, "turn-1", ticket));
        let result = match action {
            ApprovalAction::Answer { answers } => {
                assert_eq!(answers["choice"], ["A", "自定义"]);
                Err(Fault::conflict("This ticket is no longer current."))
            }
            ApprovalAction::Decide { .. } => {
                Ok(json!({"session_id":"42", "run_id":run, "ticket":ticket, "submitted":true}))
            }
        };
        let expected = if result.is_ok() {
            Progress::Succeeded
        } else {
            Progress::Failed("This ticket is no longer current.".into())
        };
        fixture.host.complete(&operation, result);
        assert_eq!(command.advance(&client, &token, false).unwrap(), expected);
    }
    assert!(fixture.requests.try_recv().is_err());
}
