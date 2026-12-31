use super::*;
use crate::remote::client::events::Event;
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
        let target = RemoteSessionId {
            host: HostId("mirror-host".into()),
            session: "42".into(),
        };
        let reader = app.update(cx, |app, cx| {
            app.remote.desktop.loaded = true;
            app.remote.desktop.store.hosts.push(SavedHost {
                profile: HostProfile {
                    id: target.host.clone(),
                    name: "Work".into(),
                    origin: "http://127.0.0.1:1".into(),
                    transport: Transport::Manual,
                    credential_id: "fixture".into(),
                },
                protected_token: "fixture".into(),
            });
            app.input.read(cx).focus_handle(cx).focus(window, cx);
            app.open_remote_session(&target, window, cx);
            app.remote.desktop.readers[&target].clone()
        });
        reader.update(cx, |reader, cx| {
            reader._request = Task::ready(());
            reader._timer = Task::ready(());
            reader.realtime.stop();
            reader.busy = false;
            reader.epoch = Some("epoch1".into());
            reader.system = json!({"transcript": {"version": 1}});
            reader.session = Some(json!({"id": "42", "title": "Remote task",
                "engine": "claude", "state": "running", "run_id": "run1", "version": "1"}));
            let page = json!({"transcript_state": "ready", "next_cursor": null, "items": [
                full("u", "user", "User", "remote question"),
                full("r", "reasoning", "Reasoning", "thinking"),
                full("a", "assistant", "Assistant", "**remote answer**"),
            ]});
            reader.history.apply(page, None).unwrap();
            cx.notify();
        });
        reader
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let chat = cx.debug_bounds("remote-reader-chat").expect("remote chat");
    for selector in [
        "user-message-0",
        "assistant-message-2",
        "reply-copy-button-2",
    ] {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"));
        assert!(chat.contains(&bounds.center()), "{selector} outside chat");
    }
    assert!(cx.debug_bounds("reply-branch-button-2").is_none());
    assert!(cx.debug_bounds("reply-retry-button-2").is_none());
    assert!(cx.debug_bounds("remote-composer").is_some());
    assert!(cx.debug_bounds("remote-stop").is_some());
    assert!(cx.debug_bounds("remote-send").is_none());

    cx.update(|_, cx| {
        reader.update(cx, |reader, cx| {
            for (id, text) in [("a", "updated reply"), ("b", "next paragraph")] {
                reader.accept_event(Event::Live {
                    epoch: "epoch1".into(), run: "run1".into(),
                    item: json!({"session_id":"42", "id":id, "kind":"assistant", "text_preview":text}),
                }, cx);
            }
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("assistant-message-3").is_some());
    cx.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.session = Some(json!({"id":"42", "title":"Remote task",
                "engine":"claude", "state":"idle", "version":"2"}));
            reader.input.update(cx, |input, cx| {
                input.set_value("remote draft", window, cx);
                input.set_selected_range(12..12, cx);
            });
            assert!(reader.input.read(cx).focus_handle(cx).is_focused(window));
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("remote-stop").is_none());
    assert!(cx.debug_bounds("remote-send").is_some());
    cx.simulate_keystrokes("shift-enter");
    cx.update(|_, cx| {
        let reader = reader.read(cx);
        assert_eq!(reader.test_draft(cx), "remote draft\n");
        let mirror = reader.mirror.as_ref().unwrap();
        let id = mirror.id;
        assert!(id >= crate::app::REMOTE_MIRROR_BASE);
        let app_ref = app.read(cx);
        let mirror = app_ref.session(id).expect("mirror is reachable by ID");
        assert_eq!(mirror.title, "Remote task");
        assert_eq!(mirror.messages.len(), 4);
        assert_eq!(mirror.messages[2].text, "updated reply");
        assert_eq!(mirror.messages[3].text, "next paragraph");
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
