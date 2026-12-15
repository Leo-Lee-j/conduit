use super::*;
use crate::remote::client::{
    Client, HostConfig, Transport,
    commands::{Command, Progress, SessionEdit},
};

fn native(fixture: &Fixture) -> (Client, String, Value) {
    let client = Client::new(HostConfig {
        id: "native".into(),
        name: "Work".into(),
        origin: fixture.host.origin().into(),
        transport: Transport::Manual,
        credential_id: "fixture".into(),
    })
    .unwrap();
    let link = fixture.host.link().unwrap();
    let (_, token) = client
        .pair(link.split_once("#pair=").unwrap().1, "Desktop")
        .unwrap();
    let system = json!({"api_version":"v1","host_epoch":fixture.host.epoch(),"server_time":now(),"writable":true,
        "session_management":{"version":1},"engines":[{"id":"codex"}]});
    (client, token, system)
}

#[test]
fn native_create_and_metadata_recover_original_receipts_without_repeating_writes() {
    let fixture = Fixture::new();
    let (client, token, system) = native(&fixture);
    let create = Command::create(&system, "w1", "codex").unwrap();
    assert_eq!(
        create.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    let Request::Write {
        operation,
        command: Write::Create { workspace, engine },
        ..
    } = fixture.requests.try_recv().unwrap()
    else {
        panic!("create expected");
    };
    assert_eq!((workspace.as_str(), engine.as_str()), ("w1", "codex"));
    assert_eq!(
        create.advance(&client, &token, false).unwrap(),
        Progress::Queued
    );
    assert_eq!(
        create.advance(&client, &token, true).unwrap(),
        Progress::Queued
    );
    assert!(fixture.requests.try_recv().is_err());
    fixture.host.complete(
        &operation,
        Ok(json!({"session_id":"42","saved":true,"workspace_id":workspace,"engine":engine})),
    );
    assert_eq!(
        create.advance(&client, &token, false).unwrap(),
        Progress::Created("42".into())
    );
    for edit in [
        SessionEdit::Rename("新名称".into()),
        SessionEdit::Pin(true),
        SessionEdit::Archive(true),
        SessionEdit::Archive(false),
    ] {
        let command = Command::metadata(
            &system,
            &json!({"session_id":"42","version":"\"meta-1\""}),
            edit,
        )
        .unwrap();
        assert_eq!(
            command.advance(&client, &token, true).unwrap(),
            Progress::Queued
        );
        let Request::Write {
            operation,
            command:
                Write::Metadata {
                    session,
                    version,
                    patch,
                },
            ..
        } = fixture.requests.try_recv().unwrap()
        else {
            panic!("metadata expected");
        };
        assert_eq!(session, 42);
        assert_eq!(version, "\"meta-1\"");
        assert_eq!(
            usize::from(patch.title.is_some())
                + usize::from(patch.pinned.is_some())
                + usize::from(patch.archived.is_some()),
            1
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
    }
    let mut old = system;
    old["host_epoch"] = json!("previous-epoch");
    let command = Command::create(&old, "w1", "codex").unwrap();
    assert_eq!(
        command.advance(&client, &token, false).unwrap(),
        Progress::NeedsReview
    );
    assert!(fixture.requests.try_recv().is_err());
}

#[test]
fn archived_pagination_keeps_filter_and_rejects_cross_workspace_results() {
    let fixture = Fixture::new();
    let (client, token, _) = native(&fixture);
    let worker = std::thread::spawn(move || {
        let items = client.sessions("w1", true, &token).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1]["id"], "2");
        assert!(client.sessions("w1", false, &token).is_err());
    });
    for (index, expected_offset, expected_archived) in [(0, 0, true), (1, 1, true), (2, 0, false)] {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let request = loop {
            if let Ok(request) = fixture.requests.try_recv() {
                break request;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        };
        let Request::Read {
            query:
                Read::Sessions {
                    workspace,
                    archived,
                    offset,
                },
            reply,
            ..
        } = request
        else {
            panic!("session page expected");
        };
        assert_eq!(workspace, "w1");
        assert_eq!(archived, expected_archived);
        assert_eq!(offset, expected_offset);
        let workspace = if index == 2 { "wrong-workspace" } else { "w1" };
        let _ = reply.send(Ok(json!({"items":[{"id":(index + 1).to_string(),"workspace_id":workspace,"archived":archived}],
            "next_cursor":if index == 0 {Some("1")} else {None}})));
    }
    worker.join().unwrap();
}
