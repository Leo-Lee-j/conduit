use super::*;
use gpui_kit::{Modifiers, MouseButton, TestAppContext, size};
use std::prelude::v1::test;

fn ready(reader: &mut RemoteReader) {
    reader._request = Task::ready(());
    reader._timer = Task::ready(());
    reader.realtime.stop();
    reader.busy = true;
    reader.command_busy = true;
    reader.error = None;
    reader.epoch = Some("epoch".into());
    reader.system =
        json!({"api_version":"v1","host_epoch":"epoch","writable":true,"server_time":1000});
    reader.session =
        Some(json!({"id":"42","engine":"codex","state":"idle","archived":false,"queued":false}));
    reader.models = Some(
        Catalog::parse(
            json!({"session_id":"42","engine":"codex","version":"\"m1\"",
        "channel":"cli","model":null,"can_change":true,"channels":[{"id":"cli","name":"CLI",
            "models":[{"id":"model/a","name":"Model A"},{"id":"model/b","name":"Model B"}]}]}),
            "42",
        )
        .unwrap(),
    );
    reader.fresh = Some(Instant::now());
}

fn saved() -> SavedHost {
    SavedHost {
        profile: HostProfile {
            id: HostId("models".into()),
            name: "Work".into(),
            origin: "http://127.0.0.1:1".into(),
            transport: Transport::Manual,
            credential_id: "fixture".into(),
        },
        protected_token: "fixture".into(),
    }
}

fn enable_reasoning(reader: &mut RemoteReader) {
    let catalog = reader.models.as_mut().unwrap();
    catalog.reasoning_effort = Some(ReasoningEffort::Default);
    let choices = crate::models::reasoning::Capabilities {
        levels: vec![ReasoningEffort::Low, ReasoningEffort::High],
        default: Some(ReasoningEffort::Low),
    };
    catalog.channels[0].reasoning = Some(choices.clone());
    catalog.channels[0].models[0].reasoning = Some(Default::default());
    catalog.channels[0].models[1].reasoning = Some(choices);
}

#[gpui_kit::test]
fn reasoning_edits_validate_capabilities_and_preserve_selection_on_failure(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (_, cx, _) = crate::app::queue::tests::fixture(cx, "remote-reasoning-ui");
    cx.update(|window, cx| {
        let reader = cx.new(|cx| RemoteReader::new(saved(), "42".into(), window, cx));
        reader.update(cx, |reader, cx| {
            ready(reader);
            enable_reasoning(reader);
            reader
                .input
                .update(cx, |input, cx| input.set_value("keep draft", window, cx));
            reader.edit_model(window, cx);
            reader.choose_reasoning(reader.model_edit_revision, ReasoningEffort::Ultra, cx);
            assert_eq!(
                reader.model_edit.as_ref().unwrap().effort,
                Some(ReasoningEffort::Default)
            );
            let revision = reader.model_edit_revision;
            reader.choose_reasoning(revision, ReasoningEffort::High, cx);
            reader.save_model(revision, cx);
            assert!(reader.pending.is_none());
            reader.system["writable"] = json!(false);
            reader.save_model(reader.model_edit_revision, cx);
            assert!(reader.pending.is_none());
            assert_eq!(
                reader.model_edit.as_ref().unwrap().effort,
                Some(ReasoningEffort::High)
            );
            reader.system["writable"] = json!(true);
            reader.save_model(reader.model_edit_revision, cx); // Effort alone is a change.
            assert!(reader.pending.is_some());
            reader.finish_command(Err("disconnected".into()), cx);
            assert!(reader.pending.is_some());
            reader.finish_command(Ok(Progress::Failed("save failed".into())), cx);
            assert_eq!(
                reader.model_edit.as_ref().unwrap().effort,
                Some(ReasoningEffort::High)
            );
            assert_eq!(reader.input.read(cx).value().as_ref(), "keep draft");
            reader.fresh = Some(Instant::now());
            reader.error = None;
            reader.choose_model(
                reader.model_edit_revision,
                ModelChannel::Cli,
                Some("model/a".into()),
                cx,
            );
            assert_eq!(
                reader.model_edit.as_ref().unwrap().effort,
                Some(ReasoningEffort::Default)
            );
            reader.choose_model(
                reader.model_edit_revision,
                ModelChannel::Cli,
                Some("model/b".into()),
                cx,
            );
            reader.choose_reasoning(reader.model_edit_revision, ReasoningEffort::High, cx);
            reader.models.as_mut().unwrap().channels[0].models[1]
                .reasoning
                .as_mut()
                .unwrap()
                .levels
                .pop();
            reader.save_model(reader.model_edit_revision, cx);
            assert!(reader.pending.is_none());
            assert_eq!(
                reader.model_edit.as_ref().unwrap().effort,
                Some(ReasoningEffort::High)
            );
            assert!(!reader.model_edit_current());
        });
    });
}

