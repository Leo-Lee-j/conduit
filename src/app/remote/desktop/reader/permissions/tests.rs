use super::*;
use gpui_kit::{Modifiers, MouseButton, TestAppContext, size};
use std::prelude::v1::test;

fn saved() -> SavedHost {
    SavedHost {
        profile: HostProfile {
            id: HostId("permissions".into()),
            name: "Work".into(),
            origin: "http://127.0.0.1:1".into(),
            transport: Transport::Manual,
            credential_id: "fixture".into(),
        },
        protected_token: "fixture".into(),
    }
}

fn ready(reader: &mut RemoteReader) {
    reader._request = Task::ready(());
    reader._timer = Task::ready(());
    reader.realtime.stop();
    reader.busy = true;
    reader.command_busy = true;
    reader.error = None;
    reader.epoch = Some("epoch".into());
    reader.system =
        json!({"api_version":"v1","host_epoch":"epoch","writable":true,"server_time":1000});
    reader.session =
        Some(json!({"id":"42","engine":"codex","state":"idle","archived":false,"queued":false}));
    reader.permissions = Some(Permissions::parse(json!({"session_id":"42","version":"\"p1\"","engine":"codex",
        "permission":"workspace_write","choices":["read_only","workspace_write","full_access"],"can_change":true,"confined":false}), "42").unwrap());
    reader.fresh = Some(Instant::now());
}

#[gpui_kit::test]
fn execution_permission_editor_guards_stale_state_and_preserves_failed_drafts(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (_, cx, _) = crate::app::queue::tests::fixture(cx, "remote-permission-ui");
    cx.update(|window, cx| {
        let reader = cx.new(|cx| RemoteReader::new(saved(), "42".into(), window, cx));
        reader.update(cx, |reader, cx| {
            ready(reader);
            reader
                .input
                .update(cx, |input, cx| input.set_value("keep draft", window, cx));
            reader.edit_permission(cx);
            let old = reader.permission_edit_revision;
            reader.choose_permission(old, PermissionLevel::FullAccess, cx);
            reader.save_permission(old, cx);
            assert!(reader.pending.is_none());
            for state in [
                "running",
                "pending_save",
                "external_unknown",
                "waiting_input",
            ] {
                reader.session.as_mut().unwrap()["state"] = json!(state);
                reader.save_permission(reader.permission_edit_revision, cx);
                assert!(reader.pending.is_none());
            }
            reader.session.as_mut().unwrap()["state"] = json!("idle");
            reader.system["writable"] = json!(false);
            assert!(!reader.can_change_permission());
            reader.system["writable"] = json!(true);
            reader.epoch = Some("new-epoch".into());
            reader.save_permission(reader.permission_edit_revision, cx);
            assert!(reader.pending.is_none());
            reader.epoch = Some("epoch".into());
            reader.permissions.as_mut().unwrap().version = "\"p2\"".into();
            reader.save_permission(reader.permission_edit_revision, cx);
            assert!(reader.pending.is_none());
            reader.edit_permission(cx);
            reader.choose_permission(
                reader.permission_edit_revision,
                PermissionLevel::ReadOnly,
                cx,
            );
            reader.save_permission(reader.permission_edit_revision, cx);
            assert!(reader.pending.as_ref().unwrap().command.edits_permission());
            reader.finish_command(Err("disconnected".into()), cx);
            assert!(reader.pending.is_some());
            reader.finish_command(Ok(Progress::Failed("save failed".into())), cx);
            assert_eq!(
                reader.permission_edit.as_ref().unwrap().selected,
                PermissionLevel::ReadOnly
            );
            assert_eq!(reader.input.read(cx).value().as_ref(), "keep draft");
            reader.fresh = Some(Instant::now());
            reader.save_permission(reader.permission_edit_revision, cx);
            reader.finish_command(Ok(Progress::Succeeded), cx);
            assert!(reader.permission_edit.is_none());
            assert!(reader.permissions.is_none());
            assert_eq!(reader.input.read(cx).value().as_ref(), "keep draft");
            ready(reader);
            reader.permissions = None; // An old host leaves chat controls available.
            assert!(reader.writable());
            assert!(!reader.can_change_permission());
        });
    });
}

#[gpui_kit::test]
fn execution_permission_controls_click_and_save_at_compact_window_size(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-permission-clicks");
    cx.simulate_resize(size(px(900.), px(800.)));
    let reader = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.remote.desktop.loaded = true;
            app.remote.desktop.store.hosts.push(saved());
            app.open_remote_session(
                &RemoteSessionId {
                    host: HostId("permissions".into()),
                    session: "42".into(),
                },
                window,
                cx,
            );
        });
        let reader = app
            .read(cx)
            .remote
            .desktop
            .readers
            .values()
            .next()
            .unwrap()
            .clone();
        reader.update(cx, |reader, cx| {
            ready(reader);
            reader.history.state = "ready".into();
            cx.notify();
        });
        reader
    });
    for dismiss in ["escape", "outside"] {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let point = cx.debug_bounds("remote-permission-edit").unwrap().center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert!(cx.debug_bounds("remote-permission-save").is_some());
        if dismiss == "escape" {
            cx.simulate_keystrokes("escape");
        } else {
            let outside = gpui_kit::point(px(5.), px(5.));
            cx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
        }
        cx.run_until_parked();
        cx.update(|_, cx| assert!(reader.read(cx).permission_edit.is_none(), "{dismiss}"));
    }
    for selector in [
        "remote-permission-edit",
        "remote-permission-full_access",
        "remote-permission-save",
    ] {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let point = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("permission control visible: {selector}"))
            .center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    }
    cx.update(|_, cx| {
        assert_eq!(
            reader.read(cx).permission_edit.as_ref().unwrap().selected,
            PermissionLevel::FullAccess
        );
        assert!(
            reader
                .read(cx)
                .pending
                .as_ref()
                .unwrap()
                .command
                .edits_permission()
        );
        assert_eq!(app.read(cx).selected_session, Some(1));
    });
}
