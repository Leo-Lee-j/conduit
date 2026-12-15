use super::*;
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

#[gpui_kit::test]
fn creation_is_workspace_scoped_and_pending_request_survives_closing(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-workspace-manager");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.input.update(cx, |input, cx| input.set_value("local draft", window, cx));
        });
        let view = cx.new(|cx| WorkspaceView::new(app.downgrade(), SavedHost {
            profile:HostProfile { id:HostId("host".into()),name:"Work".into(),origin:"http://127.0.0.1:1".into(),transport:Transport::Manual,credential_id:"fixture".into() },
            protected_token:"fixture".into(),
        }, "w-other".into(), cx));
        view.update(cx, |view, cx| {
            view._request = Task::ready(()); view._timer = Task::ready(());
            view.open = true; view.busy = true; view.command_busy = true;
            view.system = json!({"api_version":"v1","host_epoch":"epoch","server_time":1000,"writable":true,
                "engines":[{"id":"codex"}],"session_management":{"version":1}});
            view.fresh = Some(Instant::now()); view.engine = Some("codex".into());
            assert!(view.can_create());
            view.system["writable"] = false.into();
            view.system["device_permissions"] = json!({"read":true,"control":false});
            assert!(!view.can_create());
            view.create(&json!("epoch"), "codex", cx);
            assert!(view.pending.is_none());
            assert_eq!(view.engine.as_deref(), Some("codex"));
            view.system["writable"] = true.into();
            view.system["device_permissions"]["control"] = true.into();
            view.last_render = Instant::now() - Duration::from_secs(3);
            view.tick(cx);
            assert!(view.open && view.fresh.is_some(), "normal idle frames must not close the manager before its refresh");
            view.last_render = Instant::now() - Duration::from_secs(11);
            view.tick(cx);
            assert!(view.open && view.busy, "a slow in-flight read must complete without being mistaken for a closed dialog");
            view.last_render = Instant::now();
            let generation = view.generation;
            view.select_archive(true, cx);
            assert!(!view.apply_snapshot(generation, Ok(Snapshot {
                system: view.system.clone(), sessions: vec![json!({"id":"stale-active"})], started: Instant::now(),
            })));
            assert!(view.sessions.is_empty());
            assert!(view.fresh.is_none());
            view.fresh = Some(Instant::now());
            view.create(&json!("old-epoch"), "codex", cx);
            view.create(&json!("epoch"), "claude", cx);
            assert!(view.pending.is_none());
            view.create(&json!("epoch"), "codex", cx);
            assert!(view.pending.is_some());
            assert!(!view.can_create());
            view.suspend(cx);
            assert!(view.pending.is_some());
            view.finish_command(Ok(Progress::NeedsReview), cx);
            assert_eq!(view.pending.as_ref().unwrap().1, Progress::NeedsReview);
            view.archived = true;
            view.finish_command(Ok(Progress::Created("42".into())), cx);
            assert!(!view.archived);
            assert!(view.pending.is_none());
            assert!(view.fresh.is_none());
            view.open = true; view.fresh = Some(Instant::now());
            view.system["session_management"] = Value::Null;
            assert!(!view.can_create());
            view.disconnect(cx);
            assert!(!view.can_create());
        });
        let app = app.read(cx);
        assert_eq!(app.selected_workspace, Some(0));
        assert_eq!(app.selected_session, Some(1));
        assert_eq!(app.input.read(cx).value().as_ref(), "local draft");
    });
}

#[gpui_kit::test]
fn workspace_row_opens_remote_reader_without_stacking_dialogs_or_touching_local_draft(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{Modifiers, MouseButton, size};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-workspace-navigation");
    cx.simulate_resize(size(px(1200.), px(900.)));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.input.update(cx, |input, cx| input.set_value("local draft", window, cx));
            app.remote.desktop.loaded = true;
            app.remote.desktop.store.hosts.push(SavedHost {
                profile: HostProfile { id:HostId("navigation-host".into()),name:"Work".into(),origin:"http://127.0.0.1:1".into(),transport:Transport::Manual,credential_id:"fixture".into() },
                protected_token:"fixture".into(),
            });
            app.open_remote_workspace(&HostId("navigation-host".into()), "w1".into(), "Workspace".into(), window, cx);
            let view = app.remote.desktop.workspaces.values().next().unwrap().clone();
            view.update(cx, |view, cx| {
                view._request = Task::ready(()); view._timer = Task::ready(()); view.busy = true;
                view.sessions = vec![json!({"id":"42","title":"Remote task","workspace_id":"w1","archived":false,"state":"idle"})];
                cx.notify();
            });
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let point = cx
        .debug_bounds("remote-workspace-session-42")
        .expect("session row visible")
        .center();
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        // The management dialog closes; the session opens as a main-area tab.
        assert_eq!(window.active_dialog_count(cx), 0);
        let app = app.read(cx);
        assert!(matches!(
            app.active_document(),
            Some(crate::app::files::DocumentTab::Remote(_))
        ));
        assert!(app.remote.desktop.readers.contains_key(&RemoteSessionId {
            host: HostId("navigation-host".into()),
            session: "42".into()
        }));
        assert_eq!(app.selected_session, Some(1));
        assert_eq!(app.input.read(cx).value().as_ref(), "local draft");
    });
}

