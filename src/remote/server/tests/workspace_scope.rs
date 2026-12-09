use super::*;

fn selected() -> WorkspaceScope {
    WorkspaceScope::Selected {
        ids: vec![format!("w-{}", "a".repeat(64))],
    }
}

#[test]
fn workspace_pairing_scope_invalidates_tickets_and_survives_restart_without_expansion() {
    let path = access_path("workspace-scope");
    let (host, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let old = host.pairing_link(false).unwrap();
    assert!(host.set_pairing_scope(&WorkspaceScope::All {}, selected()));
    assert!(host.pairing_remaining(&old).is_none());
    assert!(!host.set_pairing_scope(
        &WorkspaceScope::All {},
        WorkspaceScope::Selected { ids: vec![] }
    ));
    let current = host.pairing_link(false).unwrap();
    assert!(!host.set_pairing_scope(&selected(), selected()));
    assert_eq!(host.link().unwrap(), current.url());
    let token = pair_directly(&host);
    let id = host.paired_devices()[0].id.clone();
    assert_eq!(host.device_scope(&id), Some(selected()));
    // Scope edits govern future tickets only; they never widen an existing grant.
    assert!(host.set_pairing_scope(&selected(), WorkspaceScope::All {}));
    assert_eq!(host.device_scope(&id), Some(selected()));
    assert!(host.set_device_control(&id, true, false).unwrap());
    host.stop();
    let (host, _) = Host::bind(TAILNET, 0, Some(path.clone())).unwrap();
    let restored = auth(&host, &cookie_headers(&host, &token)).unwrap();
    assert_eq!(restored.workspaces, selected());
    assert!(!restored.control);
    assert_eq!(host.paired_devices()[0].workspaces, selected());
    host.revoke().unwrap();
    assert_eq!(host.device_scope(&id), None);
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}

#[test]
fn workspace_scope_cannot_be_overridden_by_pairing_input_or_empty_selection() {
    let fixture = Fixture::new();
    let empty = WorkspaceScope::Selected { ids: vec![] };
    assert!(
        fixture
            .host
            .set_pairing_scope(&WorkspaceScope::All {}, empty.clone())
    );
    assert!(fixture.host.link().is_err());
    assert!(fixture.host.set_pairing_scope(&empty, selected()));
    let link = fixture.host.link().unwrap();
    for field in ["workspace_scope", "workspaces"] {
        let mut body = json!({"secret":link.split_once("#pair=").unwrap().1,"device_name":"phone"});
        body[field] = json!({"kind":"all"});
        assert!(
            fixture
                .agent
                .post(fixture.api("/auth/pair"))
                .header("Origin", fixture.host.origin())
                .send_json(body)
                .unwrap()
                .status()
                .is_client_error()
        );
    }
    let (cookie, _) = fixture.pair();
    let value: Value = fixture
        .agent
        .get(fixture.api("/auth/session"))
        .header("Cookie", cookie)
        .call()
        .unwrap()
        .body_mut()
        .read_json()
        .unwrap();
    assert_eq!(value["workspace_scope"], json!(selected()));
}

#[test]
fn workspace_scope_sse_checks_target_and_filters_live_messages_and_revocation() {
    use crate::remote::client::events::Event;
    let fixture = Fixture::new();
    fixture
        .host
        .set_pairing_scope(&WorkspaceScope::All {}, selected());
    let (client, token, _, _) = super::native_commands::native(&fixture);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let denied = client.events(token.clone(),"1".into()).unwrap();
        let request = tokio::time::timeout(Duration::from_secs(5),fixture.requests.recv()).await.unwrap().unwrap();
        let Request::Read { query: Read::Session(1), reply, .. } = request else { panic!("session check required"); };
        reply.send(Err(Fault::missing())).unwrap();
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5),denied.recv()).await.unwrap(),Err(crate::remote::client::Error::Http(404))));
        let stream = client.events(token.clone(),"42".into()).unwrap();
        let request = tokio::time::timeout(Duration::from_secs(5),fixture.requests.recv()).await.unwrap().unwrap();
        let Request::Read { query: Read::Session(42), reply, .. } = request else { panic!("session check required"); };
        reply.send(Ok(json!({"id":"42"}))).unwrap();
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5),stream.recv()).await.unwrap().unwrap(),Event::Refresh { .. }));
        let live = |workspace: String, text: &str| LiveMessage {workspace,id:"reply".into(),run:"run".into(),text:text.into(),truncated:false};
        fixture.host.publish_live(HashMap::from([(42,live(format!("w-{}","b".repeat(64)),"secret"))]));
        assert!(tokio::time::timeout(Duration::from_millis(120),stream.recv()).await.is_err());
        fixture.host.publish_live(HashMap::from([(42,live(format!("w-{}","a".repeat(64)),"allowed"))]));
        assert!(matches!(tokio::time::timeout(Duration::from_secs(5),stream.recv()).await.unwrap().unwrap(),Event::Live {item,..} if item["text_preview"]=="allowed"));
        fixture.host.revoke_device(&fixture.host.paired_devices()[0].id).unwrap();
        assert!(tokio::time::timeout(Duration::from_secs(5),stream.recv()).await.unwrap().is_err());
    });
}
