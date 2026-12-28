use super::*;
use crate::domain::Provider;
use std::fs;

pub(super) fn request() -> AdapterRequest {
    let mut route = RuntimeRoute::default();
    route.env.insert(
        "GEMINI_CLI_HOME".into(),
        std::env::temp_dir()
            .join("conduit-gemini-missing-home-fixture")
            .to_string_lossy()
            .into_owned(),
    );
    // Fixture launch must not depend on machine-wide Gemini settings.
    route.env.insert(
        "GEMINI_CLI_SYSTEM_SETTINGS_PATH".into(),
        std::env::temp_dir()
            .join("conduit-gemini-missing-system-fixture/settings.json")
            .to_string_lossy()
            .into_owned(),
    );
    AdapterRequest {
        intent: Default::default(),
        cwd: std::env::temp_dir(),
        additional_directories: Vec::new(),
        design_confined: false,
        prompt: "hello".into(),
        native_id: None,
        model: None,
        permission: PermissionLevel::WorkspaceWrite,
        tool_policy: Default::default(),
        effort: ReasoningEffort::Default,
        route,
        text_only: false,
    }
}
fn init() -> Value {
    json!({"id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"gemini-cli","version":"0.71.1"},"agentCapabilities":{"loadSession":true}}})
}

#[test]
fn compact_is_unavailable_and_discovery_never_sends_a_prompt() {
    let _locale = crate::test_support::chinese();
    let descriptor = (COMMAND_SOURCE.builtins)().remove(0);
    assert!(descriptor.unavailable.is_some());
    let mut req = request();
    req.intent = crate::commands::RequestIntent::Discover;
    let mut adapter = GeminiAdapter::new(req);
    adapter.launch().unwrap();
    adapter.accept(init());
    let mut step = adapter.accept(session(false));
    for _ in 0..8 {
        assert!(
            !step
                .events
                .iter()
                .any(|event| matches!(event, Event::NativeId(_)))
        );
        if step.done {
            break;
        }
        assert_eq!(step.writes.len(), 1);
        let message = &step.writes[0];
        assert_ne!(message["method"], "session/prompt");
        step = adapter.accept(json!({"id":message["id"],"result":{}}));
    }
    assert!(step.done && step.error.is_none() && step.writes.is_empty());
    assert!(step.events.iter().any(|event| matches!(event, Event::CommandCatalog(Ok(items)) if items == &vec![descriptor.clone()])));
}
fn session(resume: bool) -> Value {
    let mut result = json!({"modes":{"availableModes":[{"id":"default"},{"id":"yolo"}]},
        "models":{"currentModelId":"auto","availableModels":[{"modelId":"auto","name":"Automatic"},{"modelId":"test-model","name":"Test"}]}});
    if !resume {
        result["sessionId"] = json!("original");
    }
    json!({"id":2,"result":result})
}
fn notification(session: &str, update: Value) -> Value {
    json!({"method":"session/update","params":{"sessionId":session,"update":update}})
}
fn permission(session: &str) -> Value {
    json!({"id":"permission-7","method":"session/request_permission","params":{"sessionId":session,
        "toolCall":{"toolCallId":"tool-1","title":"Edit file","kind":"edit"},
        "options":[{"optionId":"yes-7","kind":"allow_once"},{"optionId":"no-7","kind":"reject_once"}]}})
}
fn ready(req: AdapterRequest) -> (GeminiAdapter, Vec<Value>) {
    let resume = req.native_id.is_some();
    let mut adapter = GeminiAdapter::new(req);
    adapter.launch().unwrap();
    let mut writes = adapter.accept(init()).writes;
    let replay = notification(
        "original",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old history"}}),
    );
    assert!(adapter.accept(replay).events.is_empty());
    let mut step = adapter.accept(session(resume));
    loop {
        assert!(step.error.is_none(), "{:?}", step.error);
        let message = step.writes[0].clone();
        writes.push(message.clone());
        if message["method"] == "session/prompt" {
            assert!(
                step.events
                    .iter()
                    .any(|event| matches!(event, Event::NativeId(id) if id == "original"))
            );
            break;
        }
        assert!(
            !step
                .events
                .iter()
                .any(|event| matches!(event, Event::NativeId(_)))
        );
        step = adapter.accept(json!({"id":message["id"],"result":{}}));
    }
    (adapter, writes)
}

#[test]
fn new_and_restored_sessions_negotiate_mode_model_and_suppress_replay() {
    for resume in [false, true] {
        let mut req = request();
        req.native_id = resume.then(|| "original".into());
        req.model = Some("test-model".into());
        let (adapter, writes) = ready(req);
        assert_eq!(
            writes[0]["method"],
            if resume {
                "session/load"
            } else {
                "session/new"
            }
        );
        assert_eq!(
            writes[0]["params"]["cwd"],
            crate::child::normalized_dir(&std::env::temp_dir())
                .to_string_lossy()
                .as_ref()
        );
        assert_eq!(writes[1]["method"], "session/set_mode");
        assert_eq!(writes[2]["params"]["modelId"], "test-model");
        assert_eq!(
            writes[3]["params"]["prompt"],
            json!([{"type":"text","text":"hello"}])
        );
        assert_eq!(adapter.session.as_deref(), Some("original"));
        assert_eq!(adapter.settings.models().len(), 2);
        assert!(adapter.settings.variants().is_empty());
        assert!(!adapter.startup_pending());
    }
}

#[test]
fn untrusted_folder_does_not_publish_a_session_or_forward_private_details() {
    let _locale = crate::test_support::chinese();
    let mut req = request();
    req.permission = PermissionLevel::FullAccess;
    let mut adapter = GeminiAdapter::new(req);
    adapter.accept(init());
    let setup = adapter.accept(session(false));
    assert_eq!(setup.writes[0]["params"]["modeId"], "yolo");
    assert!(
        !setup
            .events
            .iter()
            .any(|event| matches!(event, Event::NativeId(_)))
    );
    let failure = adapter.accept(json!({"id":3,"error":{"code":-32603,"message":"Internal error",
        "data":{"details":"Cannot enable privileged approval modes in an untrusted folder. private detail"}}}));
    assert!(failure.done && failure.writes.is_empty() && failure.events.is_empty());
    assert_eq!(
        failure.error.unwrap(),
        conduit::i18n::text("gemini.untrusted_folder")
    );
}

#[test]
fn model_failure_and_startup_cancellation_leave_no_native_id() {
    for cancel in [false, true] {
        let mut req = request();
        req.model = Some("test-model".into());
        let mut adapter = GeminiAdapter::new(req);
        adapter.accept(init());
        for step in [
            adapter.accept(session(false)),
            adapter.accept(json!({"id":3,"result":{}})),
        ] {
            assert!(
                !step
                    .events
                    .iter()
                    .any(|event| matches!(event, Event::NativeId(_)))
            );
        }
        if cancel {
            assert_eq!(
                adapter.cancel_message().unwrap()["params"]["sessionId"],
                "original"
            );
        }
        let step =
            adapter.accept(json!({"id":4,"error":{"code":-32603,"message":"private detail"}}));
        assert!(step.done && step.writes.is_empty() && step.events.is_empty());
        assert_eq!(
            step.error,
            (!cancel).then(|| conduit::i18n::text("gemini.request_failed"))
        );
    }
}

#[test]
fn invalid_handshake_failed_restore_and_mismatched_session_never_send_prompt() {
    for response in [
        json!({"id":1,"result":{}}),
        json!({"id":1,"result":{"protocolVersion":2,"agentInfo":{"name":"gemini-cli"}}}),
    ] {
        let mut adapter = GeminiAdapter::new(request());
        let step = adapter.accept(response);
        assert!(step.done && step.error.is_some() && step.writes.is_empty());
    }
    for response in [
        json!({"id":2,"error":{"code":-32603,"message":"secret credential"}}),
        json!({"id":2,"result":{"sessionId":"different"}}),
    ] {
        let mut req = request();
        req.native_id = Some("original".into());
        let mut adapter = GeminiAdapter::new(req);
        adapter.accept(init());
        let step = adapter.accept(response);
        assert!(step.done && step.writes.is_empty());
        assert!(!step.error.unwrap().contains("secret credential"));
    }
}

#[test]
fn permission_responses_use_advertised_one_time_ids_and_cancel_revokes_grants() {
    let (mut adapter, _) = ready(request());
    let step = adapter.accept(permission("original"));
    let Event::Approval(approval) = &step.events[0] else {
        panic!("approval missing")
    };
    assert_eq!(approval.kind, ApprovalKind::GeminiTool);
    assert_eq!(adapter.automatic_approval(approval), None);
    assert_eq!(
        adapter.approval_response(approval, true)["result"]["outcome"]["optionId"],
        "yes-7"
    );
    assert_eq!(
        adapter.approval_response(approval, false)["result"]["outcome"]["optionId"],
        "no-7"
    );
    let foreign = adapter.accept(permission("other"));
    assert!(foreign.events.is_empty());
    assert_eq!(foreign.writes[0]["result"]["outcome"]["optionId"], "no-7");
    let mut always = approval.clone();
    always.input["options"] = json!([{"kind":"allow_always","optionId":"persistent"}]);
    assert_eq!(
        adapter.approval_response(&always, true)["result"]["outcome"]["outcome"],
        "cancelled"
    );
    assert_eq!(
        adapter.cancel_message().unwrap()["method"],
        "session/cancel"
    );
    assert_eq!(adapter.automatic_approval(approval), Some(false));
    assert_eq!(
        adapter.approval_response(approval, true)["result"]["outcome"]["optionId"],
        "no-7"
    );
}

#[test]
fn cancellation_during_startup_does_not_start_a_turn() {
    let mut adapter = GeminiAdapter::new(request());
    assert!(adapter.cancel_message().is_none());
    let step = adapter.accept(init());
    assert!(step.done && step.writes.is_empty());
}

#[test]
fn launch_preserves_auth_home_and_uses_native_policy_until_drop() {
    let mut req = request();
    req.prompt = "private prompt".into();
    req.route
        .env
        .insert("PRIVATE_TOKEN".into(), "private secret".into());
    let original_environment = req.route.env.clone();
    let mut adapter = GeminiAdapter::new(req);
    let launch = adapter.launch().unwrap();
    assert_eq!(launch.args[..3], ["--acp", "--approval-mode", "default"]);
    assert!(!launch.args.join(" ").contains("private"));
    assert_eq!(launch.environment, original_environment);
    let InitialInput::Json(init) = launch.input else {
        panic!("expected JSON handshake")
    };
    assert_eq!(init["params"]["clientCapabilities"]["terminal"], false);
    let policy = PathBuf::from(&launch.args[4]);
    assert!(fs::read_to_string(&policy).unwrap().contains("ask_user"));
    assert_eq!(launch.args[3], "--admin-policy");
    assert!(
        launch
            .args
            .windows(2)
            .any(|w| w == ["--extensions", "none"])
    );
    drop(adapter);
    assert!(!policy.exists() && !policy.parent().unwrap().exists());
}

#[test]
fn restricted_policies_keep_reads_and_block_mutating_tools_even_after_elevation() {
    for (text_only, automation) in [(false, false), (false, true), (true, false)] {
        let mut req = request();
        req.permission = if automation {
            PermissionLevel::FullAccess
        } else {
            PermissionLevel::ReadOnly
        };
        req.tool_policy = if automation {
            ToolPolicy::Automation
        } else {
            ToolPolicy::default()
        };
        req.text_only = text_only;
        let (mut adapter, _) = ready(req);
        let run = adapter.config.as_ref().unwrap();
        let policy = fs::read_to_string(&run.args[1]).unwrap();
        let parsed: toml::Value = policy.parse().unwrap();
        let rules = parsed["rule"].as_array().unwrap();
        assert_eq!(rules[0]["toolName"].as_str(), Some("*"));
        assert_eq!(rules[0]["decision"].as_str(), Some("deny"));
        assert_eq!(rules.len(), if text_only { 1 } else { 5 });
        if !text_only {
            for name in config::READ_TOOLS {
                assert!(rules.iter().any(|r| r["toolName"].as_str() == Some(name)
                    && r["decision"].as_str() == Some("allow")));
            }
        }
        assert!(run.args.iter().any(|a| a == "--allowed-mcp-server-names"));
        adapter.enable_full_access();
        let step = adapter.accept(permission("original"));
        let Event::Approval(approval) = &step.events[0] else {
            panic!("missing approval")
        };
        assert_eq!(adapter.automatic_approval(approval), Some(false));
        assert_eq!(
            adapter.approval_response(approval, true)["result"]["outcome"]["optionId"],
            "no-7"
        );
    }
}

#[test]
fn messages_tools_usage_and_unsupported_requests_have_stable_events() {
    let (mut adapter, writes) = ready(request());
    let update = |u| notification("original", u);
    assert!(!adapter.accept(update(json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"thinking"}}))).events.is_empty());
    let step = adapter.accept(update(
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}),
    ));
    assert!(
        step.events
            .iter()
            .any(|e| matches!(e,Event::Delta{text,..} if text=="answer"))
    );
    adapter.accept(update(json!({"sessionUpdate":"tool_call","toolCallId":"t","title":"Read file","kind":"read","rawInput":{"path":"a.txt"}})));
    let step = adapter.accept(update(json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"completed","content":[{"type":"content","content":{"type":"image","data":"SECRET_MEDIA"}}],"_meta":{"secret":"SECRET_META"}})));
    assert!(step.events.iter().any(|e| matches!(e,Event::Tool{title,detail,..} if title=="Read file" && !detail.contains("SECRET"))));
    let step = adapter.accept(json!({"id":"reverse","method":"terminal/create","params":{}}));
    assert_eq!(step.writes[0]["error"]["code"], -32601);
    adapter.accept(update(
        json!({"sessionUpdate":"usage_update","size":1000,"used":100}),
    ));
    let step = adapter.accept(json!({"id":writes.last().unwrap()["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":0,"outputTokens":10,"totalTokens":10}}}));
    assert!(step.done && step.error.is_none());
    assert!(step.events.iter().any(|e| matches!(e,Event::Usage(u) if u.input_tokens_known && u.output_tokens_known && u.output_tokens==10 && u.context_tokens==Some(100) && u.context_window==1000 && u.cache_write_input_tokens==Some(0))));
    let (mut adapter, writes) = ready(request());
    let step = adapter
        .accept(json!({"id":writes.last().unwrap()["id"],"result":{"stopReason":"max_tokens","usage":{"inputTokens":8,"outputTokens":5}}}));
    assert!(step.done && step.error.is_some());
    assert!(
        step.events
            .iter()
            .any(|e| matches!(e, Event::Usage(u) if u.input_tokens==8 && u.output_tokens==5))
    );
}

