//! Real Codex with isolated config, synthetic model metadata and loopback SSE.
use super::*;
use serde_json::json;
use std::{net::TcpListener, sync::Mutex};

const OLD: &str = "removed-provider/model-a";
const NEW: &str = "available-provider/model-b";
const PROMPT: &str = "TOKEN_NEW_TASK: continue with TOKEN_OLD_HISTORY; do not use tools.";

struct ModelServer {
    address: String,
    stop: Arc<AtomicBool>,
    deleted: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<Value>>>,
    worker: Option<thread::JoinHandle<()>>,
}

impl ModelServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = format!("http://{}/v1", listener.local_addr().unwrap());
        let stop = Arc::new(AtomicBool::new(false));
        let deleted = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (stopped, removed, log) = (stop.clone(), deleted.clone(), requests.clone());
        let worker = thread::spawn(move || {
            while !stopped.load(Ordering::Acquire) {
                let Ok((mut socket, _)) = listener.accept() else {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let Some(body) = super::local_http::read_request(&mut socket) else {
                    continue;
                };
                let mut requests = log.lock().unwrap();
                requests.push(body.clone());
                let sequence = requests.len();
                drop(requests);
                let (status, content_type, response) = if removed.load(Ordering::Acquire)
                    && body["model"] == OLD
                {
                    ("404 Not Found", "application/json", json!({"error":{
                        "message":format!("The provider of aggregated model {OLD} was deleted; pick a model from the model list again"),
                        "code":"model_not_found", "type":"invalid_request_error"
                    }}).to_string())
                } else {
                    let id = format!("response-{sequence}");
                    let item = json!({"type":"message","id":format!("message-{sequence}"),
                        "role":"assistant","status":"completed","content":[{"type":"output_text",
                        "text":"TOKEN_OLD_HISTORY is preserved. TOKEN_NEW_TASK can continue."}]});
                    let frames = [
                        json!({"type":"response.created","response":{"id":id,"status":"in_progress","output":[]}}),
                        json!({"type":"response.output_item.added","output_index":0,"item":item}),
                        json!({"type":"response.output_item.done","output_index":0,"item":item}),
                        json!({"type":"response.completed","response":{"id":id,"status":"completed","output":[item],
                            "usage":{"input_tokens":100,"output_tokens":10,"total_tokens":110}}}),
                    ];
                    (
                        "200 OK",
                        "text/event-stream",
                        frames
                            .iter()
                            .map(|value| format!("data: {value}\n\n"))
                            .collect::<String>(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
                    response.len()
                );
                let _ = socket.write_all(response.as_bytes());
            }
        });
        Self {
            address,
            stop,
            deleted,
            requests,
            worker: Some(worker),
        }
    }
}

impl Drop for ModelServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap();
    }
}

fn model(slug: &str, hash: &str) -> Value {
    json!({"slug":slug,"display_name":slug,"description":"Local synthetic model",
        "base_instructions":"Reply with the requested fixture tokens. Do not use tools.",
        "supported_reasoning_levels":[{"effort":"low","description":"Low"}],
        "default_reasoning_level":"low","shell_type":"shell_command","visibility":"list",
        "supported_in_api":true,"priority":1,"support_verbosity":false,
        "truncation_policy":{"mode":"bytes","limit":10000},"experimental_supported_tools":[],
        "context_window":272000,"auto_compact_token_limit":244800,"comp_hash":hash,
        "input_modalities":["text"]})
}

fn collect(runtime: &ChatRuntime) -> (String, Vec<String>, Vec<String>) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut native_id = String::new();
    let mut texts = Vec::new();
    let mut notices = Vec::new();
    loop {
        assert!(
            Instant::now() < deadline,
            "model-switch runtime did not finish"
        );
        match runtime.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::NativeId(id)) => {
                assert!(
                    native_id.is_empty() || native_id == id,
                    "recovery changed native identity"
                );
                native_id = id;
            }
            Ok(Event::Text { text, .. }) => texts.push(text),
            Ok(Event::Notice(notice)) => notices.push(notice),
            Ok(Event::Failure(failure)) => panic!("unexpected visible failure: {failure:?}"),
            Ok(Event::Approval(_)) => panic!("synthetic model requested approval"),
            Ok(Event::Finished { error, cancelled }) => {
                assert!(!cancelled);
                assert!(error.is_none(), "{error:?}");
                return (native_id, texts, notices);
            }
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(error) => panic!("missing completion: {error:?}"),
        }
    }
}