#[gpui_kit::test]
fn model_edits_reject_stale_catalog_epoch_and_busy_state_and_preserve_drafts(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-model-ui");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| app.input.update(cx, |input, cx| input.set_value("local draft", window, cx)));
        let reader = cx.new(|cx| RemoteReader::new(saved(), "42".into(), window, cx));
        reader.update(cx, |reader, cx| {
            ready(reader);
            reader.input.update(cx, |input, cx| input.set_value("remote draft", window, cx));
            reader.metadata = Some(json!({"session_id":"42","version":"\"metadata\"","title":"title","pinned":false,"archived":false}));
            reader.approval = Some(json!({"id":"unrelated-approval"}));
            reader.edit_model(window, cx);
            let old_revision = reader.model_edit_revision;
            reader.choose_model(old_revision, ModelChannel::Cli, Some("model/a".into()), cx);
            reader.save_model(old_revision, cx); // A click from the previous paint cannot save a new selection.
            assert!(reader.pending.is_none());
            for state in ["running", "pending_save", "waiting_input", "external_running", "external_unknown"] {
                reader.session.as_mut().unwrap()["state"] = json!(state);
                reader.save_model(reader.model_edit_revision, cx);
                assert!(reader.pending.is_none());
            }
            reader.session.as_mut().unwrap()["state"] = json!("idle");
            reader.session.as_mut().unwrap()["queued"] = json!(true);
            assert!(!reader.can_change_model());
            reader.session.as_mut().unwrap()["queued"] = json!(false);
            reader.models.as_mut().unwrap().can_change = false;
            assert!(!reader.can_change_model());
            reader.models.as_mut().unwrap().can_change = true;
            reader.epoch = Some("restarted".into());
            reader.save_model(reader.model_edit_revision, cx);
            assert!(reader.pending.is_none());
            reader.epoch = Some("epoch".into());
            reader.models.as_mut().unwrap().channels[0].models.pop();
            reader.save_model(reader.model_edit_revision, cx);
            assert!(reader.pending.is_none());
            reader.edit_model(window, cx);
            reader.choose_model(reader.model_edit_revision, ModelChannel::Cli, Some("model/a".into()), cx);
            reader.models.as_mut().unwrap().version = "\"m2\"".into();
            reader.save_model(reader.model_edit_revision, cx);
            assert!(reader.pending.is_none());
            reader.edit_model(window, cx);
            reader.choose_model(reader.model_edit_revision, ModelChannel::Cli, Some("model/a".into()), cx);
            reader.save_model(reader.model_edit_revision, cx);
            assert!(reader.pending.as_ref().unwrap().command.edits_model());
            reader.finish_command(Err("disconnected".into()), cx);
            assert!(reader.pending.is_some());
            assert!(reader.model_edit.is_some());
            assert_eq!(reader.approval.as_ref().unwrap()["id"], "unrelated-approval");
            reader.suspend(cx);
            assert!(reader.pending.is_some());
            reader.finish_command(Ok(Progress::Succeeded), cx);
            reader.apply_draft_clear(window, cx);
            assert!(reader.models.is_none());
            assert!(reader.model_edit.is_none());
            assert!(reader.approval.is_none()); // Closing discards stale approvals independently of commands.
            assert_eq!(reader.input.read(cx).value().as_ref(), "remote draft");
            assert!(reader.fresh.is_none());
            ready(reader);
            reader.edit_model(window, cx);
            reader.choose_model(reader.model_edit_revision, ModelChannel::Cli, Some("model/b".into()), cx);
            reader.save_model(reader.model_edit_revision, cx);
            reader.finish_command(Ok(Progress::Failed("save failed".into())), cx);
            assert_eq!(reader.model_edit.as_ref().unwrap().model.as_deref(), Some("model/b"));
            assert_eq!(reader.input.read(cx).value().as_ref(), "remote draft");
            reader.disconnect(cx);
            assert!(!reader.can_change_model());
        });
        assert_eq!(app.read(cx).input.read(cx).value().as_ref(), "local draft");
        assert_eq!(app.read(cx).selected_session, Some(1));
    });
}

