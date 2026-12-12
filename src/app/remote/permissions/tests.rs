use super::*;
use crate::app::queue::tests::{fixture, running};
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

fn change(app: &ConduitApp, host: &Host, permission: PermissionLevel) -> Write {
    Write::Permission {
        session: 2,
        version: app.remote_permission_version(host, app.session(2).unwrap()),
        permission,
    }
}

#[gpui_kit::test]
fn execution_permission_saves_target_and_blocks_turns_until_confirmed(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-execution-permission");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.session_mut(2).unwrap().permission = PermissionLevel::WorkspaceWrite;
            let original = app.session(1).unwrap().permission;
            app.input
                .update(cx, |input, cx| input.set_value("keep draft", window, cx));
            let state = app.remote_read(&host, Read::Permission(2), cx).unwrap();
            let parsed = remote::client::permissions::Permissions::parse(state, "2").unwrap();
            assert!(parsed.can_change);
            assert_eq!(parsed.choices.len(), 3);
            let stale = change(app, &host, PermissionLevel::ReadOnly);
            let command = change(app, &host, PermissionLevel::FullAccess);
            assert!(
                app.remote_write(&host, "permission", command, cx)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(app.remote.pending.len(), 1);
            assert_eq!(
                app.remote_permission(&host, 2).unwrap()["can_change"],
                false
            );
            assert!(app.remote_permission_save_pending(2));
            assert_eq!(
                app.remote_session(&host, app.session(2).unwrap())["state"],
                "pending_save"
            );
            assert!(!app.remote_permission_save_pending(1));
            // No CLI is launched: the final dispatch boundary waits for the save,
            // including desktop sends and queue/automation entry points.
            assert_eq!(
                app.start_turn(
                    1,
                    Some(2),
                    Provider::Claude,
                    "should wait".to_owned(),
                    true,
                    cx
                )
                .unwrap_err(),
                conduit::i18n::text("remote_desktop.permission_saving")
            );
            let command = change(app, &host, PermissionLevel::ReadOnly);
            assert_eq!(
                app.remote_write(&host, "pending", command, cx)
                    .unwrap_err()
                    .http_status,
                409
            );
            app.persistence.flush();
            app.poll_remote(window, cx);
            assert!(!app.remote_permission_save_pending(2));
            assert_eq!(
                app.session(2).unwrap().permission,
                PermissionLevel::FullAccess
            );
            assert_eq!(app.session(1).unwrap().permission, original);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "keep draft");
            assert_eq!(
                app.remote_write(&host, "stale", stale, cx)
                    .unwrap_err()
                    .http_status,
                412
            );
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn execution_permission_rejects_busy_external_archived_and_confined_sessions(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-execution-guards");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let _events = running(app, 2);
            let command = change(app, &host, PermissionLevel::FullAccess);
            assert_eq!(
                app.remote_write(&host, "running", command, cx)
                    .unwrap_err()
                    .http_status,
                409
            );
            app.session_control.runs.remove(&2);
            app.queued_messages.insert(
                2,
                crate::store::QueuedMessage {
                    text: "queued".into(),
                    references: vec![],
                    paused: None,
                },
            );
            let command = change(app, &host, PermissionLevel::FullAccess);
            assert_eq!(
                app.remote_write(&host, "queued", command, cx)
                    .unwrap_err()
                    .http_status,
                409
            );
            app.queued_messages.remove(&2);
            app.session_mut(2).unwrap().provider = Provider::Codex; // Unobserved native context.
            assert!(app.remote_external_blocked(2));
            let command = change(app, &host, PermissionLevel::FullAccess);
            assert_eq!(
                app.remote_write(&host, "external", command, cx)
                    .unwrap_err()
                    .http_status,
                409
            );
            app.session_mut(2).unwrap().native_id = None;
            app.session_mut(2).unwrap().archived = true;
            let command = change(app, &host, PermissionLevel::FullAccess);
            assert_eq!(
                app.remote_write(&host, "archived", command, cx)
                    .unwrap_err()
                    .http_status,
                409
            );
            app.session_mut(2).unwrap().archived = false;
            let stale = change(app, &host, PermissionLevel::FullAccess);
            app.store
                .design
                .projects
                .push(crate::design::DesignProject {
                    id: 1,
                    design_session: Some(2),
                    ..Default::default()
                });
            assert_eq!(
                app.remote_write(&host, "new-confinement", stale, cx)
                    .unwrap_err()
                    .http_status,
                412
            );
            app.session_mut(2).unwrap().permission = PermissionLevel::FullAccess; // Legacy stored value must never be advertised.
            let state = app.remote_permission(&host, 2).unwrap();
            assert_eq!(state["permission"], "workspace_write");
            assert_eq!(state["choices"], json!(["workspace_write"]));
            assert_eq!(state["can_change"], false);
            remote::client::permissions::Permissions::parse(state, "2").unwrap();
            for permission in [
                PermissionLevel::FullAccess,
                PermissionLevel::ReadOnly,
                PermissionLevel::WorkspaceWrite,
            ] {
                let command = change(app, &host, permission);
                assert_eq!(
                    app.remote_write(&host, "confined", command, cx)
                        .unwrap_err()
                        .code,
                    "permission_confined"
                );
            }
            assert!(app.remote.pending.is_empty());
            app.session_mut(2).unwrap().is_subagent = true;
            assert_eq!(
                app.remote_permission(&host, 2).unwrap_err().http_status,
                404
            );
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn execution_permission_failure_rolls_back_and_preserves_newer_desktop_choice(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-execution-rollback");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.selected_workspace = Some(1);
            app.selected_session = Some(2);
            for later in [
                None,
                Some(PermissionLevel::ReadOnly),
                Some(PermissionLevel::FullAccess),
            ] {
                app.session_mut(2).unwrap().permission = PermissionLevel::WorkspaceWrite;
                app.persistence =
                    crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
                let command = change(app, &host, PermissionLevel::FullAccess);
                app.remote_write(&host, "failure", command, cx).unwrap();
                assert!(app.composer_save_pending());
                if let Some(later) = later {
                    app.set_session_permission(PermissionLevel::ReadOnly, window, cx);
                    // A later desktop choice wins even after returning to the
                    // same value the failed remote request had applied.
                    app.set_session_permission(later, window, cx);
                    assert_eq!(app.session(2).unwrap().permission, later);
                }
                app.persistence.flush();
                app.poll_remote(window, cx);
                assert_eq!(
                    app.session(2).unwrap().permission,
                    later.unwrap_or(PermissionLevel::WorkspaceWrite)
                );
                assert!(!app.remote_permission_save_pending(2));
            }
        })
    });
    host.stop();
}
