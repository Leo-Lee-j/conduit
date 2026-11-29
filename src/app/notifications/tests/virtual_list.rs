use super::*;
use crate::notifications::{Center, MAX_RECORDS, Presentation};
use gpui_kit::{ListOffset, ScrollDelta, ScrollWheelEvent, point};

fn history(cx: &mut TestAppContext) -> (Entity<ConduitApp>, &mut VisualTestContext, Vec<u64>) {
    let (app, cx) = fixture(cx, false);
    cx.simulate_resize(size(px(1100.), px(700.)));
    let ids = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.notifications.center = Center::default();
            let ids = (0..MAX_RECORDS)
                .map(|index| {
                    app.notifications
                        .center
                        .publish(
                            Notice::new(
                                Source::App,
                                Level::Info,
                                format!("History {index}"),
                                "A notification with variable height.\n".repeat(1 + index % 4),
                            )
                            .presentation(Presentation::History),
                            unix_now(),
                        )
                        .id
                })
                .collect();
            app.notifications.row_renders.set(0);
            app.toggle_notifications(window, cx);
            ids
        })
    });
    draw(cx);
    (app, cx, ids)
}

fn assert_bounded_rendering(app: &Entity<ConduitApp>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        let built = app.read(cx).notifications.row_renders.get();
        assert!(
            built > 0 && built < MAX_RECORDS / 2,
            "built {built} cards for a single viewport"
        );
    });
}

#[gpui_kit::test]
fn full_history_only_builds_visible_cards_and_scrolls_to_oldest(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, ids) = history(cx);
    assert_bounded_rendering(&app, cx);
    cx.update(|_, cx| {
        let notifications = &app.read(cx).notifications;
        assert_eq!(notifications.center.records().len(), MAX_RECORDS);
        assert_eq!(notifications.scroll.item_count(), MAX_RECORDS);
        println!(
            "notification first open: {} card builds for {MAX_RECORDS} records",
            notifications.row_renders.get()
        );
        notifications.row_renders.set(0);
    });
    assert!(
        cx.debug_bounds(format!("notification-record-{}", ids[MAX_RECORDS - 1]).leak())
            .is_some()
    );
    assert!(
        cx.debug_bounds(format!("notification-record-{}", ids[0]).leak())
            .is_none()
    );
    let viewport = cx.debug_bounds("notification-list").unwrap();
    cx.simulate_mouse_move(viewport.center(), None, Modifiers::default());
    cx.simulate_event(ScrollWheelEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-350.))),
        ..Default::default()
    });
    draw(cx);
    assert_bounded_rendering(&app, cx);
    cx.update(|_, cx| {
        let notifications = &app.read(cx).notifications;
        let top = notifications.scroll.logical_scroll_top();
        assert!(top.item_ix > 0 || top.offset_in_item > px(0.));
    });
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.notifications.row_renders.set(0);
            app.notifications.scroll.scroll_to_end();
            app.refresh_notifications(cx);
        });
    });
    draw(cx);
    assert_bounded_rendering(&app, cx);
    let oldest = cx
        .debug_bounds(format!("notification-record-{}", ids[0]).leak())
        .unwrap();
    assert!(oldest.top() < viewport.bottom() && oldest.bottom() > viewport.top());
    cx.update(|_, cx| app.read(cx).notifications.row_renders.set(0));
    cx.simulate_resize(size(px(800.), px(600.)));
    draw(cx);
    assert_bounded_rendering(&app, cx);
    let anchor = cx.update(|_, cx| {
        let notifications = &app.read(cx).notifications;
        notifications.rows[notifications.scroll.logical_scroll_top().item_ix]
    });
    let row = cx
        .debug_bounds(format!("notification-record-{anchor}").leak())
        .unwrap();
    let viewport = cx.debug_bounds("notification-list").unwrap();
    assert!(row.size.width <= viewport.size.width);
    assert!(row.top() < viewport.bottom() && row.bottom() > viewport.top());
}

