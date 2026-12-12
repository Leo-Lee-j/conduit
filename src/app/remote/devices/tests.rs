use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::{
    Modifiers, MouseButton, ScrollDelta, ScrollWheelEvent, TestAppContext, VisualTestContext,
    point, size,
};
use std::prelude::v1::test;

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let viewport = cx.debug_bounds("remote-setup-body").unwrap();
    let target = cx.debug_bounds(selector).expect(selector);
    // Pairing options can put device actions below the dialog's clip bounds
    // on short windows. Reveal them before sending pointer events.
    if target.top() < viewport.top() || target.bottom() > viewport.bottom() {
        cx.simulate_event(ScrollWheelEvent {
            position: point(viewport.center().x, viewport.top() + px(1.)),
            delta: ScrollDelta::Pixels(point(px(0.), viewport.center().y - target.center().y)),
            ..Default::default()
        });
        draw(cx);
    }
    let point = cx.debug_bounds(selector).unwrap().center();
    assert!(
        viewport.contains(&point),
        "{selector} must be visible before clicking"
    );
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    draw(cx);
}

fn pair(host: &Host, native: bool) -> String {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let link = host.link().unwrap();
    let value: Value = agent
        .post(format!("{}/api/remote/v1/auth/pair", host.origin()))
        .header("Origin", host.origin())
        .send_json(json!({"secret":link.split_once("#pair=").unwrap().1,
            "device_name":"Same name", "client": if native { "native" } else { "browser" }}))
        .unwrap()
        .body_mut()
        .read_json()
        .unwrap();
    value["device_id"].as_str().unwrap().into()
}

#[gpui_kit::test]
fn host_device_panel_refreshes_and_revokes_only_clicked_pairing(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-device-panel");
    let host = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = true;
            app.remote_start("", cx).unwrap();
            app.remote_setup_dialog(window, cx);
            app.remote.server.as_ref().unwrap().host.clone()
        })
    });
    cx.simulate_resize(size(px(850.), px(500.)));
    draw(cx);
    assert!(cx.debug_bounds("remote-devices-empty").is_some());
    let first = pair(&host, false);
    std::thread::sleep(Duration::from_millis(410));
    let second = pair(&host, true);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.input
                .update(cx, |input, cx| input.set_value("local draft", window, cx));
            app.poll_remote_devices(cx);
            assert_eq!(app.remote.paired_devices.len(), 2);
            let selected = app.selected_session;
            // Even an existing device ID must not be acted on by a stale host window.
            app.revoke_remote_device("old-host-epoch", &second, cx);
            assert_eq!(host.paired_devices().len(), 2);
            assert_eq!(app.selected_session, selected);
        })
    });
    draw(cx);
    // GPUI's test API requires static selectors; retain these two test-only strings.
    let first_button: &'static str = Box::leak(format!("remote-revoke-{first}").into_boxed_str());
    let second_button: &'static str = Box::leak(format!("remote-revoke-{second}").into_boxed_str());
    for selector in [first_button, second_button] {
        let bounds = cx.debug_bounds(selector).unwrap();
        assert!(
            bounds.top() >= px(0.) && bounds.bottom() <= px(500.),
            "{bounds:?}"
        );
    }
    assert!(cx.debug_bounds("remote-devices-empty").is_none());
    click(cx, second_button);
    assert_eq!(host.paired_devices().len(), 1);
    assert_eq!(host.paired_devices()[0].id.as_ref(), first);
    assert!(host.active());
    assert!(cx.debug_bounds(second_button).is_none());
    cx.update(|window, cx| {
        assert!(window.has_active_dialog(cx));
        assert_eq!(app.read(cx).input.read(cx).value().as_ref(), "local draft");
        assert_eq!(
            app.read(cx).remote.error.as_deref(),
            Some(conduit::i18n::text("remote.device_revoked").as_str())
        );
    });
    click(cx, first_button);
    assert!(host.paired_devices().is_empty());
    assert!(host.active());
    assert!(cx.debug_bounds("remote-devices-empty").is_some());
    assert!(cx.debug_bounds("remote-pair").is_some());
    click(cx, "remote-stop");
    assert!(!host.active());
}

#[gpui_kit::test]
fn host_device_permission_clicks_isolate_devices_and_reject_stale_actions(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-device-permissions");
    let host = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = true;
            app.remote_start("", cx).unwrap();
            app.input
                .update(cx, |input, cx| input.set_value("local draft", window, cx));
            app.remote_setup_dialog(window, cx);
            app.remote.server.as_ref().unwrap().host.clone()
        })
    });
    let first = pair(&host, false);
    std::thread::sleep(Duration::from_millis(410));
    let second = pair(&host, true);
    cx.simulate_resize(size(px(850.), px(500.)));
    cx.update(|_, cx| app.update(cx, |app, cx| app.poll_remote_devices(cx)));
    draw(cx);
    let selector: &'static str = Box::leak(format!("remote-permission-{second}").into_boxed_str());
    let bounds = cx.debug_bounds(selector).unwrap();
    assert!(
        bounds.left() >= px(0.) && bounds.right() <= px(850.) && bounds.bottom() <= px(500.),
        "{bounds:?}"
    );
    click(cx, selector);
    assert_eq!(host.device_control(&first), Some(true));
    assert_eq!(host.device_control(&second), Some(false));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.set_remote_device_control("old-epoch", &second, false, cx);
            app.set_remote_device_control(host.epoch(), &second, true, cx);
            assert_eq!(host.device_control(&second), Some(false));
            assert_eq!(app.input.read(cx).value().as_str(), "local draft");
            assert_eq!(app.selected_session, Some(1));
        })
    });
    click(cx, selector);
    assert_eq!(host.device_control(&second), Some(true));
    assert_eq!(host.paired_devices().len(), 2);
    click(cx, "remote-stop");
}

#[gpui_kit::test]
fn host_device_workspace_scope_edit_updates_existing_pairing(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-device-scope-edit");
    let host = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = true;
            app.remote_start("", cx).unwrap();
            app.remote_setup_dialog(window, cx);
            app.remote.server.as_ref().unwrap().host.clone()
        })
    });
    let device = pair(&host, true);
    let workspace = cx.update(|_, cx| {
        app.read(cx)
            .store
            .workspaces
            .first()
            .map(|workspace| workspace_key(&workspace.path))
            .expect("fixture workspace")
    });
    cx.update(|_, cx| app.update(cx, |app, cx| app.poll_remote_devices(cx)));
    draw(cx);

    let edit: &'static str =
        Box::leak(format!("remote-device-scope-edit-{device}").into_boxed_str());
    click(cx, edit);
    let selected: &'static str =
        Box::leak(format!("remote-device-scope-selected-{device}").into_boxed_str());
    click(cx, selected);
    let workspace_row: &'static str =
        Box::leak(format!("remote-device-scope-workspace-0-{device}").into_boxed_str());
    click(cx, workspace_row);
    let save: &'static str =
        Box::leak(format!("remote-device-scope-save-{device}").into_boxed_str());
    click(cx, save);

    assert_eq!(
        host.device_scope(&device),
        Some(WorkspaceScope::Selected {
            ids: vec![workspace],
        })
    );
    assert_eq!(host.paired_devices().len(), 1);
    assert_eq!(host.paired_devices()[0].id.as_ref(), device);
    assert!(host.active());
    assert!(cx.debug_bounds(edit).is_some());
    assert!(cx.debug_bounds(save).is_none());
    click(cx, "remote-stop");
}
