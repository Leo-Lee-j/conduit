use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::TestAppContext;
use serde_json::json;
use std::prelude::v1::test;

#[gpui_kit::test]
fn turn_evidence_preserves_early_ties_and_prior_edit_after_many_retries(cx: &mut TestAppContext) {
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "trace-retries");
    cx.update(|_, cx| host.update(cx, |app, cx| {
        app.startup = None;
        let mut messages = vec![
            json!({"kind":"User","key":"request","text":"fix it","created_at":1}),
            json!({"kind":"Tool","key":"edit","text":"Write","input":json!({"file_path":"a.rs","content":"new"}).to_string(),"status":"已完成","created_at":2}),
            json!({"kind":"Error","key":"first","text":"first failure","created_at":3}),
            json!({"kind":"Error","key":"tie","text":"second failure","created_at":3}),
            json!({"kind":"Error","key":"missing-time","text":"unknown time"}),
        ];
        messages.extend((0..2 * MAX_ROWS).map(|n| json!({"kind":"Error","key":format!("retry-{n}"),"text":"retry failed","created_at":4+n})));
        app.session_mut(1).unwrap().messages = serde_json::from_value(json!(messages)).unwrap();
        app.turn_stats_tags(1, cx);
        let trace = Trace::capture(app, app.session(1).unwrap(), root, 0, cx.weak_entity());
        assert_eq!(trace.omitted, 4);
        assert_eq!(trace.suspects.len(), 3);
        for (candidate, index) in trace.suspects.iter().zip([2, 3, 4]) {
            assert!(matches!(trace.entries[candidate.entry].source, Source::Message(i) if i == index));
            assert_eq!(candidate.edit, Some((1, "a.rs".into())));
        }
    }));
}

#[gpui_kit::test]
fn turn_evidence_keeps_imported_exit_before_many_successes(cx: &mut TestAppContext) {
    let (host, cx, root) = fixture(cx, "trace-long-exits");
    cx.update(|_, cx| host.update(cx, |app, cx| {
        app.startup = None;
        let session = app.session_mut(1).unwrap();
        session.provider = Provider::Codex;
        let mut items = vec![json!({"kind":"User","key":"u","text":"check"})];
        items.extend((0..300).map(|i| json!({"kind":"Tool","key":format!("c{i}"),"text":"check",
            "input":json!({"command":"check"}).to_string(),"detail":json!({"exitCode":if i == 0 { 1 } else { 0 }}).to_string(),
            "status":"已完成","created_at":i+1})));
        session.messages = serde_json::from_value(json!(items)).unwrap();
        let trace = Trace::capture(app, app.session(1).unwrap(), root, 0, cx.weak_entity());
        assert_eq!(trace.suspects.len(), 1);
        assert!(matches!(trace.entries[trace.suspects[0].entry].source, Source::Message(1)));
    }));
}

