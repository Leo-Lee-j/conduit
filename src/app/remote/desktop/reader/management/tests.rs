use super::*;
use gpui_kit::{MouseButton, TestAppContext, size};
use std::prelude::v1::test;

#[gpui_kit::test]
fn metadata_edits_bind_version_and_preserve_chat_drafts_and_approvals(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-metadata-ui");
    cx.simulate_resize(size(px(1200.), px(900.)));
    let reader = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.input.update(cx, |input, cx| input.set_value("local draft", window, cx));
        });
        let reader = cx.new(|cx| RemoteReader::new(SavedHost {
            profile: HostProfile { id:HostId("metadata-host".into()),name:"Work".into(),origin:"http://127.0.0.1:1".into(),transport:Transport::Manual,credential_id:"fixture".into() },
            protected_token:"fixture".into(),
        }, "42".into(), window, cx));
        reader.update(cx, |reader, cx| {
            reader._request = Task::ready(()); reader._timer = Task::ready(());
            reader.busy = true; reader.command_busy = true;
            reader.error = None;
            reader.epoch = Some("epoch".into());
            reader.system = json!({"api_version":"v1","host_epoch":"epoch","writable":true,"server_time":1000});
            reader.session = Some(json!({"id":"42","state":"idle","archived":false,"queued":false}));
            reader.metadata = Some(json!({"session_id":"42","version":"\"m1\"","title":"old","pinned":false,"archived":false}));
            reader.fresh = Some(Instant::now());
            reader.input.update(cx, |input, cx| input.set_value("remote draft", window, cx));
            reader.approval = Some(json!({"id":"ticket"}));
            reader.edit_title(MenuTarget {
                id: RemoteSessionId { host: reader.saved.profile.id.clone(), session: reader.id.clone() },
                epoch: "epoch".into(), created_at: 10, title: "old".into(), pinned: false, version: Some("\"m1\"".into()),
            }, window, cx);
            reader.title_edit.as_ref().unwrap().input.update(cx, |input, cx| input.set_value("my rename", window, cx));
            // A newer metadata snapshot must not silently retarget an open editor.
            reader.metadata.as_mut().unwrap()["version"] = json!("\"m2\"");
            reader.change_metadata(&("epoch".into(), "\"m1\"".into()), SessionEdit::Rename("my rename".into()), cx);
            assert!(reader.pending.is_none());
            assert_eq!(reader.title_edit.as_ref().unwrap().input.read(cx).value().as_ref(), "my rename");
            reader.change_metadata(&("epoch".into(), "\"m2\"".into()), SessionEdit::Pin(true), cx);
            assert!(reader.pending.as_ref().unwrap().command.edits_metadata());
            reader.finish_command(Ok(Progress::Succeeded), cx);
            reader.apply_draft_clear(window, cx);
            assert_eq!(reader.input.read(cx).value().as_ref(), "remote draft");
            assert_eq!(reader.approval.as_ref().unwrap()["id"], "ticket");
            assert_eq!(reader.title_edit.as_ref().unwrap().input.read(cx).value().as_ref(), "my rename");
            assert!(reader.metadata.is_none());
            assert!(reader.fresh.is_none());
            assert!(reader.pending.is_none());
        });
        assert_eq!(app.read(cx).input.read(cx).value().as_ref(), "local draft");
        reader
    });
    cx.update(|_, cx| {
        reader.update(cx, |reader, cx| {
            reader.metadata = Some(json!({"session_id":"42","version":"\"m3\"","title":"current","pinned":true,"archived":true}));
            reader.fresh = Some(Instant::now());
            assert!(reader.restore_archived(cx).is_some());
            reader.change_metadata(&("epoch".into(), "\"m3\"".into()), SessionEdit::Archive(false), cx);
            reader.finish_command(Ok(Progress::Failed("save failed".into())), cx);
            assert!(reader.title_edit.is_some());
            assert_eq!(reader.input.read(cx).value().as_ref(), "remote draft");
            assert!(!reader.can_manage()); // Requires a new snapshot after failure.
            reader.disconnect(cx);
            assert!(!reader.can_manage());
        });
    });
}

