use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use std::prelude::v1::test;

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
}
fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let point = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    draw(cx);
}

#[gpui_kit::test]
fn workspace_scope_picker_binds_links_before_start_and_rejects_stale_clicks(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "workspace-scope-picker");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false; // No Tailscale probe.
            app.remote_setup_dialog(window, cx);
        })
    });
    cx.simulate_resize(size(px(900.), px(800.)));
    draw(cx);
    click(cx, "remote-scope-selected");
    assert!(cx.debug_bounds("remote-scope-workspace-1").is_some());
    click(cx, "remote-scope-workspace-1");
    let (host, scope) = cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let scope = WorkspaceScope::Selected {
                ids: vec![workspace_key(&app.store.workspaces[1].path)],
            };
            assert_eq!(app.remote.pairing_scope, scope);
            app.writable = true;
            app.remote_start("", cx).unwrap();
            (app.remote.server.as_ref().unwrap().host.clone(), scope)
        })
    });
    assert_eq!(host.pairing_scope(), scope);
    draw(cx);
    click(cx, "remote-qr-toggle");
    let original = host.pairing_link(false).unwrap();
    click(cx, "remote-scope-selected");
    assert_eq!(host.link().unwrap(), original.url());
    click(cx, "remote-scope-workspace-0");
    assert!(host.pairing_remaining(&original).is_none());
    assert!(cx.debug_bounds("remote-qr-image").is_none());
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let before = host.pairing_scope();
            app.set_remote_pairing_scope(Some("old-epoch"), &before, WorkspaceScope::All {}, cx);
            app.set_remote_pairing_scope(Some(host.epoch()), &scope, WorkspaceScope::All {}, cx);
            assert_eq!(host.pairing_scope(), before);
            app.remote.revoke();
            app.remote_start("", cx).unwrap();
            assert_eq!(
                app.remote.server.as_ref().unwrap().host.pairing_scope(),
                before
            );
            assert_eq!(app.selected_session, Some(1));
        })
    });
}