#[test]
fn retry_diagnostics_are_activity_instead_of_reasoning_including_text_only_runs() {
    let _locale = crate::test_support::chinese();
    for text_only in [false, true] {
        let mut req = request();
        req.text_only = text_only;
        let (mut adapter, _) = ready(req);
        for attempt in [1, 2, 10] {
            let diagnostic = format!(
                "[Retry {attempt}/10] {{\"error\":{{\"message\":\"<html>502 Bad gateway {} </html>\"}}}}. Retrying in 2s...",
                "PRIVATE_RESPONSE".repeat(3000)
            );
            let step = adapter.accept(notification(
                "original",
                json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":diagnostic}}),
            ));
            assert!(!step.done && step.error.is_none() && step.writes.is_empty());
            assert!(matches!(&step.events[..], [Event::Activity(text)]
                if text == &conduit::i18n::format("failure.retrying_attempt", &[("current", attempt.to_string()), ("total", "10".into())])));
        }
        let step = adapter.accept(notification(
            "original",
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"recovered answer"}}),
        ));
        assert!(
            matches!(&step.events[..], [Event::Delta {text, ..}] if text == "recovered answer")
        );
    }
}

#[test]
fn retry_reset_replaces_the_partial_reply_and_following_chunks_keep_its_key() {
    let (mut adapter, writes) = ready(request());
    let step = adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"abandoned partial answer"}}),
    ));
    let Event::Delta { key: original, .. } = &step.events[0] else {
        panic!("partial reply missing")
    };
    for _ in 0..2 {
        let step = adapter.accept(notification(
            "original",
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"_[Stream interrupted. Retrying response...]_"},"_meta":{"retry":true}}),
        ));
        assert!(matches!(&step.events[..], [Event::Activity(_)]));
    }
    adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"real reasoning after retry"}}),
    ));
    let step = adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"replacement"},"_meta":{"retry":true,"reset":true}}),
    ));
    assert!(step.events.iter().any(
        |event| matches!(event, Event::Text {key, text} if key == original && text == "replacement")
    ));
    let step = adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" continued"}}),
    ));
    assert!(
        matches!(&step.events[..], [Event::Delta {key, text}] if key == original && text == " continued")
    );
    let step = adapter
        .accept(json!({"id":writes.last().unwrap()["id"],"result":{"stopReason":"end_turn"}}));
    assert!(step.done && step.error.is_none());
}

