use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext};
use std::prelude::v1::test;

#[test]
fn pairing_qr_decodes_exact_url_with_quiet_zone_at_common_display_scales() {
    let origins = [
        "http://192.168.123.234:47831".to_owned(),
        "https://desktop.example.ts.net".to_owned(),
        format!("https://{}.{}.ts.net", "d".repeat(63), "t".repeat(63)),
    ];
    for origin in origins {
        let url = format!("{origin}/#pair={}", "aB7_-".repeat(8) + "XYZ");
        let code = encode(&url).unwrap();
        for scale in [1., 1.25, 1.5, 2.] {
            let side = (QR_SIZE * scale) as usize;
            let module = module_pixels(&code, side as f32) as usize;
            let offset = (side - (code.size() as usize + 8) * module) / 2 + 4 * module;
            let mut pixels = vec![255u8; side * side];
            for y in 0..code.size() {
                for x in 0..code.size() {
                    if code.get_module(x, y) {
                        for py in offset + y as usize * module..offset + (y as usize + 1) * module {
                            for px in
                                offset + x as usize * module..offset + (x as usize + 1) * module
                            {
                                pixels[py * side + px] = 0;
                            }
                        }
                    }
                }
            }
            assert!(
                pixels[..side * module * 4]
                    .iter()
                    .all(|pixel| *pixel == 255)
            );
            let mut decoder = quircs::Quirc::default();
            let codes: Vec<_> = decoder.identify(side, side, &pixels).collect();
            assert_eq!(codes.len(), 1);
            let decoded = codes.into_iter().next().unwrap().unwrap().decode().unwrap();
            assert_eq!(decoded.payload, url.as_bytes());
        }
    }
}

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

fn shown_link(app: &Entity<ConduitApp>, cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| {
        app.read(cx)
            .remote
            .pairing_qr
            .as_ref()
            .unwrap()
            .ticket
            .url()
            .to_owned()
    })
}

#[gpui_kit::test]
fn pairing_qr_clicks_share_refresh_hide_consume_and_reject_stale_hosts(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let countdown = conduit::i18n::format("remote.qr_hint", &[("seconds", "287".into())]);
    assert!(countdown.contains("287") && !countdown.contains("{seconds}"));
    let (app, cx, _) = fixture(cx, "remote-pairing-qr");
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
    assert!(cx.debug_bounds("remote-qr-image").is_none());
    click(cx, "remote-pair");
    let copied = host.link().unwrap();
    click(cx, "remote-qr-toggle");
    assert_eq!(shown_link(&app, cx), copied);
    let bounds = cx.debug_bounds("remote-qr-image").unwrap();
    assert!(bounds.size.width >= px(QR_SIZE) && bounds.size.height >= px(QR_SIZE));
    click(cx, "remote-pair");
    assert_eq!(shown_link(&app, cx), copied);
    cx.update(|_, cx| assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), copied));
    click(cx, "remote-qr-refresh");
    let refreshed = shown_link(&app, cx);
    assert_ne!(refreshed, copied);
    assert_eq!(host.link().unwrap(), refreshed);
    click(cx, "remote-qr-toggle");
    assert!(cx.debug_bounds("remote-qr-image").is_none());
    assert_eq!(host.link().unwrap(), refreshed);
    click(cx, "remote-qr-toggle");
    assert_eq!(shown_link(&app, cx), refreshed);
    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(app.remote.pairing_qr.is_none());
            assert_eq!(host.link().unwrap(), refreshed);
            app.remote_setup_dialog(window, cx);
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("remote-qr-image").is_none());
    click(cx, "remote-qr-toggle");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    assert_eq!(
        agent
            .post(format!("{}/api/remote/v1/auth/pair", host.origin()))
            .header("Origin", host.origin())
            .send_json(json!({"secret": refreshed.split_once("#pair=").unwrap().1,
            "device_name":"QR phone"}))
            .unwrap()
            .status(),
        200
    );
    cx.update(|_, cx| app.update(cx, |app, cx| app.poll_remote_pairing(cx)));
    draw(cx);
    assert!(cx.debug_bounds("remote-qr-image").is_none());
    click(cx, "remote-qr-toggle");
    assert_ne!(shown_link(&app, cx), refreshed);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            host.pairing_link(true).unwrap();
            app.poll_remote_pairing(cx);
            assert!(app.remote.pairing_qr.is_none());
            app.show_remote_pairing(host.epoch(), false, cx);
            host.stop();
            app.poll_remote_pairing(cx);
            assert!(app.remote.pairing_qr.is_none());
            app.remote_start("", cx).unwrap();
            app.show_remote_pairing(host.epoch(), true, cx);
            assert!(app.remote.pairing_qr.is_none());
            let current = app.remote.server.as_ref().unwrap().host.clone();
            app.show_remote_pairing(current.epoch(), false, cx);
            assert!(app.remote.pairing_qr.is_some());
            app.remote.revoke();
            assert!(app.remote.pairing_qr.is_none());
        })
    });
}

