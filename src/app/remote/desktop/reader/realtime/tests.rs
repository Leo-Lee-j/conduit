use super::*;
use std::prelude::v1::test;

fn item(id: &str, text: &str) -> Value {
    json!({"id":id,"kind":"assistant","text_preview":text,"session_id":"42"})
}

#[test]
fn newer_stream_text_survives_slow_snapshots_but_later_snapshots_are_authoritative() {
    let mut history = History::default();
    let mut tail = LiveTail::default();
    let started = tail.sequence;
    let newest = item("reply", "new streamed text");
    tail.push("epoch1".into(), "run1".into(), newest.clone());
    history.apply(json!({"items":[item("reply", "old text")],"next_cursor":null,"transcript_state":"ready"}), None).unwrap();
    tail.reconcile(&mut history, "epoch1", Some("run1"), started, true);
    assert_eq!(history.items, vec![newest]);
    let started = tail.sequence;
    history.apply(json!({"items":[item("reply", "final corrected text")],"next_cursor":null,"transcript_state":"ready"}), None).unwrap();
    tail.reconcile(&mut history, "epoch1", Some("run1"), started, true);
    assert_eq!(history.items[0]["text_preview"], "final corrected text");
    assert!(tail.updates.is_empty());
}

#[test]
fn truncated_live_prefix_does_not_shorten_a_full_reply() {
    let mut history = History::default();
    let mut full = item("reply", "part");
    full["item"] = json!({"key":"reply", "kind":"Assistant", "text":"part one and two"});
    history.items.push(full.clone());
    let mut prefix = item("reply", "part one");
    prefix["content_truncated"] = json!(true);
    history.upsert_live(prefix);
    assert_eq!(history.items, vec![full]);
    assert_eq!(history.revision, 0);
    history.upsert_live(item("reply", "corrected"));
    assert_eq!(history.items[0]["text_preview"], "corrected");
    assert_eq!(history.revision, 1);
}

#[test]
fn live_tail_is_bounded_and_does_not_cross_epoch_or_run_or_overwrite_a_user_message() {
    let mut tail = LiveTail::default();
    let mut history = History::default();
    for id in 0..100 {
        tail.push(
            "epoch1".into(),
            "run1".into(),
            item(&id.to_string(), "text"),
        );
    }
    assert_eq!(tail.updates.len(), 64);
    tail.reconcile(&mut history, "epoch2", Some("run1"), 0, false);
    tail.reconcile(&mut history, "epoch1", Some("run2"), 0, false);
    assert!(history.items.is_empty());
    tail.reconcile(&mut history, "epoch1", Some("run1"), 0, false);
    assert_eq!(history.items.len(), 64);
    history
        .items
        .push(json!({"id":"user", "kind":"user", "text_preview":"question"}));
    history.upsert_live(item("user", "wrong"));
    assert_eq!(history.items.last().unwrap()["text_preview"], "question");
}

#[cfg(feature = "ui-tests")]
#[gpui_kit::test]
fn stream_epoch_disconnect_and_close_invalidate_controls_without_losing_draft(
    cx: &mut gpui_kit::TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (_, cx, _) = crate::app::queue::tests::fixture(cx, "remote-sse-state");
    cx.update(|window, cx| {
        let saved = SavedHost {
            profile: HostProfile {
                id: HostId("work".into()),
                name: "Work".into(),
                origin: "http://127.0.0.1:1".into(),
                transport: Transport::Manual,
                credential_id: "fixture".into(),
            },
            protected_token: "fixture".into(),
        };
        let reader = cx.new(|cx| RemoteReader::new(saved, "42".into(), window, cx));
        reader.update(cx, |reader, cx| {
            reader._request = Task::ready(());
            reader._timer = Task::ready(());
            reader.busy = false;
            reader
                .input
                .update(cx, |input, cx| input.set_value("keep draft", window, cx));
            reader.epoch = Some("epoch1".into());
            reader.session = Some(json!({"run_id":"run1"}));
            reader.fresh = None;
            reader.accept_event(
                Event::Live {
                    epoch: "epoch1".into(),
                    run: "run1".into(),
                    item: item("reply", "live"),
                },
                cx,
            );
            assert_eq!(reader.history.items.len(), 1);
            assert!(
                reader.fresh.is_none(),
                "stream text cannot authorize writes"
            );
            reader.accept_event(
                Event::Live {
                    epoch: "epoch1".into(),
                    run: "run2".into(),
                    item: item("next", "other run"),
                },
                cx,
            );
            assert_eq!(reader.history.items.len(), 1);
            let generation = reader.generation;
            reader.accept_event(
                Event::Refresh {
                    epoch: "epoch2".into(),
                    revision: "1".into(),
                },
                cx,
            );
            assert!(reader.history.items.is_empty());
            assert!(reader.session.is_none());
            assert!(reader.generation > generation);
            reader.accept_event(
                Event::Live {
                    epoch: "epoch1".into(),
                    run: "run1".into(),
                    item: item("reply", "late"),
                },
                cx,
            );
            assert!(reader.history.items.is_empty());
            reader.events_failed(reader.realtime.generation, cx);
            assert!(!reader.realtime.connected);
            assert!(reader.realtime.retry_at > Instant::now());
            assert!(reader.realtime.refresh_requested);
            reader.suspend(cx);
            assert!(!reader.open);
            assert!(!reader.realtime.active);
            assert!(reader.fresh.is_none());
            let generation = reader.generation;
            reader.events_failed(reader.realtime.generation.wrapping_sub(1), cx);
            assert_eq!(reader.generation, generation);
            assert_eq!(reader.input.read(cx).value().as_str(), "keep draft");
        });
    });
}