#[gpui_kit::test]
fn sidebar_menu_edits_an_unopened_session_without_navigation_and_rejects_stale_targets(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-sidebar-menu");
    cx.simulate_resize(size(px(1200.), px(900.)));
    let id = RemoteSessionId {
        host: HostId("work".into()),
        session: "1".into(),
    };
    let system = json!({"api_version":"v1","host_epoch":"epoch","server_time":1000,"writable":true,"session_management":{"version":1}});
    let session = json!({"id":"1","created_at":10,"title":"Remote task","archived":false,"pinned":false,"state":"idle"});
    let metadata = json!({"session_id":"1","version":"\"m1\"","title":"Remote task","archived":false,"pinned":false});
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.input
                .update(cx, |input, cx| input.set_value("local draft", window, cx));
            app.remote.desktop.loaded = true;
            for name in ["work", "other"] {
                let profile = HostProfile {
                    id: HostId(name.into()),
                    name: name.into(),
                    origin: "http://127.0.0.1:1".into(),
                    transport: Transport::Manual,
                    credential_id: "fixture".into(),
                };
                app.remote.desktop.store.hosts.push(SavedHost {
                    profile: profile.clone(),
                    protected_token: "fixture".into(),
                });
                app.remote.hosts.add(profile.clone());
                let host = app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
                host.apply_system(system.clone());
                host.snapshot
                    .workspaces
                    .push(json!({"id":"w","name":"Remote workspace"}));
                host.snapshot
                    .sessions
                    .insert("w".into(), vec![session.clone()]);
            }
            app.notify_remote_desktop(cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let point = cx
        .debug_bounds("remote-session-row-work-1")
        .unwrap()
        .center();
    cx.simulate_mouse_down(point, MouseButton::Right, Default::default());
    cx.simulate_mouse_up(point, MouseButton::Right, Default::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        assert!(window.has_active_dialog(cx));
        let state = app.read(cx);
        assert_eq!(state.active_remote, None);
        assert_eq!(state.selected_session, Some(1));
        assert_eq!(state.input.read(cx).value().as_ref(), "local draft");
        assert_eq!(state.remote.desktop.readers.len(), 1);
        let reader = state.remote.desktop.readers[&id].clone();
        let binding = MenuTarget::current(state, &id, cx).unwrap();
        let other = MenuTarget::current(
            state,
            &RemoteSessionId {
                host: HostId("other".into()),
                session: "1".into(),
            },
            cx,
        )
        .unwrap();
        let view = reader.read(cx);
        assert!(!view.open && !view.busy && !view.realtime.connected);
        assert_eq!(
            view.title_edit
                .as_ref()
                .unwrap()
                .input
                .read(cx)
                .value()
                .as_ref(),
            "Remote task"
        );
        let build = |target, time, sys: &Value, session: &Value, metadata: &Value| {
            view.menu_command(
                target,
                SessionEdit::Pin(true),
                &MenuSnapshot {
                    started: time,
                    system: sys.clone(),
                    session: session.clone(),
                    metadata: metadata.clone(),
                },
                cx,
            )
        };
        let now = Instant::now();
        assert!(
            build(&binding, now, &system, &session, &metadata)
                .unwrap()
                .edits_metadata()
        );
        assert!(build(&other, now, &system, &session, &metadata).is_err());
        let mut versioned = binding.clone();
        versioned.version = Some("\"older\"".into());
        assert!(build(&versioned, now, &system, &session, &metadata).is_err());
        assert!(
            build(
                &binding,
                now - Duration::from_secs(11),
                &system,
                &session,
                &metadata
            )
            .is_err()
        );
        for (key, value) in [
            ("host_epoch", json!("restart")),
            ("writable", json!(false)),
            ("device_permissions", json!({"control":false})),
        ] {
            let mut changed = system.clone();
            changed[key] = value;
            assert!(build(&binding, now, &changed, &session, &metadata).is_err());
        }
        let mut recreated = session.clone();
        recreated["created_at"] = json!(11);
        assert!(build(&binding, now, &system, &recreated, &metadata).is_err());
        for (key, value) in [
            ("title", json!("changed")),
            ("archived", json!(true)),
            ("pinned", json!(true)),
        ] {
            let mut changed = metadata.clone();
            changed[key] = value;
            assert!(build(&binding, now, &system, &session, &changed).is_err());
        }
    });
    assert!(cx.debug_bounds("remote-title-save").is_some());
}