#[gpui_kit::test]
fn sidebar_plus_opens_the_receipt_session_once_and_keeps_local_draft(cx: &mut TestAppContext) {
    use gpui_kit::{Modifiers, MouseButton, size};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-workspace-plus");
    cx.simulate_resize(size(px(1200.), px(900.)));
    let host = HostId("work".into());
    let system = json!({"api_version":"v1","host_epoch":"epoch","server_time":1000,"writable":true,
        "engines":[{"id":"codex"}],"session_management":{"version":1}});
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.input
                .update(cx, |input, cx| input.set_value("local draft", window, cx));
            let profile = HostProfile {
                id: host.clone(),
                name: "Work".into(),
                origin: "http://127.0.0.1:1".into(),
                transport: Transport::Manual,
                credential_id: "fixture".into(),
            };
            app.remote.desktop.loaded = true;
            app.remote.desktop.store.hosts.push(SavedHost {
                profile: profile.clone(),
                protected_token: "fixture".into(),
            });
            app.remote.hosts.add(profile);
            let state = app.remote.hosts.hosts.get_mut(&host).unwrap();
            state.apply_system(system.clone());
            state
                .snapshot
                .workspaces
                .push(json!({"id":"w1","name":"Work"}));
            state.snapshot.sessions.insert(
                "w1".into(),
                vec![json!({"id":"99","title":"Other","state":"idle"})],
            );
            let mut readonly = system.clone();
            readonly["device_permissions"] = json!({"control":false});
            state.apply_system(readonly);
            assert!(app.remote_create_engine("work", "w1", cx).is_none());
            app.remote
                .hosts
                .hosts
                .get_mut(&host)
                .unwrap()
                .apply_system(system.clone());
            assert!(app.remote_create_engine("work", "other", cx).is_none());
            assert_eq!(
                app.remote_create_engine("work", "w1", cx).as_deref(),
                Some("codex")
            );
            app.notify_remote_desktop(cx);
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let point = cx
        .debug_bounds("remote-workspace-new-session-work-w1")
        .unwrap()
        .center();
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    // The offline fixture fails immediately, potentially before mouse-up returns.
    // Check that the click reached the manager and didn't toggle its parent row.
    cx.run_until_parked();
    cx.update(|window, cx| {
        assert_eq!(window.active_dialog_count(cx), 0);
        let view = app.update(cx, |app, cx| {
            assert!(app.remote.desktop.collapsed.is_empty());
            let view = app
                .remote
                .desktop
                .workspaces
                .get(&(host.clone(), "w1".into()))
                .expect("plus created the workspace controller")
                .clone();
            assert!(view.read(cx).quick.is_none());
            // Drive the retry and inject the fresh response in the same frame,
            // before the test executor can run the fixture's failing I/O.
            app.remote
                .hosts
                .hosts
                .get_mut(&host)
                .unwrap()
                .apply_system(system.clone());
            app.new_remote_session_here("work", "w1", window, cx);
            assert!(app.remote_create_engine("work", "w1", cx).is_none());
            view
        });
        view.update(cx, |view, cx| {
            view._command = Task::ready(());
            view._timer = Task::ready(());
            view.command_busy = true;
            view.prepare_quick_command(Ok(system.clone()), Instant::now(), "codex", cx);
            assert!(view.pending.is_some());
            view.finish_command(Ok(Progress::Created("42".into())), cx);
        });
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert!(app.remote_session_shown("work", "42"));
        assert!(!app.remote_session_shown("work", "99"));
        assert_eq!(app.selected_session, Some(1));
        assert_eq!(app.input.read(cx).value().as_ref(), "local draft");
    });
}
