use super::{destination, encourager, request_text_with_timeout, route_fingerprint, route_matches};
use crate::{
    app::queue::tests::fixture,
    domain::Provider,
    persistence::Persistence,
    providers::{ModelProvider, ProviderSource},
};
use conduit::brainstorm::{
    Seat,
    direct::{Job, Plan, Reply, Role, Route},
};
use gpui_kit::TestAppContext;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

pub(in crate::app) fn request(stream: &mut TcpStream) -> (String, serde_json::Value) {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    let path = line.split_whitespace().nth(1).unwrap().to_owned();
    let mut length = None;
    loop {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':')
            && key.eq_ignore_ascii_case("content-length")
        {
            length = Some(value.trim().parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; length.unwrap()];
    reader.read_exact(&mut body).unwrap();
    (path, serde_json::from_slice(&body).unwrap())
}

pub(in crate::app) fn respond(stream: &mut TcpStream, body: &str) {
    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
}

fn service(listener: &TcpListener, path: &str) -> encourager::ApiService {
    encourager::ApiService {
        endpoint: format!("http://{}{path}", listener.local_addr().unwrap())
            .parse()
            .unwrap(),
        headers: Default::default(),
    }
}

fn job(service: &encourager::ApiService) -> Job {
    Job {
        role: Role::Proposal(Seat::First),
        route: Route {
            provider: "local".into(),
            model: "fixture".into(),
            destination: destination(&service.endpoint),
            fingerprint: route_fingerprint(&service.endpoint),
        },
        goal: "goal".into(),
        material: "shared".into(),
        inputs: vec![],
    }
}

#[test]
fn route_fingerprint_tracks_query_without_persisting_it() {
    let first = url::Url::parse("https://example.test/v1/responses?tenant=private-a").unwrap();
    let second = url::Url::parse("https://example.test/v1/responses?tenant=private-b").unwrap();
    assert_eq!(destination(&first), destination(&second));
    let route = Route {
        provider: "local".into(),
        model: "fixture".into(),
        destination: destination(&first),
        fingerprint: route_fingerprint(&first),
    };
    assert!(route_matches(&route, &first));
    assert!(!route_matches(&route, &second));
    assert!(!route.fingerprint.contains("private-a"));
}

#[test]
fn sends_text_only_requests_in_both_protocols() {
    for (engine, path, response) in [
        (
            Provider::Claude,
            "/v1/messages",
            r#"{"stop_reason":"end_turn","content":[{"type":"text","text":"answer"}]}"#,
        ),
        (
            Provider::Codex,
            "/v1/responses",
            r#"{"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"answer"}]}]}"#,
        ),
    ] {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let service = service(&server, path);
        let job = job(&service);
        let peer = thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let received = request(&mut stream);
            respond(&mut stream, response);
            received
        });
        let reply = request_text_with_timeout(engine, service, job, Duration::from_secs(3));
        assert!(matches!(reply, Reply::Text(text) if &*text == "answer"));
        let (actual, body) = peer.join().unwrap();
        assert_eq!(actual, path);
        assert_eq!(body["model"], "fixture");
        let input = if engine == Provider::Claude {
            assert!(body.get("tools").is_none());
            &body["messages"][0]["content"]
        } else {
            assert_eq!(body["tools"], serde_json::json!([]));
            assert_eq!(body["store"], false);
            assert!(body.get("previous_response_id").is_none());
            &body["input"]
        };
        let input: serde_json::Value = serde_json::from_str(input.as_str().unwrap()).unwrap();
        assert_eq!(
            input,
            serde_json::json!({"goal":"goal", "shared_material":"shared", "prior_outputs":[]})
        );
    }
}

#[test]
fn transport_timeout_has_no_terminal_proof() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let service = service(&server, "/v1/responses");
    let job = job(&service);
    let (release, wait) = mpsc::channel();
    let peer = thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let _ = request(&mut stream);
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
    });
    let reply =
        request_text_with_timeout(Provider::Codex, service, job, Duration::from_millis(250));
    assert!(matches!(reply, Reply::Unknown(_)));
    release.send(()).unwrap();
    peer.join().unwrap();
}

#[gpui_kit::test]
fn saving_discussion_intent_gates_model_dispatch(cx: &mut TestAppContext) {
    for stop in [false, true] {
        let (app, view, root) = fixture(
            cx,
            if stop {
                "discussion-stop"
            } else {
                "discussion-failed-save"
            },
        );
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", server.local_addr().unwrap());
        let (entered, snapshot) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        view.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.startup = None;
                app.persistence.flush();
                app.store.providers.push(ModelProvider {
                    id: "local".into(),
                    name: "Local HTTP fixture".into(),
                    engine: Provider::Claude,
                    base_url: endpoint,
                    api_key_env: String::new(),
                    protected_api_key: None,
                    models: vec!["fixture".into()],
                    source: ProviderSource::Local,
                    model_metadata: vec![],
                    claude_models: None,
                });
                let route = app.discussion_route("local", "fixture").unwrap();
                let id = app
                    .add_discussion(
                        root,
                        "goal".into(),
                        Plan::new([route.clone(), route], "".into(), [0; 2], None),
                        (0, [None; 2]),
                    )
                    .unwrap();
                let d = app.store.brainstorms.get_mut(&id).unwrap();
                for _ in 0..2 {
                    let parent = d.next_direct().unwrap();
                    assert!(parent.job.is_none());
                    assert!(d.release_direct(&parent));
                }
                let first = AtomicBool::new(true);
                app.persistence = Persistence::with_writer(move |store| {
                    if first.swap(false, Ordering::AcqRel) {
                        entered.send(store).unwrap();
                        wait.recv_timeout(Duration::from_secs(5)).unwrap()
                    } else if stop {
                        Ok(())
                    } else {
                        Err("fixture write failure".into())
                    }
                });
                app.poll_brainstorms(cx);
                assert_eq!(app.brainstorm_ui.saving.len(), 2);
                assert!(app.brainstorm_ui.running.is_empty());
            })
        });
        snapshot.recv_timeout(Duration::from_secs(3)).unwrap();
        view.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.poll_brainstorms(cx);
                assert!(app.brainstorm_ui.running.is_empty());
                if stop {
                    app.store
                        .brainstorms
                        .values_mut()
                        .next()
                        .unwrap()
                        .stop_direct();
                }
                release
                    .send(if stop {
                        Ok(())
                    } else {
                        Err("fixture write failure".into())
                    })
                    .unwrap();
                app.persistence.flush();
                app.poll_brainstorms(cx);
                assert!(!app.brainstorm_ui.busy());
                let discussion = app.store.brainstorms.values().next().unwrap();
                assert_eq!(discussion.usage(), (0, 0));
                assert!(discussion.direct_host_output().is_none());
                app.persistence.flush();
            })
        });
        assert_eq!(
            server.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