#[test]
fn retry_activity_finishes_real_reasoning_and_preserves_ordinary_content() {
    let (mut adapter, _) = ready(request());
    let thought = |text: &str| {
        notification(
            "original",
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":text}}),
        )
    };
    adapter.accept(thought("real reasoning"));
    let retry = "[Retry 1/10] HTTP 502. Retrying in 1s...";
    let step = adapter.accept(thought(retry));
    assert!(
        matches!(&step.events[..], [Event::ReasoningSummary {text, snapshot:true, ..}, Event::Activity(_)] if text.is_empty())
    );
    for text in [
        "I will retry the search.",
        "[Retry 1/10] quoted example",
        "[Retry 0/10] HTTP 502. Retrying in 1s...",
        "[Retry 11/10] HTTP 502. Retrying in 1s...",
        "[Retry 1/10] HTTP 502. Retrying in soon...",
    ] {
        let step = adapter.accept(thought(text));
        assert!(
            matches!(&step.events[..], [Event::ReasoningSummary {text: actual, snapshot:false, ..}] if actual == text)
        );
    }
    let step = adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":retry}}),
    ));
    assert!(
        step.events
            .iter()
            .any(|event| matches!(event, Event::Delta {text, ..} if text == retry))
    );
    let wrong_session = notification(
        "other",
        json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":retry}}),
    );
    assert!(adapter.accept(wrong_session).events.is_empty());
    adapter.cancel_message();
    assert!(adapter.accept(thought(retry)).events.is_empty());
}

