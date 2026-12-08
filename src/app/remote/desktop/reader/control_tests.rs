use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

fn saved() -> SavedHost {
    SavedHost {
        profile: HostProfile {
            id: HostId("work".into()),
            name: "Work".into(),
            origin: "http://127.0.0.1:1".into(),
            transport: Transport::Manual,
            credential_id: "fixture".into(),
        },
        protected_token: "fixture".into(),
    }
}

fn ready(reader: &mut RemoteReader) {
    reader._request = Task::ready(());
    reader._timer = Task::ready(());
    reader.busy = true; // Keep this fixture offline, including terminal refreshes.
    reader.system =
        json!({"api_version":"v1","writable":true,"host_epoch":"epoch1","server_time":123});
    reader.epoch = Some("epoch1".into());
    reader.session = Some(
        json!({"id":"42","version":"\"version1\"","state":"idle","archived":false,"queued":false,"run_id":"run1"}),
    );
    reader.history.state = "ready".into();
    reader.error = None;
    reader.fresh = Some(Instant::now());
}

fn pending(reader: &mut RemoteReader, draft: &str) {
    reader.pending = Some(Pending {
        command: Command::new(
            &reader.system,
            reader.session.as_ref().unwrap(),
            None,
            Action::Send(draft.into()),
        )
        .unwrap(),
        draft_revision: reader.draft_revision,
        progress: Progress::Queued,
    });
}

#[gpui_kit::test]
fn remote_receipts_preserve_edits_failures_and_only_clear_confirmed_original_draft(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (_, cx, _) = fixture(cx, "remote-command-drafts");
    cx.update(|window, cx| {
        let reader = cx.new(|cx| RemoteReader::new(saved(), "42".into(), window, cx));
        reader.update(cx, |reader, cx| {
            ready(reader);
            reader
                .input
                .update(cx, |input, cx| input.set_value("original", window, cx));
            pending(reader, "original");
            reader.finish_command(Ok(Progress::Saving), cx);
            reader.apply_draft_clear(window, cx);
            assert_eq!(reader.input.read(cx).value().as_str(), "original");
            reader.input.update(cx, |input, cx| {
                input.set_value("edited while saving", window, cx)
            });
            reader.finish_command(Ok(Progress::Succeeded), cx);
            reader.apply_draft_clear(window, cx);
            assert_eq!(
                reader.input.read(cx).value().as_str(),
                "edited while saving"
            );
            pending(reader, "edited while saving");
            reader.finish_command(Ok(Progress::Failed("save failed".into())), cx);
            reader.apply_draft_clear(window, cx);
            assert_eq!(
                reader.input.read(cx).value().as_str(),
                "edited while saving"
            );
            pending(reader, "edited while saving");
            reader.finish_command(Ok(Progress::Succeeded), cx);
            reader.apply_draft_clear(window, cx);
            assert!(reader.input.read(cx).value().is_empty());
        });
    });
}

#[gpui_kit::test]
fn remote_controls_block_stale_state_and_questions_reset_when_run_changes(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (_, cx, _) = fixture(cx, "remote-command-questions");
    cx.update(|window, cx| {
        let reader = cx.new(|cx| RemoteReader::new(saved(), "42".into(), window, cx));
        reader.update(cx, |reader, cx| {
            ready(reader);
            reader.input.update(cx, |input, cx| input.set_value("hello", window, cx));
            assert!(reader.can_send(cx));
            reader.fresh = Some(Instant::now() - Duration::from_secs(11));
            assert!(!reader.can_send(cx));
            reader.fresh = Some(Instant::now());
            reader.session.as_mut().unwrap()["state"] = json!("waiting_input");
            reader.approval = Some(json!({"id":"ticket1", "kind":"question", "supported":true, "submitted":false,
                "questions":[{"id":"q1","question":"Choose", "options":[{"label":"A"},{"label":"B"}], "custom":false,"multiple":true},
                    {"id":"q2","question":"Secret", "options":[], "custom":true,"multiple":false,"secret":true}]}));
            reader.sync_form(window, cx);
            assert!(reader.can_cancel());
            assert!(reader.can_approve());
            assert!(reader.answers(cx).is_none());
            let form = reader.form.as_mut().unwrap();
            form.questions[0].selected.extend([0, 1]);
            form.questions[1].custom.update(cx, |input, cx| input.set_value("private answer", window, cx));
            let answers = reader.answers(cx).unwrap();
            assert_eq!(answers["q1"], ["A", "B"]);
            assert_eq!(answers["q2"], ["private answer"]);
            let old_identity = reader.approval_identity();
            reader.session.as_mut().unwrap()["run_id"] = json!("run2");
            assert_ne!(reader.approval_identity(), old_identity);
            assert!(reader.answers(cx).is_none());
            reader.sync_form(window, cx);
            assert!(reader.answers(cx).is_none());
            assert!(reader.form.as_ref().unwrap().questions[1].custom.read(cx).value().is_empty());
            pending(reader, "hello");
            assert!(!reader.can_cancel());
            assert!(!reader.can_approve());
            reader.disconnect(cx);
            assert!(reader.form.is_none());
        });
    });
}

#[gpui_kit::test]
fn read_only_remote_controls_preserve_drafts_and_questions_until_control_restored(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (_, cx, _) = fixture(cx, "remote-permission-controls");
    cx.update(|window, cx| {
        let view = cx.new(|cx| RemoteReader::new(saved(), "42".into(), window, cx));
        view.update(cx, |reader, cx| {
            ready(reader);
            reader.input.update(cx, |input, cx| input.set_value("keep draft", window, cx));
            assert!(reader.can_send(cx));
            reader.system["writable"] = false.into();
            reader.system["device_permissions"] = json!({"read":true,"control":false});
            assert!(!reader.can_send(cx));
            reader.begin(Action::Send("keep draft".into()), cx);
            assert!(reader.pending.is_none());
            reader.session.as_mut().unwrap()["state"] = "waiting_input".into();
            reader.approval = Some(json!({"id":"ticket", "kind":"question", "supported":true,"submitted":false,
                "questions":[{"id":"q", "question":"Answer", "options":[], "custom":true,"multiple":false}]}));
            reader.sync_form(window, cx);
            reader.form.as_mut().unwrap().questions[0].custom.update(cx, |input, cx| input.set_value("keep answer", window, cx));
            assert!(!reader.can_cancel()); assert!(!reader.can_approve());
            reader.begin(Action::Cancel, cx); reader.begin(Action::Decide(false), cx);
            reader.begin(Action::Answer(reader.answers(cx).unwrap()), cx);
            assert!(reader.pending.is_none());
            assert_eq!(reader.answers(cx).unwrap()["q"], ["keep answer"]);
            assert_eq!(reader.input.read(cx).value().as_str(), "keep draft");
            reader.system["writable"] = true.into();
            reader.system["device_permissions"]["control"] = true.into();
            assert!(reader.can_cancel()); assert!(reader.can_approve());
            assert!(reader.pending.is_none(), "restoring control must not submit a retained draft");
            reader.session.as_mut().unwrap()["state"] = "idle".into();
            assert!(reader.can_send(cx));
        });
    });
}
