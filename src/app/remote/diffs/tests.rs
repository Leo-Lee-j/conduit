use super::*;
use std::prelude::v1::test;

fn edit(title: &str, input: Value, detail: Value) -> ChatItem {
    serde_json::from_value(json!({"key":"tool-1","kind":"Tool","text":title,
        "input":input.to_string(),"detail":detail.to_string(),"status":"failed"}))
    .unwrap()
}

fn target(item: &ChatItem) -> Target {
    Target {
        session: 42,
        message: item.key.clone(),
        revision: revision(item),
        epoch: "host-epoch".into(),
    }
}

#[test]
fn recorded_diffs_cover_claude_codex_and_opencode_without_claiming_applied_changes() {
    let _locale = crate::test_support::chinese();
    let items = [
        edit(
            "Edit",
            json!({"file_path":"C:/remote/文件.rs","old_string":"before","new_string":"after"}),
            Value::Null,
        ),
        edit(
            "fileChange",
            json!([{"path":"../remote.rs","kind":"update","diff":"@@ -40 +40 @@\n-before\n+after\n"}]),
            Value::Null,
        ),
        edit(
            "Edit file",
            Value::Null,
            json!({"acpKind":"edit","content":[{"type":"diff","path":"remote.rs","oldText":"before","newText":"after"}]}),
        ),
    ];
    for item in items {
        let request = target(&item);
        let result = project(&item, &request);
        assert!(result.valid("host-epoch", "42", "tool-1", &request.revision));
        assert_eq!(result.files.len(), 1);
        assert_eq!((result.files[0].added, result.files[0].removed), (1, 1));
        assert!(
            result.files[0]
                .lines
                .iter()
                .any(|line| line.kind == Kind::Add && line.text == "after")
        );
        assert!(
            result.files[0]
                .lines
                .iter()
                .any(|line| line.kind == Kind::Remove && line.text == "before")
        );
        assert!(
            result.files[0]
                .lines
                .iter()
                .filter(|line| line.kind == Kind::Hunk)
                .all(|line| line.text.is_empty())
        );
        assert!(!serde_json::to_string(&result).unwrap().contains("applied"));
    }
    let unknown = edit("apply_patch", json!("*** Begin Patch"), Value::Null);
    assert!(project(&unknown, &target(&unknown)).files.is_empty());
    let extreme = edit(
        "fileChange",
        json!([{"path":"file","kind":"update",
        "diff":format!("@@ -{} +{} @@\n-before\n+after\n", usize::MAX, usize::MAX)}]),
        Value::Null,
    );
    assert_eq!(project(&extreme, &target(&extreme)).files[0].added, 1);
}

#[test]
fn raw_revision_detects_changes_beyond_preview_and_secret_records_have_no_descriptor() {
    let mut item = edit(
        "Write",
        json!({"file_path":"file","content":"a".repeat(16000)}),
        Value::Null,
    );
    let before = revision(&item);
    item.input.push(' ');
    assert_ne!(before, revision(&item));
    let changed = revision(&item);
    item.status = crate::message_status::ToolStatus::Completed;
    assert_ne!(changed, revision(&item));
    let mut value = serde_json::to_value(&item).unwrap();
    value["approval"] = json!({"request":"secret-request","status":"已回答","questions":[{
        "id":"q","header":"","question":"","options":[],"multiple":false,"secret":true,"selected":[],"answers":["private"]}]});
    let secret: ChatItem = serde_json::from_value(value).unwrap();
    assert!(descriptor(&secret).is_null());
    item.input = "中".repeat(diff::MAX_INPUT_BYTES);
    assert_eq!(descriptor(&item)["state"], "too_large");
    assert!(descriptor(&item)["revision"].is_null());
}

#[test]
fn diff_limits_account_for_escapes_unicode_long_lines_and_file_headers() {
    let _locale = crate::test_support::chinese();
    let content = "中\t\u{0001}".repeat(22000);
    let item = edit(
        "Write",
        json!({"file_path":"file","content":content}),
        Value::Null,
    );
    let request = target(&item);
    let result = project(&item, &request);
    assert!(result.valid("host-epoch", "42", "tool-1", &request.revision));
    assert!(result.files[0].truncated);
    let item = edit(
        "Write",
        json!({"file_path":"x\n+injected","content":"safe"}),
        Value::Null,
    );
    let result = project(&item, &target(&item));
    assert!(result.files[0].lines.is_empty());
    assert!(result.files[0].truncated);
    let item = edit(
        "fileChange",
        json!(
            (0..20)
                .map(
                    |n| json!({"path":format!("file-{n}"),"kind":"add","content":"+\n".repeat(600)})
                )
                .collect::<Vec<_>>()
        ),
        Value::Null,
    );
    let result = project(&item, &target(&item));
    assert_eq!(result.files.len(), diff::MAX_FILES);
    assert!(result.truncated);
    assert!(
        result
            .files
            .iter()
            .all(|file| file.truncated && file.lines.len() <= diff::MAX_LINES)
    );
}

