use crate::app::{
    Event, PermissionLevel, Provider,
    queue::tests::{fixture, running},
};
use gpui_kit::TestAppContext;
use serde_json::json;
use std::os::windows::process::CommandExt;

#[gpui_kit::test]
fn automatic_review_is_scoped_deduplicated_and_revocable_before_launch(cx: &mut TestAppContext) {
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "auto-review");
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new(crate::git::resolve_git().unwrap())
                .args(args)
                .current_dir(&root)
                .creation_flags(0x08000000)
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["init", "-q"]);
    let prefix = format!("unrelated text\n{}", "context\n".repeat(10));
    std::fs::write(root.join("a.rs"), format!("{prefix}old\n")).unwrap();
    git(&["add", "a.rs"]);
    git(&[
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "base",
    ]);
    std::fs::write(root.join("a.rs"), format!("{prefix}tracked change\n")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "untracked change\n").unwrap();
    cx.update(|window,cx|host.update(cx,|app,cx|{
        app.startup=None;
        app.persistence=crate::persistence::Persistence::with_writer(|_|Ok(()));
        app.input.update(cx,|input,cx|input.set_value("keep draft",window,cx));
        let session=app.session_mut(1).unwrap();
        session.provider=Provider::Codex;
        session.messages=serde_json::from_value(json!([
            {"kind":"User","key":"turn-0-user","text":"Keep behavior"},
            {"kind":"Tool","key":"turn-0-edit","text":"Write","input":json!({"file_path":"a.rs","content":"new"}).to_string(),"status":"已完成"},
            {"kind":"Tool","key":"turn-0-add","text":"Write","input":json!({"file_path":"Cargo.toml","content":"new"}).to_string(),"status":"已完成"}
        ])).unwrap();
        assert!(app.store.workflow.review_rules.is_empty());
        assert!(app.review_source(1,&root,Provider::Codex).is_none());
        assert!(app.review_source(2,&root,Provider::Claude).is_none());
        app.store.workflow.set_reviewer(&root,Some(Provider::Claude)).unwrap();
        let sender=running(app,1);
        sender.send(Event::Finished{error:None,cancelled:false}).unwrap();
        app.poll_streams(window,cx);
    }));
    cx.run_until_parked();
    cx.update(|_, cx| {
        host.update(cx, |app, cx| {
            assert_eq!(app.store.reviews.ai.len(), 1, "Finished triggers review");
            app.schedule_turn_review(1, "turn-0", cx);
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        host.update(cx, |app, cx| {
            assert_eq!(app.store.reviews.ai.len(), 1);
            let report = &app.store.reviews.ai[0];
            let id = report.session;
            assert!(app.check_automatic_review(id, &report.key).is_ok());
            assert!(app.review_source(id, &root, Provider::Codex).is_none());
            assert_eq!(report.target.path, "a.rs");
            let session = app.session(id).unwrap();
            assert_eq!(session.permission, PermissionLevel::ReadOnly);
            assert!(session.messages[0].text.contains("tracked change"));
            assert!(!session.messages[0].text.contains("untracked change"));
            assert!(!session.messages[0].text.contains("unrelated text"));
            assert_eq!(
                super::CodeQuery::Automatic
                    .read(&report.target, &Default::default())
                    .unwrap(),
                report.fingerprint
            );
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "keep draft");
            assert!(app.session_control.runs[&id].pending_save.is_some());
            app.store.workflow.set_reviewer(&root, None).unwrap();
            app.persistence.flush();
            app.poll_pending_sends(window, cx);
            assert!(!app.session_control.runs.contains_key(&id));
            assert!(app.session(id).unwrap().messages.is_empty());
            app.persistence.flush();
            app.writable = false;
        })
    });
}