#[gpui_kit::test]
fn native_model_picker_clicks_select_and_save_without_changing_local_session(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-model-clicks");
    cx.simulate_resize(size(px(1200.), px(1100.)));
    let reader = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.remote.desktop.loaded = true;
            app.remote.desktop.store.hosts.push(saved());
            app.open_remote_session(
                &RemoteSessionId {
                    host: HostId("models".into()),
                    session: "42".into(),
                },
                window,
                cx,
            );
        });
        let reader = app
            .read(cx)
            .remote
            .desktop
            .readers
            .values()
            .next()
            .unwrap()
            .clone();
        reader.update(cx, |reader, cx| {
            ready(reader);
            enable_reasoning(reader);
            reader.history.state = "ready".into();
            reader.permissions = Some(crate::remote::client::permissions::Permissions::parse(json!({
                "session_id":"42","version":"\"p1\"","engine":"codex","permission":"workspace_write",
                "choices":["read_only","workspace_write","full_access"],"can_change":true,"confined":false
            }), "42").unwrap());
            reader.metadata = Some(json!({"session_id":"42","version":"\"metadata\"","title":"title","pinned":false,"archived":false}));
            reader.input.update(cx, |input, cx| input.set_value("remote draft", window, cx));
            cx.notify();
        });
        reader
    });
    let mut original = None;
    for selector in [
        "remote-permission-edit",
        "remote-model-edit",
        "remote-model-option-1",
        "remote-reasoning-high",
        "remote-model-save",
    ] {
        if selector == "remote-reasoning-high" {
            original = None;
            cx.simulate_resize(size(px(900.), px(800.)));
        }
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        let composer = cx.debug_bounds("remote-composer").unwrap();
        assert_eq!(*original.get_or_insert(composer), composer);
        let bar = cx.debug_bounds("remote-composer-actions").unwrap();
        let permission = cx.debug_bounds("remote-permission-edit").unwrap();
        let model = cx.debug_bounds("remote-model-edit").unwrap();
        let send = cx.debug_bounds("remote-send").unwrap();
        assert!(bar.contains(&permission.center()) && bar.contains(&model.center()));
        assert!(permission.right() <= model.left() && model.right() <= send.left());
        assert!(cx.debug_bounds("remote-session-rename").is_none());
        if selector == "remote-model-edit" {
            assert!(cx.debug_bounds("remote-permission-save").is_some());
        } else if selector != "remote-permission-edit" {
            assert!(cx.debug_bounds("remote-permission-save").is_none());
            let panel = cx.debug_bounds("remote-composer-settings").unwrap();
            assert!(panel.bottom() <= model.top());
        }
        let point = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("model control visible: {selector}"))
            .center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    }
    cx.update(|window, cx| {
        reader.update(cx, |reader, cx| {
            assert_eq!(
                reader.model_edit.as_ref().unwrap().model.as_deref(),
                Some("model/b")
            );
            assert!(reader.pending.as_ref().unwrap().command.edits_model());
            assert_eq!(
                reader.model_edit.as_ref().unwrap().effort,
                Some(ReasoningEffort::High)
            );
            assert!(reader.permission_edit.is_none());
            reader.approval = Some(json!({"id":"new-approval"}));
            reader.finish_command(Ok(Progress::Succeeded), cx);
            reader.apply_draft_clear(window, cx);
            assert!(reader.permission_edit.is_none());
            assert_eq!(reader.approval.as_ref().unwrap()["id"], "new-approval");
            assert_eq!(reader.input.read(cx).value().as_ref(), "remote draft");
        });
        assert_eq!(app.read(cx).selected_session, Some(1));
    });
}
