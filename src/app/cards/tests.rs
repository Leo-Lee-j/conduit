use super::NavFeedback;
use conduit::plugins::{builtins, ids::ViewId};
use gpui_kit::{
    ClipboardItem, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px, size,
};

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing control: {selector}"))
        .center();
    cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
    draw(cx);
}

fn item(key: &str, kind: &str, text: &str) -> crate::domain::ChatItem {
    serde_json::from_value(serde_json::json!({ "key": key, "kind": kind, "text": text })).unwrap()
}

#[gpui_kit::test]
fn reply_card_dedupes_links_session_and_deletes(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _root) = crate::app::queue::tests::fixture(cx, "knowledge-cards");
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.update(|window, cx| {
        cx.set_reduce_motion(true);
        app.update(cx, |app, cx| {
            app.startup = None;
            app.session_mut(1).unwrap().title = "所有权".into();
            app.session_mut(1).unwrap().messages = vec![
                item("u1", "User", "什么是所有权？"),
                item("a1", "Assistant", "每个值都有\n唯一的  所有者。"),
            ];
            app.sync_chat_rows();
            let _ = window;
            cx.notify();
        });
    });
    draw(cx);

    click(cx, "reply-card-button-1");
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.store.cards.len(), 1);
        let card = &app.store.cards.cards[0];
        assert_eq!(card.format, crate::cards::Format::Markdown);
        assert_eq!(card.body, "每个值都有\n唯一的  所有者。");
        let session = card.session.as_ref().expect("local session is linked");
        assert_eq!((session.id, session.title.as_str()), (1, "所有权"));
        assert_eq!(
            app.copied_action.as_deref(),
            Some("reply-card-1-a1"),
            "button shows the added state"
        );
    });

    // Same normalized body: no second card, duplicate feedback instead.
    click(cx, "reply-card-button-1");
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.store.cards.len(), 1);
        assert_eq!(app.copied_action.as_deref(), Some("reply-card-dup-1-a1"));
        assert_eq!(
            app.cards.feedback.map(|(f, _, _)| f),
            Some(NavFeedback::Duplicate)
        );
    });

    // The duplicate hint reveals the existing card from inside an app update.
    cx.update(|window, cx| app.update(cx, |app, cx| app.reveal_card(1, window, cx)));
    draw(cx);
    assert!(cx.debug_bounds("card-1").is_some());

    // Tapping a tile flips it into the inspect view (no flip with reduced motion).
    click(cx, "card-1");
    assert!(cx.debug_bounds("card-inspect").is_some());

    // Leave the session, then jump back from the card.
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.switch(1, Some(2), window, cx);
            app.open_navigation(&ViewId::new(builtins::CARDS).unwrap(), cx);
        })
    });
    draw(cx);
    assert_eq!(cx.update(|_, cx| app.read(cx).selected_session), Some(2));
    click(cx, "card-session-1");
    assert_eq!(cx.update(|_, cx| app.read(cx).selected_session), Some(1));

    // A session that no longer matches its identity is not opened.
    cx.update(|_, cx| {
        app.update(cx, |app, _| {
            app.store.cards.cards[0]
                .session
                .as_mut()
                .unwrap()
                .created_at += 1;
        })
    });
    cx.update(|_, cx| {
        let app = app.read(cx);
        let session = app.store.cards.cards[0].session.as_ref().unwrap();
        assert!(!app.card_session_available(session));
    });

    // Star, then delete (reduced motion removes immediately) and undo.
    click(cx, "card-star-1");
    assert!(cx.update(|_, cx| app.read(cx).store.cards.cards[0].starred));
    click(cx, "card-delete-1");
    assert!(cx.update(|_, cx| app.read(cx).store.cards.cards.is_empty()));
    assert!(cx.debug_bounds("card-inspect").is_none());
    assert!(cx.debug_bounds("cards-empty").is_some());
    let card = cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.store.cards.add(
                crate::cards::Draft {
                    body: "临时".into(),
                    format: crate::cards::Format::Plain,
                    session: None,
                },
                1,
            );
            let removed = app.remove_card(2, cx).unwrap();
            app.restore_card(removed.0, removed.1.clone(), cx);
            removed.1
        })
    });
    assert_eq!(card.id, 2, "ids are not reused after deletion");
    draw(cx);
    assert!(cx.debug_bounds("card-2").is_some());
}

