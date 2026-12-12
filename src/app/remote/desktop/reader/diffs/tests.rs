use super::*;
use crate::remote::diff::{File, Line};
use std::prelude::v1::test;

fn page(revision: &str) -> Value {
    json!({"transcript_state":"ready","next_cursor":null,"items":[{
        "id":"t","kind":"tool","text_preview":"Edit","tool":{"version":1,"state":"failed",
        "diff":{"version":1,"state":"available","revision":revision}}}]})
}

fn preview(sequence: u64) -> Preview {
    Preview {
        message: "t".into(),
        revision: "a".repeat(64),
        sequence,
        result: None,
        selected: 0,
    }
}

fn snapshot() -> Snapshot {
    Snapshot {
        version: 1,
        host_epoch: "epoch".into(),
        session_id: "42".into(),
        message_id: "t".into(),
        revision: "a".repeat(64),
        truncated: false,
        files: vec![
            File {
                path: "remote/a.rs".into(),
                added: 1,
                removed: 1,
                truncated: false,
                lines: vec![
                    Line {
                        kind: Kind::Remove,
                        text: "old".into(),
                    },
                    Line {
                        kind: Kind::Add,
                        text: "new".into(),
                    },
                ],
            },
            File {
                path: "remote/b.rs".into(),
                added: 1,
                removed: 0,
                truncated: true,
                lines: vec![Line {
                    kind: Kind::Add,
                    text: "second".into(),
                }],
            },
        ],
    }
}

#[test]
fn history_discards_diffs_when_version_changes_or_payload_becomes_private_or_unknown() {
    for mutation in 0..4 {
        let mut history = History::default();
        history.apply(page(&"a".repeat(64)), None).unwrap();
        history.diff = Some(preview(1));
        history.apply(page(&"a".repeat(64)), None).unwrap();
        assert!(history.diff.is_some());
        let mut changed = page(&"a".repeat(64));
        match mutation {
            0 => changed["items"][0]["tool"]["diff"]["revision"] = json!("b".repeat(64)),
            1 => changed["items"][0]["tool"]["details_withheld"] = json!(true),
            2 => changed["items"][0]["tool"]["diff"]["version"] = json!(2),
            _ => changed["items"] = json!([]),
        }
        history.apply(changed, None).unwrap();
        assert!(history.diff.is_none());
    }
    assert!(revision(&json!({"kind":"tool","tool":{"version":1}})).is_none());
}

#[cfg(feature = "ui-tests")]
#[gpui_kit::test]
fn diff_file_switch_close_and_stale_responses_preserve_both_drafts(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::{Modifiers, MouseButton, size};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-diff-ui");
    cx.simulate_resize(size(px(1200.), px(1000.)));
    let reader = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.input
                .update(cx, |input, cx| input.set_value("local draft", window, cx));
        });
        let reader = cx.new(|cx| {
            RemoteReader::new(
                SavedHost {
                    profile: HostProfile {
                        id: HostId("diff-host".into()),
                        name: "Work".into(),
                        origin: "http://127.0.0.1:1".into(),
                        transport: Transport::Manual,
                        credential_id: "fixture".into(),
                    },
                    protected_token: "fixture".into(),
                },
                "42".into(),
                window,
                cx,
            )
        });
        reader.update(cx, |reader, cx| {
            reader._request = Task::ready(());
            reader._timer = Task::ready(());
            reader.busy = true;
            reader.epoch = Some("epoch".into());
            reader.history.apply(page(&"a".repeat(64)), None).unwrap();
            reader.history.diff = Some(preview(1));
            reader.finish_diff(1, reader.generation, "epoch", Ok(snapshot()));
            reader
                .input
                .update(cx, |input, cx| input.set_value("remote draft", window, cx));
        });
        let content = reader.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let content = content.clone();
            dialog
                .title("Diff fixture")
                .w(px(900.))
                .content(move |body, _, _| body.child(content.clone()))
        });
        reader
    });
    let draw = |cx: &mut gpui_kit::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    };
    draw(cx);
    assert!(cx.debug_bounds("remote-diff-body-t-0").is_some());
    for selector in ["remote-diff-file-t-1", "remote-diff-toggle-t"] {
        let point = cx
            .debug_bounds(selector)
            .expect("diff control visible")
            .center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        draw(cx);
        if selector == "remote-diff-file-t-1" {
            assert!(cx.debug_bounds("remote-diff-body-t-1").is_some());
        }
    }
    assert!(cx.debug_bounds("remote-diff-body-t-1").is_none());
    cx.update(|_, cx| {
        reader.update(cx, |reader, cx| {
            reader.finish_diff(1, reader.generation, "epoch", Ok(snapshot()));
            assert!(
                reader.history.diff.is_none(),
                "closed panel cannot reopen from a reply"
            );
            reader.history.diff = Some(preview(2));
            reader.finish_diff(1, reader.generation, "epoch", Ok(snapshot()));
            assert!(
                reader.history.diff.as_ref().unwrap().result.is_none(),
                "old request cannot replace retry"
            );
            reader.finish_diff(
                2,
                reader.generation.wrapping_add(1),
                "epoch",
                Ok(snapshot()),
            );
            assert!(
                reader
                    .history
                    .diff
                    .as_ref()
                    .unwrap()
                    .result
                    .as_ref()
                    .unwrap()
                    .is_err()
            );
            reader.history.diff = Some(preview(3));
            reader.finish_diff(3, reader.generation, "other-epoch", Ok(snapshot()));
            assert!(reader.history.diff.is_none());
            reader.history.diff = Some(preview(4));
            reader.suspend(cx);
            reader.finish_diff(4, reader.generation, "epoch", Ok(snapshot()));
            assert!(reader.history.diff.is_none());
            assert_eq!(reader.input.read(cx).value().as_str(), "remote draft");
        });
        assert_eq!(app.read(cx).input.read(cx).value().as_str(), "local draft");
        assert_eq!(app.read(cx).selected_session, Some(1));
    });
}