#[gpui_kit::test]
fn history_filter_read_and_clear_update_virtual_rows(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, ids) = history(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.notifications.scroll.scroll_to(ListOffset {
                item_ix: 50,
                offset_in_item: px(5.),
            });
            app.refresh_notifications(cx);
        });
    });
    draw(cx);
    click(cx, "notifications-unread");
    cx.update(|_, cx| {
        let top = app.read(cx).notifications.scroll.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (0, px(0.)));
    });
    let newest = ids[MAX_RECORDS - 1];
    click(cx, &format!("notification-read-{newest}"));
    cx.update(|_, cx| {
        let notifications = &app.read(cx).notifications;
        assert_eq!(notifications.scroll.item_count(), MAX_RECORDS - 1);
        assert!(!notifications.rows.contains(&newest));
        assert!(notifications.center.get(newest).unwrap().read_at.is_some());
    });
    assert!(
        cx.debug_bounds(format!("notification-record-{newest}").leak())
            .is_none()
    );
    click(cx, "notifications-read-all");
    cx.update(|_, cx| {
        let notifications = &app.read(cx).notifications;
        assert_eq!(notifications.scroll.item_count(), 0);
        assert_eq!(notifications.center.unread(), 0);
    });
    click(cx, "notifications-all");
    cx.update(|_, cx| {
        assert_eq!(app.read(cx).notifications.scroll.item_count(), MAX_RECORDS);
    });
    click(cx, "notifications-clear-read");
    cx.update(|_, cx| {
        let notifications = &app.read(cx).notifications;
        assert_eq!(notifications.scroll.item_count(), 0);
        assert!(notifications.center.records().is_empty());
    });
    let id = cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.notify_user(
                Notice::new(Source::App, Level::Info, "New after clear", "Visible again")
                    .presentation(Presentation::History),
                cx,
            )
        })
    });
    draw(cx);
    assert!(
        cx.debug_bounds(format!("notification-record-{id}").leak())
            .is_some()
    );
}

#[gpui_kit::test]
fn history_updates_preserve_reading_anchor_and_top_shows_new_arrivals(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = history(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.notifications.scroll.scroll_to(ListOffset {
                item_ix: 80,
                offset_in_item: px(7.),
            });
            app.refresh_notifications(cx);
        })
    });
    draw(cx);
    let (anchor, offset) = cx.update(|_, cx| {
        let notifications = &app.read(cx).notifications;
        let top = notifications.scroll.logical_scroll_top();
        (notifications.rows[top.item_ix], top.offset_in_item)
    });
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.notify_user(
                Notice::new(Source::App, Level::Info, "Arrival", "While reading history")
                    .presentation(Presentation::History),
                cx,
            );
        })
    });
    draw(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let top = app.notifications.scroll.logical_scroll_top();
            assert_eq!(app.notifications.rows[top.item_ix], anchor);
            assert_eq!(top.offset_in_item, offset);
            let read = app.notifications.rows[0];
            app.notifications.center.mark_read(read, unix_now());
            app.notifications.center.clear_read();
            app.refresh_notifications(cx);
        })
    });
    draw(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let top = app.notifications.scroll.logical_scroll_top();
            assert_eq!(app.notifications.rows[top.item_ix], anchor);
            assert_eq!(top.offset_in_item, offset);
            app.notifications.scroll.scroll_to(ListOffset::default());
            app.refresh_notifications(cx);
        })
    });
    draw(cx);
    let newest = cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.notify_user(
                Notice::new(Source::App, Level::Info, "Latest", "At the top")
                    .presentation(Presentation::History),
                cx,
            )
        })
    });
    draw(cx);
    cx.update(|_, cx| {
        let notifications = &app.read(cx).notifications;
        let top = notifications.scroll.logical_scroll_top();
        assert_eq!((top.item_ix, top.offset_in_item), (0, px(0.)));
        assert_eq!(notifications.rows[0], newest);
    });
    assert!(
        cx.debug_bounds(format!("notification-record-{newest}").leak())
            .is_some()
    );
}