fn saved_prompt_count(path: &std::path::Path) -> usize {
    std::fs::read_dir(path)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() {
                saved_prompt_count(&path)
            } else if path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
            {
                std::fs::read_to_string(path)
                    .unwrap()
                    .lines()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .filter(|item| {
                        item["type"] == "response_item"
                            && item["payload"]["type"] == "message"
                            && item["payload"]["role"] == "user"
                            && item["payload"]["content"]
                                .as_array()
                                .is_some_and(|content| {
                                    content.iter().any(|part| part["text"] == PROMPT)
                                })
                    })
                    .count()
            } else {
                0
            }
        })
        .sum()
}

#[test]
#[ignore = "requires CONDUIT_CODEX_EXE; uses only an isolated local model stub"]
fn installed_codex_recovers_removed_model_without_duplicate_input() {
    let _locale = crate::test_support::chinese();
    let executable = PathBuf::from(
        std::env::var_os("CONDUIT_CODEX_EXE")
            .expect("set the absolute native Codex executable path"),
    );
    assert!(executable.is_absolute() && executable.is_file());
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target/model-switch-native")
        .join(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                .to_string(),
        );
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let catalog = home.join("catalog.json");
    std::fs::write(
        &catalog,
        json!({"models":[model(OLD,"old-format"),model(NEW,"new-format")]}).to_string(),
    )
    .unwrap();
    let server = ModelServer::start();
    let mut route = crate::providers::RuntimeRoute::endpoint(
        Provider::Codex,
        "local fixture",
        &server.address,
        Some("fixture-key".into()),
    );
    route
        .env
        .insert("CODEX_HOME".into(), home.to_string_lossy().into_owned());
    route
        .config
        .insert("model_catalog_json".into(), json!(catalog));
    for feature in [
        "responses_websockets_v2",
        "shell_tool",
        "hooks",
        "multi_agent",
    ] {
        route
            .config
            .insert(format!("features.{feature}"), json!(false));
    }
    let launch = |native_id, model: &str, prompt: &str| {
        ChatRuntime::start_request(StartRequest {
            intent: Default::default(),
            provider: Provider::Codex,
            executable: executable.clone(),
            cwd: root.clone(),
            additional_directories: Vec::new(),
            design_confined: false,
            prompt: prompt.into(),
            native_id,
            model: Some(model.into()),
            permission: PermissionLevel::ReadOnly,
            tool_policy: Default::default(),
            effort: crate::providers::ReasoningEffort::Low,
            route: route.clone(),
        })
    };
    let seed = launch(None, OLD, "Remember TOKEN_OLD_HISTORY. Do not use tools.");
    let (native_id, _, _) = collect(&seed);
    server.deleted.store(true, Ordering::Release);
    std::fs::write(
        &catalog,
        json!({"models":[model(NEW,"new-format")]}).to_string(),
    )
    .unwrap();
    let switched = launch(Some(native_id.clone()), NEW, PROMPT);
    let (resumed, texts, notices) = collect(&switched);
    assert_eq!(resumed, native_id);
    assert!(texts.iter().any(|text| text.contains("TOKEN_OLD_HISTORY")));
    assert!(
        notices
            .iter()
            .any(|notice| notice == &conduit::i18n::text("protocol.recovering_model_switch"))
    );
    let requests = server.requests.lock().unwrap();
    std::fs::write(
        root.join("requests.json"),
        serde_json::to_string_pretty(&*requests).unwrap(),
    )
    .unwrap();
    assert_eq!(
        requests
            .iter()
            .map(|request| request["model"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![OLD, OLD, NEW, NEW]
    );
    assert!(
        requests.last().unwrap()["input"]
            .to_string()
            .contains("TOKEN_OLD_HISTORY")
    );
    assert_eq!(
        requests.last().unwrap()["input"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| item["role"] == "user"
                && item["content"]
                    .as_array()
                    .is_some_and(|content| content.iter().any(|part| part["text"] == PROMPT)))
            .count(),
        1,
        "the resumed model request must contain the original input exactly once"
    );
    assert_eq!(
        saved_prompt_count(&home.join("sessions")),
        1,
        "recovery must not duplicate the saved prompt"
    );
    println!("model-switch artifacts: {}", root.display());
}