#[gpui_kit::test]
fn host_rejects_stale_removed_unloaded_and_subagent_diff_records(
    cx: &mut gpui_kit::TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-diff-guard");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|_, cx| {
        app.update(cx, |app, _| {
            let item = edit(
                "Edit",
                json!({"file_path":"remote.rs","old_string":"before","new_string":"after"}),
                Value::Null,
            );
            let mut request = target(&item);
            request.session = 1;
            request.epoch = host.epoch().into();
            app.store.workspaces[0].sessions[0]
                .messages
                .push(item.clone());
            assert!(app.remote_diff_item(&host, &request).is_ok());
            app.store.workspaces[0].sessions[0]
                .messages
                .last_mut()
                .unwrap()
                .input
                .push(' ');
            assert_eq!(
                app.remote_diff_item(&host, &request)
                    .unwrap_err()
                    .http_status,
                409
            );
            app.store.workspaces[0].sessions[0].messages.pop();
            assert_eq!(
                app.remote_diff_item(&host, &request)
                    .unwrap_err()
                    .http_status,
                404
            );
            app.store.workspaces[0].sessions[0].messages.push(item);
            app.store.workspaces[0].sessions[0].transcript.loaded = false;
            assert_eq!(
                app.remote_diff_item(&host, &request)
                    .unwrap_err()
                    .http_status,
                503
            );
            app.store.workspaces[0].sessions[0].transcript.loaded = true;
            app.store.workspaces[0].sessions[0].is_subagent = true;
            assert_eq!(
                app.remote_diff_item(&host, &request)
                    .unwrap_err()
                    .http_status,
                404
            );
            request.epoch = "old".into();
            assert_eq!(
                app.remote_diff_item(&host, &request)
                    .unwrap_err()
                    .http_status,
                409
            );
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn background_diff_read_rechecks_snapshot_and_releases_its_worker_slot(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::remote::client::{Client, HostConfig, Transport};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-diff-worker");
    let (host, _requests) = Host::start("", None).unwrap();
    let client = Client::new(HostConfig {
        id: "worker-test".into(),
        name: "Host".into(),
        origin: host.origin().into(),
        transport: Transport::Manual,
        credential_id: "test".into(),
    })
    .unwrap();
    let link = host.link().unwrap();
    let (device, _) = client
        .pair(link.split_once("#pair=").unwrap().1, "Worker test")
        .unwrap();
    for changed in [false, true] {
        let (reply, mut receive) = tokio::sync::oneshot::channel();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let item = edit(
                    "Edit",
                    json!({"file_path":"remote.rs","old_string":"old","new_string":"new"}),
                    Value::Null,
                );
                let mut target = target(&item);
                target.session = 1;
                target.epoch = host.epoch().into();
                app.store.workspaces[0].sessions[0].messages = vec![item];
                app.remote.server = Some(Serving {
                    host: host.clone(),
                    revision: 0,
                    last_publish: Instant::now(),
                    last_live: Instant::now(),
                });
                app.remote_request(
                    &host,
                    Request::Read {
                        device: device.clone().into(),
                        query: Read::ToolDiff(target),
                        reply,
                    },
                    window,
                    cx,
                );
                assert_eq!(app.remote.diff_jobs, 1);
                if changed {
                    app.store.workspaces[0].sessions[0].messages[0]
                        .input
                        .push(' ');
                }
            })
        });
        cx.run_until_parked();
        let result = receive.try_recv().expect("background response delivered");
        if changed {
            assert_eq!(result.unwrap_err().http_status, 409);
        } else {
            assert_eq!(result.unwrap()["files"][0]["lines"][2]["text"], "new");
        }
        cx.update(|_, cx| assert_eq!(app.read(cx).remote.diff_jobs, 0));
    }
    host.stop();
}
