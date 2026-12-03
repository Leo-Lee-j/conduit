use super::{DocumentTab, FileKey, MAX_ZOOM, MIN_ZOOM};
use gpui_kit::{
    Bounds, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels, Point, ScrollDelta,
    ScrollWheelEvent, TestAppContext, VisualTestContext, point, px, size,
};

fn draw(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            let _ = window.draw(cx);
        });
    }
}

// Drive the real file preview so gesture routing and per-document ownership are covered together.
#[gpui_kit::test]
fn content_image_preview_zoom_pan_release_and_tab_isolation(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "image-navigation");
    for name in ["first.png", "second.png"] {
        image::RgbaImage::from_pixel(400, 200, image::Rgba([10, 20, 30, 255]))
            .save(root.join(name))
            .unwrap();
    }
    cx.simulate_resize(size(px(1200.), px(800.)));
    let first = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.store.ui.files_open_beside = false;
            app.open_workspace_file(
                FileKey {
                    workspace: root.clone(),
                    relative: "first.png".into(),
                },
                true,
                window,
                cx,
            );
            app.active_file.unwrap()
        })
    });
    draw(cx);
    let preview = app.read_with(cx, |app, _| {
        app.files.documents[&first].image_preview.clone().unwrap()
    });
    let viewport = cx.debug_bounds("file-image-preview").unwrap();
    let anchor = viewport.center() + point(px(40.), px(20.));
    let before = preview.read_with(cx, |preview, _| preview.image_bounds());
    cx.simulate_event(ScrollWheelEvent {
        position: anchor,
        delta: ScrollDelta::Pixels(point(px(0.), px(80.))),
        ..Default::default()
    });
    draw(cx);
    preview.read_with(cx, |preview, _| assert_eq!(preview.image_bounds(), before));

    cx.simulate_event(ScrollWheelEvent {
        position: anchor,
        delta: ScrollDelta::Pixels(point(px(0.), px(80.))),
        modifiers: Modifiers {
            control: true,
            ..Default::default()
        },
        ..Default::default()
    });
    draw(cx);
    preview.read_with(cx, |preview, _| {
        let after = preview.image_bounds();
        assert!(after.size.width > before.size.width);
        let at = |bounds: Bounds<Pixels>| {
            (
                (anchor.x - bounds.left()) / bounds.size.width,
                (anchor.y - bounds.top()) / bounds.size.height,
            )
        };
        assert!((at(before).0 - at(after).0).abs() < 0.0001);
        assert!((at(before).1 - at(after).1).abs() < 0.0001);
    });
    let initial_pan = preview.read_with(cx, |preview, _| preview.pan);
    let end = anchor + point(px(45.), px(30.));
    for button in [MouseButton::Left, MouseButton::Right] {
        cx.simulate_mouse_move(anchor, None, Modifiers::default());
        cx.simulate_mouse_down(anchor, button, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_move(end, Some(button), Modifiers::default());
        draw(cx);
        let expected = if button == MouseButton::Right {
            initial_pan + end - anchor
        } else {
            initial_pan
        };
        preview.read_with(cx, |preview, _| assert_eq!(preview.pan, expected));
        // Release over the file toolbar, outside the image viewport.
        cx.simulate_mouse_up(
            point(anchor.x, viewport.top() - px(5.)),
            button,
            Modifiers::default(),
        );
        draw(cx);
        cx.simulate_mouse_move(anchor, None, Modifiers::default());
        draw(cx);
        preview.read_with(cx, |preview, _| {
            assert!(preview.drag.is_none());
            assert_eq!(preview.pan, expected);
        });
    }
    let saved = preview.read_with(cx, |preview, _| (preview.zoom, preview.pan));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.open_workspace_file(
                FileKey {
                    workspace: root.clone(),
                    relative: "second.png".into(),
                },
                true,
                window,
                cx,
            );
        });
    });
    draw(cx);
    app.read_with(cx, |app, cx| {
        let second = app.files.documents[&app.active_file.unwrap()]
            .image_preview
            .as_ref()
            .unwrap()
            .read(cx);
        assert_eq!((second.zoom, second.pan), (1., Point::default()));
    });
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.select_document(DocumentTab::File(first), window, cx);
            app.load_file(first, cx);
        });
    });
    draw(cx);
    preview.read_with(cx, |preview, _| {
        assert_eq!((preview.zoom, preview.pan), saved)
    });

    // Both wheel directions respect limits and remain recoverable through a double-click.
    for delta in [1., -1.] {
        for _ in 0..8 {
            cx.simulate_event(ScrollWheelEvent {
                position: anchor,
                delta: ScrollDelta::Lines(point(0., delta * 100.)),
                modifiers: Modifiers {
                    control: true,
                    ..Default::default()
                },
                ..Default::default()
            });
            draw(cx);
        }
        preview.read_with(cx, |preview, _| {
            assert_eq!(preview.zoom, if delta > 0. { MAX_ZOOM } else { MIN_ZOOM });
            let visible = preview.image_bounds().intersect(&preview.viewport);
            assert!(visible.size.width > px(0.) && visible.size.height > px(0.));
        });
    }
    cx.simulate_event(MouseDownEvent {
        position: anchor,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    cx.simulate_event(MouseUpEvent {
        position: anchor,
        button: MouseButton::Left,
        click_count: 2,
        ..Default::default()
    });
    draw(cx);
    preview.read_with(cx, |preview, _| {
        assert_eq!((preview.zoom, preview.pan), (1., Point::default()))
    });
}