#[gpui_kit::test]
fn pairing_permission_choice_precedes_start_and_invalidates_visible_and_copied_links(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-pairing-permission");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            // Show the offline chooser without starting any Tailscale probe.
            app.writable = false;
            app.input
                .update(cx, |input, cx| input.set_value("local draft", window, cx));
            app.remote_setup_dialog(window, cx);
        })
    });
    cx.simulate_resize(size(px(850.), px(500.)));
    draw(cx);
    click(cx, "remote-pair-read-only");
    let host = cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(app.remote.pairing_read_only);
            app.writable = true;
            app.remote_start("", cx).unwrap();
            app.copy_remote_pair(cx);
            app.remote.server.as_ref().unwrap().host.clone()
        })
    });
    draw(cx);
    assert!(!host.pairing_control());
    let original = host.pairing_link(false).unwrap();
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            original.url()
        )
    });
    click(cx, "remote-qr-toggle");
    assert_eq!(shown_link(&app, cx), original.url());
    click(cx, "remote-pair-control");
    assert!(host.pairing_control());
    assert!(host.pairing_remaining(&original).is_none());
    assert!(cx.debug_bounds("remote-qr-image").is_none());
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            original.url(),
            "do not overwrite another clipboard item on a permission click"
        );
        assert_eq!(
            app.read(cx).remote.error.as_deref(),
            Some(conduit::i18n::text("remote.pair_permission_changed").as_str())
        );
    });
    click(cx, "remote-qr-toggle");
    let control_link = shown_link(&app, cx);
    assert_ne!(control_link, original.url());
    click(cx, "remote-pair-control");
    assert_eq!(shown_link(&app, cx), control_link);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.set_remote_pairing_control(Some("old-epoch"), true, false, cx);
            app.set_remote_pairing_control(None, true, false, cx);
            app.set_remote_pairing_control(Some(host.epoch()), false, true, cx);
            assert!(host.pairing_control());
            assert_eq!(host.link().unwrap(), control_link);
        })
    });
    click(cx, "remote-pair-read-only");
    assert!(cx.debug_bounds("remote-qr-image").is_none());
    click(cx, "remote-pair");
    click(cx, "remote-qr-toggle");
    let readonly_link = shown_link(&app, cx);
    assert_ne!(readonly_link, control_link);
    cx.update(|_, cx| {
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            readonly_link
        )
    });
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    let paired: Value = agent
        .post(format!("{}/api/remote/v1/auth/pair", host.origin()))
        .header("Origin", host.origin())
        .send_json(
            json!({"secret":readonly_link.split_once("#pair=").unwrap().1,
            "device_name":"Read-only phone"}),
        )
        .unwrap()
        .body_mut()
        .read_json()
        .unwrap();
    assert_eq!(paired["device_permissions"]["control"], false);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.poll_remote_pairing(cx);
            assert!(app.remote.pairing_qr.is_none());
            assert_eq!(app.input.read(cx).value().as_str(), "local draft");
            assert_eq!(app.selected_session, Some(1));
        })
    });
    cx.simulate_keystrokes("escape");
    draw(cx);
    cx.update(|window, cx| app.update(cx, |app, cx| app.remote_setup_dialog(window, cx)));
    draw(cx);
    assert!(!host.pairing_control());
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.remote.revoke();
            app.remote_start("", cx).unwrap();
            let current = app.remote.server.as_ref().unwrap().host.clone();
            assert!(
                !current.pairing_control(),
                "keep the user's choice during this app process"
            );
            app.set_remote_pairing_control(Some(host.epoch()), false, true, cx);
            assert!(!current.pairing_control());
            assert!(
                !RemoteUi::default().pairing_read_only,
                "the choice is not persisted as an application setting"
            );
            app.remote.revoke();
        })
    });
}
