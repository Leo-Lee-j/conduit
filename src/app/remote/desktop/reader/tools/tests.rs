use super::*;
use std::prelude::v1::test;

fn page(state: &str, output: &str) -> Value {
    json!({"transcript_state":"ready","next_cursor":null,"items":[
        {"id":"u","kind":"user","text_preview":"work"},
        {"id":"t","kind":"tool","text_preview":"Bash","tool":{
            "version":1,"state":state,"approval":"allowed",
            "input":{"text":"cargo test","truncated":false},
            "output":{"text":output,"truncated":false}}}]})
}

#[test]
fn expanded_tool_keeps_refresh_results_and_drops_removed_identities() {
    let mut history = History::default();
    history.apply(page("running", ""), None).unwrap();
    history.toggle_tool("u");
    assert!(history.expanded_tools.is_empty());
    history.toggle_tool("t");
    history.apply(page("failed", "test failure"), None).unwrap();
    assert!(history.expanded_tools.contains("t"));
    assert_eq!(history.items[1]["tool"]["state"], "failed");
    assert_eq!(history.items[1]["tool"]["output"]["text"], "test failure");
    history.toggle_tool("t");
    assert!(history.expanded_tools.is_empty());
    history.toggle_tool("t");
    let mut replacement = page("completed", "done");
    replacement["items"][1]["id"] = json!("another-tool");
    history.apply(replacement, None).unwrap();
    assert!(history.expanded_tools.is_empty());
}

#[test]
fn legacy_and_future_tool_payloads_do_not_break_history_or_enable_details() {
    let mut history = History::default();
    let mut legacy = page("running", "");
    legacy["items"][1].as_object_mut().unwrap().remove("tool");
    history.apply(legacy, None).unwrap();
    assert!(!has_details(&history.items[1]));
    history.toggle_tool("t");
    assert!(history.expanded_tools.is_empty());
    let mut future = page("running", "new schema");
    future["items"][1]["tool"]["version"] = json!(2);
    history.apply(future, None).unwrap();
    assert!(!has_details(&history.items[1]));
    let mut withheld = page("completed", "must stay hidden");
    withheld["items"][1]["tool"]["details_withheld"] = json!(true);
    history.apply(withheld, None).unwrap();
    assert!(!has_details(&history.items[1]));
}

#[test]
fn repeated_tail_refresh_caps_tool_history_and_prunes_expansion_state() {
    let mut history = History::default();
    history.apply(page("completed", "done"), None).unwrap();
    history.toggle_tool("t");
    let mut tail = page("completed", "done");
    let items = tail["items"].as_array_mut().unwrap();
    for n in 0..MAX_HISTORY_ITEMS {
        items.push(json!({"id":format!("new-{n}"),"kind":"assistant","text_preview":"reply"}));
    }
    history.apply(tail, None).unwrap();
    assert_eq!(history.items.len(), MAX_HISTORY_ITEMS);
    assert!(history.expanded_tools.is_empty());
    assert_eq!(history.items[0]["id"], "new-0");
}

#[test]
fn approval_and_execution_labels_remain_independent() {
    let _locale = crate::test_support::chinese();
    let value = page("failed", "failure");
    let tool = &value["items"][1]["tool"];
    assert_eq!(status_label(tool), ToolStatus::Failed.label());
    assert!(
        approval_label(tool)
            .unwrap()
            .contains(ApprovalStatus::Allowed.label())
    );
    assert_eq!(status_label(&json!({})), text("tool_unknown"));
}

#[cfg(feature = "ui-tests")]
#[gpui_kit::test]
fn native_tool_card_expands_refreshes_and_collapses_without_changing_drafts(
    cx: &mut gpui_kit::TestAppContext,
) {
    use gpui_kit::{Modifiers, MouseButton, size};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-tool-card");
    cx.simulate_resize(size(px(1200.), px(900.)));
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
                        id: HostId("tool-host".into()),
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
            reader.history.apply(page("running", ""), None).unwrap();
            reader
                .input
                .update(cx, |input, cx| input.set_value("remote draft", window, cx));
        });
        let content = reader.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let content = content.clone();
            dialog
                .title("Tool fixture")
                .w(px(900.))
                .content(move |body, _, _| body.child(content.clone()))
        });
        reader
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("remote-tool-detail-t-input").is_none());
    let click = |cx: &mut gpui_kit::VisualTestContext| {
        let point = cx
            .debug_bounds("remote-tool-toggle-t")
            .expect("tool toggle is visible")
            .center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    };
    click(cx);
    assert!(cx.debug_bounds("remote-tool-detail-t-input").is_some());
    cx.update(|_, cx| {
        reader.update(cx, |reader, cx| {
            reader
                .history
                .apply(page("failed", "test failure"), None)
                .unwrap();
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("remote-tool-detail-t-output").is_some());
    click(cx);
    assert!(cx.debug_bounds("remote-tool-detail-t-input").is_none());
    cx.update(|_, cx| {
        assert_eq!(
            reader.read(cx).input.read(cx).value().as_str(),
            "remote draft"
        );
        assert_eq!(app.read(cx).input.read(cx).value().as_str(), "local draft");
        assert_eq!(app.read(cx).selected_session, Some(1));
        assert_eq!(
            reader.read(cx).history.items[1]["tool"]["output"]["text"],
            "test failure"
        );
    });
}
