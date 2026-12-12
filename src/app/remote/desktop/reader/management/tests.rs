use super::*;
use gpui_kit::{TestAppContext, size};
use std::prelude::v1::test;

#[gpui_kit::test]
fn metadata_edits_bind_version_and_preserve_chat_drafts_and_approvals(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-metadata-ui");
    cx.simulate_resize(size(px(1200.), px(900.)));
    let reader = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.input.update(cx, |input, cx| input.set_value("local draft", window, cx));
        });
        let reader = cx.new(|cx| RemoteReader::new(SavedHost {
            profile: HostProfile { id:HostId("metadata-host".into()),name:"Work".into(),origin:"http://127.0.0.1:1".into(),transport:Transport::Manual,credential_id:"fixture".into() },
            protected_token:"fixture".into(),
        }, "42".into(), window, cx));
        reader.update(cx, |reader, cx| {
            reader._request = Task::ready(()); reader._timer = Task::ready(());
            reader.busy = true; reader.command_busy = true;
            reader.error = None;
            reader.epoch = Some("epoch".into());
            reader.system = json!({"api_version":"v1","host_epoch":"epoch","writable":true,"server_time":1000});
            reader.session = Some(json!({"id":"42","state":"idle","archived":false,"queued":false}));
            reader.metadata = Some(json!({"session_id":"42","version":"\"m1\"","title":"old","pinned":false,"archived":false}));
            reader.fresh = Some(Instant::now());
            reader.input.update(cx, |input, cx| input.set_value("remote draft", window, cx));
            reader.approval = Some(json!({"id":"ticket"}));
            reader.edit_title(window, cx);
            reader.title_edit.as_ref().unwrap().input.update(cx, |input, cx| input.set_value("my rename", window, cx));
            // A newer metadata snapshot must not silently retarget an open editor.
            reader.metadata.as_mut().unwrap()["version"] = json!("\"m2\"");
            reader.change_metadata(&("epoch".into(), "\"m1\"".into()), SessionEdit::Rename("my rename".into()), cx);
            assert!(reader.pending.is_none());
            assert_eq!(reader.title_edit.as_ref().unwrap().input.read(cx).value().as_ref(), "my rename");
            reader.change_metadata(&("epoch".into(), "\"m2\"".into()), SessionEdit::Pin(true), cx);
            assert!(reader.pending.as_ref().unwrap().command.edits_metadata());
            reader.finish_command(Ok(Progress::Succeeded), cx);
            reader.apply_draft_clear(window, cx);
            assert_eq!(reader.input.read(cx).value().as_ref(), "remote draft");
            assert_eq!(reader.approval.as_ref().unwrap()["id"], "ticket");
            assert_eq!(reader.title_edit.as_ref().unwrap().input.read(cx).value().as_ref(), "my rename");
            assert!(reader.metadata.is_none());
            assert!(reader.fresh.is_none());
            assert!(reader.pending.is_none());
        });
        assert_eq!(app.read(cx).input.read(cx).value().as_ref(), "local draft");
        reader
    });
    cx.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            reader.metadata = Some(json!({"session_id":"42","version":"\"m3\"","title":"current","pinned":true,"archived":true}));
            reader.fresh = Some(Instant::now());
            reader.edit_title(window, cx);
            reader.change_metadata(&("epoch".into(), "\"m3\"".into()), SessionEdit::Archive(false), cx);
            reader.finish_command(Ok(Progress::Failed("save failed".into())), cx);
            assert!(reader.title_edit.is_some());
            assert_eq!(reader.input.read(cx).value().as_ref(), "remote draft");
            assert!(!reader.can_manage()); // Requires a new snapshot after failure.
            reader.disconnect(cx);
            assert!(!reader.can_manage());
        });
    });
}
