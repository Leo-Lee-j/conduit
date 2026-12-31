use super::{MAX_CONCURRENT, Page, Provider};
use crate::{
    app::{
        brainstorm::tests::{request, respond},
        queue::tests::fixture,
    },
    persistence::Persistence,
    providers::{ModelProvider, ProviderSource},
};
use gpui_kit::TestAppContext;
use serde_json::{Value, json};
use std::{
    net::TcpListener,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

#[gpui_kit::test]
fn coding_entry_preserves_draft_and_adoption_requires_a_current_task(cx: &mut TestAppContext) {
    let (app, cx, root) = fixture(cx, "brainstorm-handoff");
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", server.local_addr().unwrap());
    let panel = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.persistence.flush();
            app.persistence = Persistence::with_writer(|_| Ok(()));
            app.store.providers.push(ModelProvider {
                id: "local".into(),
                name: "Local HTTP fixture".into(),
                engine: Provider::Claude,
                base_url: endpoint,
                api_key_env: String::new(),
                protected_api_key: None,
                models: vec!["a".into(), "b".into()],
                source: ProviderSource::Local,
                model_metadata: vec![],
                claude_models: None,
            });
            app.input.update(cx, |input, cx| {
                input.set_value("original draft", window, cx)
            });
            app.open_brainstorm(window, cx);
            assert_eq!(app.input.read(cx).value().as_ref(), "original draft");
            app.workflow_panels[&root].clone()
        })
    });
    let id = cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            assert!(panel.page == Page::Brainstorm);
            panel.brainstorm.goal.update(cx, |field, cx| {
                field.set_value("deliver the goal", window, cx)
            });
            panel.brainstorm.material.update(cx, |field, cx| {
                field.set_value("approved material", window, cx)
            });
            panel.brainstorm.models = ["a", "b"].map(|model| Some(("local".into(), model.into())));
            panel.start_brainstorm(cx);
            assert!(panel.error.is_none());
            panel.brainstorm.selected.unwrap()
        })
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut pending = Vec::new();
    let mut stage = 0;
    loop {
        let (usage, complete) = cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.poll_brainstorms(cx);
                let discussion = &app.store.brainstorms[&id];
                (
                    discussion.usage(),
                    discussion.direct_host_output().is_some(),
                )
            })
        });
        assert!(usage.0 <= MAX_CONCURRENT);
        if complete {
            assert_eq!(stage, 3);
            assert_eq!(usage, (0, 0));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "discussion stalled at stage {stage}, usage {usage:?}"
        );
        loop {
            match server.accept() {
                Ok((mut stream, _)) => {
                    let (path, body) = request(&mut stream);
                    assert_eq!(path, "/v1/messages");
                    assert!(body.get("tools").is_none());
                    pending.push((stream, body));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) => panic!("could not accept discussion request: {error}"),
            }
        }
        let expected = match stage {
            0 | 1 => 2,
            2 => 1,
            _ => 0,
        };
        assert!(pending.len() <= expected);
        if expected > 0 && pending.len() == expected {
            pending.sort_by(|a, b| a.1["model"].as_str().cmp(&b.1["model"].as_str()));
            for (seat, (mut stream, body)) in pending.drain(..).enumerate() {
                let model = ["a", "b"][seat];
                assert_eq!(body["model"], model);
                let input: Value =
                    serde_json::from_str(body["messages"][0]["content"].as_str().unwrap()).unwrap();
                let (prior, answer) = match stage {
                    0 => {
                        assert_eq!(usage, (MAX_CONCURRENT, 2));
                        (json!([]), format!("helper {model}"))
                    }
                    1 => (
                        json!([[
                            if seat == 0 { "First" } else { "Second" },
                            format!("helper {model}")
                        ]]),
                        format!("proposal {model}"),
                    ),
                    2 => (
                        json!([["First", "proposal a"], ["Second", "proposal b"]]),
                        "host recommendation".into(),
                    ),
                    _ => unreachable!(),
                };
                assert_eq!(
                    input,
                    json!({"goal":"deliver the goal", "shared_material":"approved material", "prior_outputs":prior})
                );
                respond(
                    &mut stream,
                    &json!({"stop_reason":"end_turn", "content":[{"type":"text", "text":answer}]})
                        .to_string(),
                );
            }
            stage += 1;
        }
        thread::sleep(Duration::from_millis(5));
    }
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.transfer_brainstorm(id, Provider::Claude, window, cx)
        });
        assert!(panel.read(cx).error.is_none());
        app.update(cx, |app, cx| {
            let handoff = app.store.brainstorms[&id]
                .direct_plan()
                .unwrap()
                .handoff
                .unwrap();
            assert!(app.input.read(cx).value().contains("host recommendation"));
            assert_eq!(app.drafts[&1], "original draft");
            assert!(app.session_control.runs.is_empty());
            assert!(app.check_brainstorm_handoff(handoff.session).is_ok());
            let (entered, snapshot) = mpsc::channel();
            let (acknowledge, hold) = mpsc::channel();
            let first = AtomicBool::new(true);
            app.persistence.flush();
            app.persistence = Persistence::with_writer(move |_| {
                if first.swap(false, Ordering::AcqRel) {
                    entered.send(()).unwrap();
                    hold.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                Ok(())
            });
            let draft = app.input.read(cx).value().to_string();
            assert!(app.send_text(draft.clone(), true, window, cx));
            snapshot.recv_timeout(Duration::from_secs(3)).unwrap();
            let mut task = app.store.workflow.tasks[0].clone();
            task.goal = "revise the requirements".into();
            app.store.workflow.save_task(task).unwrap();
            acknowledge.send(()).unwrap();
            app.persistence.flush();
            app.poll_pending_sends(window, cx);
            assert!(!app.session_control.runs.contains_key(&handoff.session));
            assert_eq!(app.input.read(cx).value().as_ref(), draft);
            let error = app
                .start_turn(
                    0,
                    Some(handoff.session),
                    Provider::Claude,
                    "send draft".to_owned(),
                    true,
                    cx,
                )
                .unwrap_err();
            assert_eq!(
                error,
                crate::app::brainstorm::label("brainstorm.task_changed")
            );
            assert!(app.session_control.runs.is_empty());
        });
    });
}