fn select_reply(cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds("assistant-message-1").expect("reply");
    let start = bounds.origin + point(px(1.), px(8.));
    let end = bounds.origin + point(px(140.), px(8.));
    cx.simulate_mouse_move(start, None, Modifiers::default());
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    draw(cx);
    cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    draw(cx);
}

#[gpui_kit::test]
fn selection_capsule_copies_adds_and_flies_to_the_rail(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _root) = crate::app::queue::tests::fixture(cx, "knowledge-card-selection");
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.session_mut(1).unwrap().messages = vec![
                item("u1", "User", "q"),
                item(
                    "a1",
                    "Assistant",
                    "Borrowing lets code use a value without owning it.",
                ),
            ];
            app.sync_chat_rows();
            cx.notify();
        });
    });
    draw(cx);

    select_reply(cx);
    let selected = cx.update(gpui_kit::base::TextSelection::selected_text);
    assert!(!selected.trim().is_empty(), "drag selected reply text");
    assert!(cx.debug_bounds("chat-selection-menu").is_some());

    click(cx, "chat-selection-card");
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.store.cards.len(), 1);
        let card = &app.store.cards.cards[0];
        assert_eq!(card.format, crate::cards::Format::Plain);
        assert_eq!(card.body, selected.trim());
        assert_eq!(card.session.as_ref().map(|s| s.id), Some(1));
        assert!(app.cards.flight.is_some(), "a mini card flies to the rail");
        assert!(matches!(
            app.cards.feedback,
            Some((NavFeedback::Added, _, true))
        ));
    });
    assert!(cx.debug_bounds("chat-selection-menu").is_none());
    assert!(cx.debug_bounds("card-flight").is_some());
    assert!(
        cx.update(gpui_kit::base::TextSelection::selected_text)
            .is_empty()
    );

    // Right-click on a selection offers the same capsule; copy writes the text.
    select_reply(cx);
    cx.update(|_, cx| app.update(cx, |app, cx| app.close_selection_menu(cx)));
    draw(cx);
    let at = cx.debug_bounds("assistant-message-1").unwrap().origin + point(px(60.), px(8.));
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("chat-selection-menu").is_some());
    cx.update(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("SENTINEL".into())));
    click(cx, "chat-selection-copy");
    let copied = cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(selected.as_str()));

    // Escape dismisses the capsule.
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("chat-selection-menu").is_none());
}

#[gpui_kit::test]
fn long_card_inspects_inside_the_panel_and_tiles_shine_on_hover(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _root) = crate::app::queue::tests::fixture(cx, "knowledge-card-inspect");
    cx.simulate_resize(size(px(1400.), px(900.)));
    let wide = format!(
        "## 很长的回复

{}

```rust
let x = \"{}\";
```

| a | b | c |
| --- | --- | --- |
| {} | {} | {} |",
        "段落内容。".repeat(200),
        "x".repeat(600),
        "宽".repeat(80),
        "表".repeat(80),
        "格".repeat(80),
    );
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.store.cards.add(
                crate::cards::Draft {
                    body: wide,
                    format: crate::cards::Format::Markdown,
                    session: None,
                },
                1,
            );
            app.open_navigation(&ViewId::new(builtins::CARDS).unwrap(), cx);
        })
    });
    draw(cx);
    let panel = cx.debug_bounds("cards-panel").expect("cards panel");

    // Entering a tile plays a one-shot shine.
    let tile = cx.debug_bounds("card-1").unwrap();
    cx.simulate_mouse_move(tile.center(), None, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("card-shine-1").is_some());

    // Clicking a tile grows a light face from tile size (no flip), and
    // neither it nor the full card widens past the panel.
    click(cx, "card-1");
    assert!(cx.debug_bounds("card-inspect").is_some());
    assert!(
        cx.debug_bounds("card-flip").is_none(),
        "clicks expand, not flip"
    );
    let grow = cx.debug_bounds("card-expand").expect("expand face first");
    assert!(grow.right() <= panel.right() && grow.bottom() <= panel.bottom());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    draw(cx);
    let card = cx
        .debug_bounds("card-inspected-1")
        .expect("full card after flip");
    assert!(
        card.right() <= panel.right() + px(0.5)
            && card.origin.x >= panel.origin.x
            && card.bottom() <= panel.bottom() + px(0.5),
        "card {card:?} overflows panel {panel:?}"
    );
}

