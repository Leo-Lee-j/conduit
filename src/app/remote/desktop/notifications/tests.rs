use super::*;
use crate::notifications::{Level, Notice};
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

#[gpui_kit::test]
fn remote_notification_opens_only_its_host_session_and_preserves_local_draft(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-notifications");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.remote.desktop.loaded = true;
            app.input.update(cx, |input, cx| input.set_value("local draft", window, cx));
            let profile = HostProfile {
                id: HostId("work".into()), name: "Work".into(), origin: "http://127.0.0.1:1".into(),
                transport: Transport::Manual, credential_id: "fixture".into(),
            };
            app.remote.desktop.store.hosts.push(SavedHost { profile: profile.clone(), protected_token: "fixture".into() });
            app.remote.hosts.add(profile.clone());
            let host = app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
            host.apply_system(json!({"host_epoch":"epoch"}));
            host.snapshot.sessions.insert("workspace".into(), vec![json!({
                "id":"1", "title":"Remote", "created_at":42, "state":"waiting_input", "run_id":"run", "pending_request":{"ticket":"q"}
            })]);
            let local = (app.selected_workspace, app.selected_session);
            app.poll_remote_notifications(cx);
            let record = app.notifications.center.records().iter().find(|r| r.source == Source::Remote).unwrap().clone();
            assert_eq!(record.lifecycle, Lifecycle::Active);
            let target = record.target.unwrap();
            // Exercise the same central router used by the toast and notification center.
            app.open_notification(record.id, window, cx);
            assert!(!window.has_active_dialog(cx));
            assert!(matches!(app.active_document(), Some(crate::app::files::DocumentTab::Remote(_))));
            assert!(app.remote.desktop.readers.contains_key(&RemoteSessionId { host: profile.id.clone(), session: "1".into() }));
            assert_eq!((app.selected_workspace, app.selected_session), local);
            assert_eq!(app.input.read(cx).value().as_str(), "local draft");
            window.close_all_dialogs(cx);
            let host = app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
            host.snapshot.sessions.get_mut("workspace").unwrap()[0]["pending_request"] = Value::Null;
            app.poll_remote_notifications(cx);
            assert_eq!(app.notifications.center.get(record.id).unwrap().lifecycle, Lifecycle::Resolved);
            let host = app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
            host.mark_failed("offline");
            assert!(!app.open_remote_notification(&target, window, cx));
            let host = app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
            host.status = HostStatus::Ready;
            host.epoch = Some("restart".into());
            assert!(!app.open_remote_notification(&target, window, cx));
            let host = app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
            host.epoch = Some("epoch".into());
            host.snapshot.sessions.get_mut("workspace").unwrap()[0]["created_at"] = json!(43);
            assert!(!app.open_remote_notification(&target, window, cx));
            app.remote.desktop.store.hosts.clear();
            app.remote.hosts.remove(&profile.id);
            assert!(!app.open_remote_notification(&target, window, cx));
            let id = app.notify_user(Notice::new(Source::Remote, Level::Info, "Remote", "Result").target(target), cx);
            app.open_notification(id, window, cx);
            assert!(app.plugins.right_is(conduit::plugins::builtins::NOTIFICATIONS));
            assert_eq!((app.selected_workspace, app.selected_session), local);
        });
    });
}
