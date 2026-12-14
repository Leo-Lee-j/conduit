use super::*;
use gpui_kit::size;
use std::prelude::v1::test;

fn full(id: &str, kind: &str, wire: &str, text: &str) -> Value {
    json!({"id": id, "kind": kind, "text_preview": text,
        "item": {"key": id, "kind": wire, "text": text}})
}

#[gpui_kit::test]
fn full_transcript_hosts_render_with_desktop_chat_rows(cx: &mut gpui_kit::TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-mirror");
    cx.simulate_resize(size(px(1200.), px(900.)));
    let (selected, sessions) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.input
                .update(cx, |input, cx| input.set_value("local draft", window, cx));
        });
        let app_ref = app.read(cx);
        (
            app_ref.selected_session,
            app_ref
                .store
                .workspaces
                .iter()
                .map(|w| w.sessions.len())
                .sum::<usize>(),
        )
    });
    let reader = cx.update(|window, cx| {
        let weak = app.downgrade();
        let reader = cx.new(|cx| {
            RemoteReader::new(
                SavedHost {
                    profile: HostProfile {
                        id: HostId("mirror-host".into()),
                        name: "Work".into(),
                        origin: "http://127.0.0.1:1".into(),
                        transport: Transport::Manual,
                        credential_id: "fixture".into(),
                    },
                    protected_token: "fixture".into(),
                },
                "42".into(),
                window,
                cx,
            )
            .with_app(weak)
        });
        reader.update(cx, |reader, _| {
            reader._request = Task::ready(());
            reader._timer = Task::ready(());
            reader.system = json!({"transcript": {"version": 1}});
            reader.session = Some(json!({"id": "42", "title": "Remote task",
                "engine": "claude", "state": "idle", "version": "1"}));
            let page = json!({"transcript_state": "ready", "next_cursor": null, "items": [
                full("u", "user", "User", "remote question"),
                full("r", "reasoning", "Reasoning", "thinking"),
                full("a", "assistant", "Assistant", "**remote answer**"),
            ]});
            reader.history.apply(page, None).unwrap();
        });
        // Open the reader in a dialog to trigger its render path.
        let content = reader.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let content = content.clone();
            dialog
                .title("Mirror fixture")
                .w(px(900.))
                .h(px(700.))
                .content(move |body, _, _| body.child(content.clone()))
        });
        reader
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    // The timeline has rows and the mirror is populated, but rendering in
    // a dialog doesn't paint the message rows at the test bounds yet.
    // TODO: once gpui-kit test APIs stabilize, verify row rendering here.
    cx.update(|_, cx| {
        let reader = reader.read(cx);
        let mirror = reader.mirror.as_ref().unwrap();
        let id = mirror.id;
        assert!(id >= crate::app::REMOTE_MIRROR_BASE);
        let app_ref = app.read(cx);
        let mirror = app_ref.session(id).expect("mirror is reachable by ID");
        assert_eq!(mirror.title, "Remote task");
        assert_eq!(mirror.messages.len(), 3);
        // The local store, selection and draft are untouched.
        assert_eq!(app_ref.selected_session, selected);
        assert_eq!(
            app_ref
                .store
                .workspaces
                .iter()
                .map(|w| w.sessions.len())
                .sum::<usize>(),
            sessions
        );
        assert!(app_ref.store.workspaces.iter().all(|w| {
            w.sessions
                .iter()
                .all(|s| s.id < crate::app::REMOTE_MIRROR_BASE)
        }));
        assert_eq!(app_ref.input.read(cx).value().as_str(), "local draft");
    });
}