fn plain(body: &str) -> crate::cards::Draft {
    crate::cards::Draft {
        body: body.into(),
        format: crate::cards::Format::Plain,
        session: None,
    }
}

fn shown(cx: &mut VisualTestContext) -> Option<u64> {
    (1..=20).find(|id| {
        cx.debug_bounds(format!("card-inspected-{id}").leak())
            .is_some()
    })
}

#[gpui_kit::test]
fn random_draw_shuffles_expands_and_navigates_by_keyboard(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _root) = crate::app::queue::tests::fixture(cx, "knowledge-card-draw");
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            for body in ["甲", "乙", "丙"] {
                app.store.cards.add(plain(body), 1);
            }
            app.open_navigation(&ViewId::new(builtins::CARDS).unwrap(), cx);
        })
    });
    draw(cx);
    let pane = cx.debug_bounds("cards-panel").unwrap();

    click(cx, "cards-draw");
    assert!(
        cx.debug_bounds("card-shuffle").is_some(),
        "backs shuffle first"
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(470));
    draw(cx);
    // After shuffling, the drawn card grows exactly like a clicked tile.
    assert!(cx.debug_bounds("card-expand").is_some(), "then it expands");
    assert!(cx.debug_bounds("card-flip").is_none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(400));
    draw(cx);
    let first = shown(cx).expect("a drawn card is shown");
    let full = cx
        .debug_bounds(format!("card-inspected-{first}").leak())
        .unwrap();
    // No action row below a drawn card: it fills the pane like a clicked one.
    assert!(
        full.bottom() > pane.bottom() - px(40.),
        "card fills the pane"
    );

    // Space deals another card, never the same one twice in a row.
    cx.simulate_keystrokes("space");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(900));
    draw(cx);
    let second = shown(cx).expect("next draw");
    assert_ne!(second, first, "a draw avoids the current card");

    // Arrow keys browse the deck order (with a flip); Escape returns to the grid.
    let before = second;
    cx.simulate_keystrokes(if before == 1 { "left" } else { "right" });
    draw(cx);
    assert!(cx.debug_bounds("card-flip").is_some(), "browsing flips");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(900));
    draw(cx);
    let moved = shown(cx).expect("neighbor shown");
    assert_ne!(moved, before);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("card-inspect").is_none());
    assert!(cx.debug_bounds("cards-list").is_some());
}

#[gpui_kit::test]
fn tenth_card_celebrates_once(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _root) = crate::app::queue::tests::fixture(cx, "knowledge-card-milestone");
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.update(|_, cx| app.update(cx, |app, _| app.startup = None));
    draw(cx);
    let add = |cx: &mut VisualTestContext, body: String| {
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.add_card(plain(&body), None, window, cx);
            })
        });
        draw(cx);
    };
    for index in 0..9 {
        add(cx, format!("第 {index} 张"));
    }
    assert!(cx.update(|_, cx| app.read(cx).cards.milestone.is_none()));
    add(cx, "第十张".into());
    assert!(cx.update(|_, cx| app.read(cx).cards.milestone.is_some_and(|(m, ..)| m == 10)));
    assert!(cx.debug_bounds("card-confetti").is_some());
    assert_eq!(cx.update(|_, cx| app.read(cx).store.cards.celebrated), 10);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(900));
    draw(cx);
    assert!(cx.update(|_, cx| app.read(cx).cards.milestone.is_none()));
    assert!(cx.debug_bounds("card-confetti").is_none());
}