#[gpui_kit::test]
fn turn_evidence_orders_sources_and_rejects_replaced_messages(cx: &mut TestAppContext) {
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "trace-source");
    let view=cx.update(|_,cx|host.update(cx,|app,cx|{
        app.startup=None;
        let session=app.session_mut(1).unwrap();
        session.provider=Provider::Codex;
        session.messages=serde_json::from_value(json!([
            {"kind":"User","key":"old","text":"first"},
            {"kind":"Error","key":"old-error","text":"unrelated"},
            {"kind":"User","key":"turn-2-user","text":"fix it","created_at":10},
            {"kind":"Tool","key":"a","text":"cargo test","input":json!({"command":"cargo test"}).to_string(),"detail":json!({"exitCode":1}).to_string(),"status":"已完成","created_at":12},
            {"kind":"Tool","key":"b","text":"Bash","input":json!({"command":"echo example"}).to_string(),"detail":json!({"exitCode":1}).to_string(),"status":"已完成","created_at":12},
            {"kind":"Error","key":"error","text":"failed"},
            {"kind":"Assistant","key":"reply","text":"finished"}
        ])).unwrap();
        session.subagents=serde_json::from_value(json!([
            {"id":"worker","run":"turn-2","status":"failed","finished_at":11},
            {"id":"old","run":"turn-0","status":"failed","finished_at":11}
        ])).unwrap();
        let trace=Trace::capture(app,app.session(1).unwrap(),root,2,cx.weak_entity());
        assert_eq!(trace.entries.len(),5);
        assert_eq!(trace.suspects.len(),2);
        assert!(matches!(trace.entries[1].source,Source::Agent(..)));
        assert!(trace.entries[1].failed && trace.entries[2].failed && !trace.entries[3].failed && trace.entries[4].failed);
        assert_eq!(trace.entries[2].time,trace.entries[3].time);
        assert_eq!(trace.entries[4].time,0);
        assert!(!trace.reviewers(app).contains(&Provider::Codex));
        assert!(trace.reviewers(app).contains(&Provider::Claude));
        cx.new(|_|trace)
    }));
    cx.update(|window, cx| {
        view.update(cx, |trace, cx| {
            trace.navigate(&Source::Message(3), window, cx)
        });
        host.update(cx, |app, _| {
            assert_eq!(app.pending_message_jump, Some(3));
            assert_eq!(app.message_focus.as_ref().unwrap().1, "a");
            app.set_tool_calls_visible(false);
        });
        view.update(cx, |trace, cx| {
            trace.navigate(&Source::Message(4), window, cx)
        });
        host.update(cx, |app, _| {
            assert!(!app.store.ui.show_tool_calls);
            assert_eq!(
                app.tool_details
                    .selected(app.plugins.session_key().as_ref().unwrap()),
                Some("b")
            );
            app.session_mut(1).unwrap().messages[3].text = "replacement".into();
        });
        view.update(cx, |trace, cx| {
            trace.navigate(&Source::Message(4), window, cx);
            assert!(trace.error.is_some());
            assert!(trace.reviewers(host.read(cx)).is_empty());
        });
        assert_eq!(host.read(cx).pending_message_jump, Some(3));
    });
}

#[gpui_kit::test]
fn turn_evidence_prepares_only_selected_git_file_in_read_only_session(cx: &mut TestAppContext) {
    use std::os::windows::process::CommandExt;
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "trace-review");
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new(git::resolve_git().unwrap())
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
    std::fs::write(root.join("a.rs"), "old\n").unwrap();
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
    std::fs::write(root.join("a.rs"), "selected change\n").unwrap();
    std::fs::write(root.join("other.rs"), "unrelated change\n").unwrap();
    let view=cx.update(|window,cx|host.update(cx,|app,cx|{
        app.startup=None;
        app.persistence=crate::persistence::Persistence::with_writer(|_|Ok(()));
        app.input.update(cx,|input,cx|input.set_value("keep draft",window,cx));
        let session=app.session_mut(1).unwrap();
        session.provider=Provider::Codex;
        session.messages=serde_json::from_value(json!([
            {"kind":"User","key":"u","text":"Preserve compatibility"},
            {"kind":"Tool","key":"edit","text":"Write","input":json!({"file_path":"a.rs","content":"new"}).to_string(),"status":"已完成"},
            {"kind":"Tool","key":"denied","text":"Write","input":json!({"file_path":"other.rs","content":"other"}).to_string(),"status":"已失败"}
        ])).unwrap();
        app.turn_stats_tags(1,cx);
        let trace=Trace::capture(app,app.session(1).unwrap(),root,0,cx.weak_entity());
        assert_eq!(trace.files,["a.rs"]);
        let view=cx.new(|_|trace);
        view.update(cx,|trace,cx|trace.read("a.rs".into(),cx));
        view
    }));
    cx.run_until_parked();
    cx.update(|window, cx| {
        view.update(cx, |trace, cx| {
            let patch = &trace.selected.as_ref().expect("read selected diff").1.patch;
            assert!(patch.contains("selected change") && !patch.contains("unrelated change"));
            trace.prepare(Provider::Codex, window, cx);
            assert!(trace.error.is_some());
            assert!(host.read(cx).store.reviews.ai.is_empty());
            trace.prepare(Provider::Claude, window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        host.update(cx, |app, cx| {
            assert_eq!(app.store.reviews.ai.len(), 1);
            let report = &app.store.reviews.ai[0];
            assert_eq!(report.target.path, "a.rs");
            assert_eq!(
                app.session(report.session).unwrap().permission,
                PermissionLevel::ReadOnly
            );
            assert!(
                app.input
                    .read(cx)
                    .value()
                    .contains("Preserve compatibility")
            );
            assert_eq!(app.drafts[&1], "keep draft");
            assert!(app.session_control.runs.is_empty());
            app.persistence.flush();
            app.writable = false;
        })
    });
}