#[test]
fn command_and_unsupported_route_inputs_are_rejected_before_launch() {
    for prompt in [" /help", "$danger"] {
        let mut req = request();
        req.prompt = prompt.into();
        assert!(GeminiAdapter::new(req).launch().is_err());
    }
    let mut req = request();
    req.route.config.insert("unsupported".into(), json!(true));
    assert!(GeminiAdapter::new(req).launch().is_err());
    let mut req = request();
    req.native_id = Some("../escape".into());
    assert!(GeminiAdapter::new(req).launch().is_err());
}

#[test]
fn service_models_are_selected_without_replacing_the_native_catalog() {
    let mut req = request();
    req.route
        .config
        .insert("gemini_service".into(), json!(true));
    req.route.default_model = Some("vendor-gemini-custom".into());
    let mut adapter = GeminiAdapter::new(req);
    adapter.accept(init());
    let step = adapter.accept(session(false));
    assert!(!step.events.iter().any(|e| matches!(e, Event::AcpConfig(_))));
    let step = adapter.accept(json!({"id":3,"result":{}}));
    assert_eq!(step.writes[0]["method"], "session/set_model");
    assert_eq!(step.writes[0]["params"]["modelId"], "vendor-gemini-custom");
    let mut req = request();
    req.model = Some("vendor-gemini-custom".into());
    let mut adapter = GeminiAdapter::new(req);
    adapter.accept(init());
    adapter.accept(session(false));
    let step = adapter.accept(json!({"id":3,"result":{}}));
    assert!(step.done && step.error.is_some() && step.writes.is_empty());
    let mut req = request();
    req.route = RuntimeRoute::endpoint(Provider::Gemini, "empty", "https://example.invalid", None);
    assert!(GeminiAdapter::new(req).launch().is_err());
}
