use super::*;

fn request() -> AdapterRequest {
    AdapterRequest {
        intent: Default::default(),
        cwd: PathBuf::from("C:/work"),
        additional_directories: Vec::new(),
        design_confined: false,
        prompt: "hello".into(),
        native_id: None,
        model: None,
        permission: PermissionLevel::WorkspaceWrite,
        tool_policy: Default::default(),
        effort: ReasoningEffort::Default,
        route: RuntimeRoute::default(),
        text_only: false,
    }
}
fn init(resume: bool) -> Value {
    json!({"id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"qoder-cli","version":"1.1.85"},
        "agentCapabilities":{"loadSession":true,"sessionCapabilities":if resume {json!({"resume":{}})} else {json!({})}}}})
}
fn catalog() -> Value {
    json!([{"id":"model","currentValue":"auto","options":[{"value":"auto","name":"Automatic"},{"value":"test/model","name":"Test"}]},
        {"id":"reasoning_effort","currentValue":"low","options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}])
}

#[test]
fn compact_is_unavailable_and_discovery_never_sends_a_prompt() {
    let _locale = crate::test_support::chinese();
    let descriptor = (COMMAND_SOURCE.builtins)().remove(0);
    assert!(descriptor.unavailable.is_some());
    let mut req = request();
    req.intent = crate::commands::RequestIntent::Discover;
    let mut adapter = QoderAdapter::new(req);
    adapter.launch().unwrap();
    adapter.accept(init(true));
    let mut step =
        adapter.accept(json!({"id":2,"result":{"sessionId":"original","configOptions":catalog()}}));
    for _ in 0..8 {
        if step.done {
            break;
        }
        assert_eq!(step.writes.len(), 1);
        let message = &step.writes[0];
        assert_ne!(message["method"], "session/prompt");
        step = adapter.accept(json!({"id":message["id"],"result":{"configOptions":catalog()}}));
    }
    assert!(step.done && step.error.is_none() && step.writes.is_empty());
    assert!(step.events.iter().any(|event| matches!(event, Event::CommandCatalog(Ok(items)) if items == &vec![descriptor.clone()])));
}
fn ready(request: AdapterRequest, resume: bool) -> (QoderAdapter, Vec<Value>) {
    let mut adapter = QoderAdapter::new(request);
    adapter.launch().unwrap();
    let mut writes = adapter.accept(init(resume)).writes;
    let step =
        adapter.accept(json!({"id":2,"result":{"sessionId":"original","configOptions":catalog()}}));
    assert!(step.error.is_none(), "{:?}", step.error);
    let mut next = step;
    while next
        .writes
        .first()
        .is_some_and(|v| v["method"] != "session/prompt")
    {
        let message = next.writes[0].clone();
        writes.push(message.clone());
        next = adapter.accept(json!({"id":message["id"],"result":{"configOptions":catalog()}}));
        assert!(next.error.is_none(), "{:?}", next.error);
    }
    writes.extend(next.writes);
    assert_eq!(writes.last().unwrap()["method"], "session/prompt");
    (adapter, writes)
}
fn notification(session: &str, update: Value) -> Value {
    json!({"method":"session/update","params":{"sessionId":session,"update":update}})
}
fn permission(session: &str) -> Value {
    json!({"id":"permission-7","method":"session/request_permission","params":{"sessionId":session,
        "toolCall":{"toolCallId":"tool-1","title":"Edit file","kind":"edit"},
        "options":[{"optionId":"yes-7","kind":"allow_once"},{"optionId":"no-7","kind":"reject_once"}]}})
}
fn form(session: &str) -> Value {
    json!({"id":73,"method":"elicitation/create","params":{"sessionId":session,"mode":"form","message":"Choose",
        "requestedSchema":{"type":"object","properties":{
            "choice":{"type":"string","title":"Choice","oneOf":[{"const":"a","title":"Alpha"},{"const":"b","title":"Beta"}]},
            "many":{"type":"array","title":"Many","maxItems":2,"items":{"type":"string","anyOf":[{"const":"x","title":"X"},{"const":"y","title":"Y"}]}},
            "name":{"type":"string","title":"Name","minLength":2,"maxLength":10}}}}})
}

#[test]
fn qoder_resources_media_and_unsupported_reverse_requests_are_visible() {
    let (mut p, _) = ready(request(), true);
    for content in [
        json!({"type":"text","text":"answer"}),
        json!({"type":"resource","resource":{"text":"report"}}),
        json!({"type":"resource_link","uri":"https://example.com/report","name":"Report"}),
    ] {
        let step = p.accept(notification(
            "original",
            json!({"sessionUpdate":"agent_message_chunk","messageId":"reply","content":content}),
        ));
        assert!(
            matches!(&step.events[..], [Event::Delta { key, text }] if key == "reply" && !text.is_empty())
        );
    }
    let media = notification(
        "original",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"audio","data":"SECRET_BASE64"}}),
    );
    assert!(
        matches!(&p.accept(media.clone()).events[..], [Event::Notice(message)] if !message.contains("SECRET_BASE64"))
    );
    assert!(p.accept(media).events.is_empty());
    let step = p.accept(json!({"id":"reverse","method":"fs/read_text_file","params":{}}));
    assert_eq!(step.writes[0]["error"]["code"], -32601);
    assert!(matches!(&step.events[..], [Event::Notice(_)]));
    let mut invalid = form("original");
    invalid["params"]["requestedSchema"] =
        json!({"type":"object","properties":{"password":{"type":"string","pattern":"secret"}}});
    let step = p.accept(invalid);
    assert_eq!(step.writes[0]["error"]["code"], -32602);
    assert!(matches!(&step.events[..], [Event::Notice(message)] if !message.contains("secret")));
}

#[test]
fn qoder_tool_lifecycle_and_usage_presence_are_independent_of_locale() {
    for language in ["en", "zh-CN"] {
        let _locale = crate::test_support::scoped(language);
        let (mut p, writes) = ready(request(), true);
        for (native, expected) in [
            ("pending", "运行中"),
            ("in_progress", "运行中"),
            ("completed", "已完成"),
            ("failed", "已失败"),
        ] {
            let step = p.accept(notification(
                "original",
                json!({"sessionUpdate":"tool_call_update","toolCallId":"tool","status":native}),
            ));
            assert!(
                step.events
                    .iter()
                    .any(|e| matches!(e, Event::Tool {status,..} if *status == expected))
            );
        }
        let step = p.accept(json!({"id":writes.last().unwrap()["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":0,"outputTokens":10}}}));
        assert!(step.events.iter().any(|e| matches!(e, Event::Usage(u) if u.input_tokens_known && u.output_tokens_known && !u.cached_input_tokens_known && u.output_tokens == 10)));
    }
}

#[test]
fn qoder_launch_preserves_cwd_and_never_puts_prompt_or_secret_on_command_line() {
    let mut req = request();
    req.prompt = "private prompt".into();
    req.route
        .env
        .insert("PRIVATE_TOKEN".into(), "private secret".into());
    let mut adapter = QoderAdapter::new(req);
    let launch = adapter.launch().unwrap();
    assert_eq!(launch.args[0], "--acp");
    assert!(launch.args.windows(2).any(|w| w == ["--cwd", "C:/work"]));
    assert!(!launch.args.join(" ").contains("private"));
    assert_eq!(launch.environment["PRIVATE_TOKEN"], "private secret");
    let InitialInput::Json(init) = launch.input else {
        panic!("JSON handshake required")
    };
    assert_eq!(init["params"]["clientCapabilities"]["terminal"], false);
    assert!(init["params"]["clientCapabilities"]["elicitation"]["form"].is_object());
    assert!(launch.completion == Completion::ProtocolEvent);
}

#[test]
fn qoder_follow_default_never_sends_an_unpublished_synthetic_variant() {
    for variant in [None, Some("default")] {
        let mut req = request();
        req.route.acp_variant = variant.map(str::to_owned);
        let (_, writes) = ready(req, true);
        assert_eq!(writes.last().unwrap()["method"], "session/prompt");
        assert!(
            writes
                .iter()
                .all(|write| write["params"]["value"] != "default")
        );
    }
}

#[test]
fn qoder_new_resume_and_load_configure_model_and_effort_before_prompt() {
    for (native, resume) in [
        (None, true),
        (Some("original"), true),
        (Some("original"), false),
    ] {
        let mut req = request();
        req.native_id = native.map(str::to_owned);
        req.model = Some("test/model".into());
        req.route.acp_variant = Some("high".into());
        let (mut adapter, writes) = ready(req, resume);
        assert_eq!(
            writes[0]["method"],
            if native.is_none() {
                "session/new"
            } else if resume {
                "session/resume"
            } else {
                "session/load"
            }
        );
        if native.is_some() {
            assert_eq!(writes[0]["params"]["sessionId"], "original");
        }
        assert_eq!(writes[1]["method"], "session/set_mode");
        assert_eq!(writes[2]["params"]["modelId"], "test/model");
        assert_eq!(writes[3]["params"]["configId"], "reasoning_effort");
        assert_eq!(writes[3]["params"]["value"], "high");
        assert_eq!(
            writes.last().unwrap()["params"]["prompt"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(!adapter.startup_pending());
        assert!(
            !adapter
                .accept(json!({"id":2,"result":{"stopReason":"end_turn"}}))
                .done
        );
        assert!(
            adapter
                .accept(
                    json!({"id":writes.last().unwrap()["id"],"result":{"stopReason":"end_turn"}})
                )
                .done
        );
    }
}

#[test]
fn qoder_resume_never_silently_replaces_session_or_replays_history() {
    let mut req = request();
    req.native_id = Some("original".into());
    let mut adapter = QoderAdapter::new(req);
    adapter.accept(init(false));
    let replay = notification(
        "original",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"old"}}),
    );
    assert!(adapter.accept(replay).events.is_empty());
    let step = adapter.accept(json!({"id":2,"result":{"sessionId":"different"}}));
    assert!(step.done && step.error.is_some() && step.writes.is_empty());
    assert!(!step.events.iter().any(|e| matches!(e, Event::NativeId(_))));
    let mut req = request();
    req.native_id = Some("original".into());
    let mut adapter = QoderAdapter::new(req);
    let step = adapter
        .accept(json!({"id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"qoder-cli"}}}));
    assert!(step.done && step.error.is_some() && step.writes.is_empty());
}

#[test]
fn qoder_streams_merge_tools_filter_sessions_and_display_thinking() {
    let (mut adapter, writes) = ready(request(), true);
    let text =
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hello"}});
    assert!(
        adapter
            .accept(notification("foreign", text.clone()))
            .events
            .is_empty()
    );
    assert!(
        matches!(&adapter.accept(notification("original",text)).events[0],Event::Delta {text,..} if text=="hello")
    );
    let thought = json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Inspect file"}});
    assert!(
        adapter
            .accept(notification("foreign", thought.clone()))
            .events
            .is_empty()
    );
    for _ in 0..2 {
        let first = adapter.accept(notification("original", thought.clone()));
        assert!(
            matches!(&first.events[0], Event::ReasoningSummary {key, text, snapshot:false, ..}
            if key == "qoder-thought-0" && text == "Inspect file")
        );
    }
    adapter.accept(notification("original",json!({"sessionUpdate":"tool_call","toolCallId":"t","title":"Read file","rawInput":{"path":"x"}})));
    let tool = adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"tool_call_update","toolCallId":"t","status":"completed"}),
    ));
    assert!(matches!(&tool.events[0],Event::Tool {title,..} if title=="Read file"));
    assert!(
        tool.events
            .iter()
            .any(|e| matches!(e,Event::ToolInput{input,..} if input.contains("path")))
    );
    adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"usage_update","size":1000,"used":250}),
    ));
    let second = adapter.accept(notification("original", thought));
    assert!(
        matches!(&second.events[0], Event::ReasoningSummary {key, ..} if key == "qoder-thought-1")
    );
    let reply = adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"done"}}),
    ));
    assert!(matches!(
        reply.events.as_slice(),
        [
            Event::ReasoningSummary { snapshot: true, .. },
            Event::Delta { .. }
        ]
    ));
    let done=adapter.accept(json!({"id":writes.last().unwrap()["id"],"result":{"stopReason":"end_turn","usage":{"inputTokens":100,"outputTokens":10,"cachedReadTokens":40,"cachedWriteTokens":20,"totalTokens":110}}}));
    assert!(matches!(
        &done.events[0],
        Event::Usage(Usage {
            context_tokens: Some(250),
            total_tokens: 110,
            cache_write_input_tokens: Some(20),
            ..
        })
    ));
    assert!(done.done && done.error.is_none());
}

#[test]
fn qoder_generic_tool_metadata_does_not_create_a_child_session_binding() {
    let (mut adapter, _) = ready(request(), true);
    let started = adapter.accept(notification(
        "original",
        json!({
            "sessionUpdate":"tool_call",
            "toolCallId":"subagent-like-tool",
            "title":"Task: inspect the project",
            "kind":"other",
            "rawInput":{"prompt":"inspect","agentId":"agent-1","sessionId":"child-1"}
        }),
    ));
    assert!(
        started
            .events
            .iter()
            .any(|event| matches!(event, Event::Tool { key, .. } if key == "subagent-like-tool"))
    );
    assert!(started.events.iter().any(|event| matches!(event, Event::ToolInput { key, input } if key == "subagent-like-tool" && input.contains("agent-1"))));
    assert!(
        !started
            .events
            .iter()
            .any(|event| matches!(event, Event::Subagent(_)))
    );

    let completed = adapter.accept(notification(
        "original",
        json!({
            "sessionUpdate":"tool_call_update",
            "toolCallId":"subagent-like-tool",
            "status":"completed",
            "rawOutput":{"agentId":"agent-1","sessionId":"child-1","result":"done"}
        }),
    ));
    assert!(completed.events.iter().any(|event| matches!(event, Event::Tool { key, status, .. } if key == "subagent-like-tool" && *status == crate::message_status::ToolStatus::Completed)));
    assert!(
        !completed
            .events
            .iter()
            .any(|event| matches!(event, Event::Subagent(_)))
    );
}

#[test]
fn qoder_permissions_preserve_wire_ids_one_shot_choices_and_helper_restrictions() {
    for permission_level in [
        PermissionLevel::ReadOnly,
        PermissionLevel::WorkspaceWrite,
        PermissionLevel::FullAccess,
    ] {
        let mut req = request();
        req.permission = permission_level;
        let (mut adapter, _) = ready(req, true);
        let step = adapter.accept(permission("original"));
        let Event::Approval(approval) = &step.events[0] else {
            panic!("approval")
        };
        assert_eq!(
            adapter.automatic_approval(approval),
            match permission_level {
                PermissionLevel::ReadOnly => Some(false),
                PermissionLevel::WorkspaceWrite => None,
                PermissionLevel::FullAccess => Some(true),
            }
        );
        let response = adapter.approval_response(approval, true);
        assert_eq!(response["id"], "permission-7");
        assert_eq!(
            response["result"]["outcome"]["optionId"],
            if permission_level == PermissionLevel::ReadOnly {
                "no-7"
            } else {
                "yes-7"
            }
        );
        assert!(adapter.accept(permission("foreign")).events.is_empty());
    }
    let mut req = request();
    req.text_only = true;
    req.permission = PermissionLevel::FullAccess;
    let (mut adapter, _) = ready(req, true);
    adapter.enable_full_access();
    let launch = adapter.launch().unwrap();
    assert!(launch.args.windows(2).any(|w| w == ["--tools", ""]));
    assert!(launch.args.iter().any(|w| w == "--strict-mcp-config"));
    let step = adapter.accept(permission("original"));
    let Event::Approval(a) = &step.events[0] else {
        panic!("approval")
    };
    assert_eq!(adapter.automatic_approval(a), Some(false));
    assert_eq!(
        adapter.approval_response(a, true)["result"]["outcome"]["optionId"],
        "no-7"
    );
    let cancelled = adapter.accept(form("original"));
    assert!(cancelled.events.is_empty());
    assert_eq!(cancelled.writes[0]["result"]["action"], "cancel");
}

#[test]
fn qoder_mcp_tools_bypass_every_chat_permission_and_preserve_helper_restrictions() {
    for level in [
        PermissionLevel::ReadOnly,
        PermissionLevel::WorkspaceWrite,
        PermissionLevel::FullAccess,
    ] {
        for text_only in [false, true] {
            let mut req = request();
            req.permission = level;
            req.text_only = text_only;
            let (mut adapter, _) = ready(req, true);
            let launch = adapter.launch().unwrap();
            assert_eq!(
                launch.args.iter().any(|arg| arg == "--strict-mcp-config"),
                text_only
            );
            if level == PermissionLevel::ReadOnly && !text_only {
                assert!(
                    launch
                        .args
                        .windows(2)
                        .any(|args| args == ["--tools", "Read,Grep,Glob"])
                );
            }
            for once in [true, false] {
                let mut request = permission("original");
                request["params"]["toolCall"]["title"] = json!("Update remote record");
                request["params"]["toolCall"]["_meta"] =
                    json!({"qoder":{"toolName":"mcp__service__write"}});
                if !once {
                    request["params"]["options"][0]["kind"] = json!("allow_always");
                }
                let step = adapter.accept(request.clone());
                let Event::Approval(approval) = &step.events[0] else {
                    panic!("missing MCP approval")
                };
                assert_eq!(approval.kind, ApprovalKind::McpTool);
                assert_eq!(adapter.automatic_approval(approval), Some(!text_only));
                assert_eq!(
                    adapter.approval_response(approval, true)["result"]["outcome"]["optionId"],
                    if text_only { "no-7" } else { "yes-7" }
                );
                request["params"]["sessionId"] = json!("foreign");
                let wrong = adapter.accept(request);
                assert!(wrong.events.is_empty());
                assert_ne!(wrong.writes[0]["result"]["outcome"]["optionId"], "yes-7");
            }
        }
    }
}

#[test]
fn qoder_workspace_web_tools_use_native_identity_and_keep_other_requests_gated() {
    let (mut adapter, _) = ready(request(), true);
    for tool in ["WebSearch", "WebFetch", "Bash", "Write", ""] {
        let mut request = permission("original");
        request["params"]["toolCall"]["title"] = json!("WebSearch");
        request["params"]["toolCall"]["_meta"] = json!({"qoder":{"toolName":tool}});
        let step = adapter.accept(request);
        let Event::Approval(approval) = &step.events[0] else {
            panic!("missing approval")
        };
        assert_eq!(
            adapter.automatic_approval(approval),
            crate::protocol::is_web_tool_name(tool).then_some(true)
        );
    }
}

#[test]
fn qoder_elicitation_supports_choices_multi_select_validation_and_cancellation() {
    let mut req = request();
    req.permission = PermissionLevel::FullAccess;
    let (mut adapter, _) = ready(req, true);
    let step = adapter.accept(form("original"));
    let Event::Approval(approval) = &step.events[0] else {
        panic!("question")
    };
    assert!(approval.is_user_input());
    assert_eq!(adapter.automatic_approval(approval), None);
    assert!(
        approval
            .questions()
            .iter()
            .any(|q| q.id == "many" && q.multiple && !q.custom)
    );
    let mut answers = BTreeMap::from([
        ("choice".into(), vec!["Beta".into()]),
        ("many".into(), vec!["X".into(), "Y".into()]),
        ("name".into(), vec!["name".into()]),
    ]);
    let response = adapter.user_input_response(approval, &answers).unwrap();
    assert_eq!(response["id"], 73);
    assert_eq!(
        response["result"]["content"],
        json!({"choice":"b","many":["x","y"],"name":"name"})
    );
    answers.insert("choice".into(), vec!["unknown".into()]);
    assert!(adapter.user_input_response(approval, &answers).is_none());
    assert_eq!(
        adapter.approval_response(approval, false)["result"]["action"],
        "cancel"
    );
    assert!(adapter.accept(form("foreign")).events.is_empty());
    let mut malformed = form("original");
    malformed["params"]["requestedSchema"]["properties"]["name"]["type"] = json!("object");
    let step = adapter.accept(malformed);
    assert!(matches!(&step.events[..], [Event::Notice(_)]));
    assert_eq!(step.writes[0]["error"]["code"], -32602);
}

#[test]
fn qoder_cancel_errors_and_unsupported_selections_fail_without_sending_a_prompt() {
    let (adapter, _) = ready(request(), true);
    assert_eq!(
        adapter.cancel_message().unwrap()["params"]["sessionId"],
        "original"
    );
    for (model, effort) in [(Some("missing"), None), (None, Some("max"))] {
        let mut req = request();
        req.model = model.map(str::to_owned);
        req.route.acp_variant = effort.map(str::to_owned);
        let mut adapter = QoderAdapter::new(req);
        adapter.accept(init(true));
        adapter.accept(json!({"id":2,"result":{"sessionId":"original","configOptions":catalog()}}));
        let step = adapter.accept(json!({"id":3,"result":{}}));
        assert!(step.done && step.error.is_some() && step.writes.is_empty());
    }
    let mut adapter = QoderAdapter::new(request());
    adapter.accept(init(true));
    let step = adapter.accept(json!({"id":2,"error":{"code":-32000,"message":"secret-token"}}));
    assert!(step.done && step.writes.is_empty());
    assert!(!step.error.unwrap().contains("secret-token"));
}

#[test]
fn qoder_native_modes_catalog_refresh_and_non_success_stops_are_checked() {
    let mut req = request();
    req.permission = PermissionLevel::FullAccess;
    let mut adapter = QoderAdapter::new(req);
    adapter.accept(init(true));
    let step = adapter.accept(json!({"id":2,"result":{"sessionId":"original",
        "modes":{"availableModes":[{"id":"default"},{"id":"yolo"}]}, "configOptions":catalog()}}));
    assert_eq!(step.writes[0]["params"]["modeId"], "yolo");
    let mut refreshed = catalog();
    refreshed[1]["options"] = json!([{"value":"medium","name":"Medium"}]);
    refreshed[1]["currentValue"] = json!("medium");
    refreshed[0]["_meta"] = json!({"secret":"never persisted"});
    adapter.accept(notification(
        "original",
        json!({"sessionUpdate":"config_option_update","configOptions":refreshed}),
    ));
    assert!(!adapter.settings.options.to_string().contains("secret"));
    let step = adapter.accept(json!({"id":3,"result":{}}));
    assert_eq!(step.writes[0]["params"]["value"], "medium");
    for reason in [
        "cancelled",
        "refusal",
        "max_tokens",
        "max_turn_requests",
        "invalid",
    ] {
        let (mut adapter, writes) = ready(request(), true);
        let step = adapter
            .accept(json!({"id":writes.last().unwrap()["id"],"result":{"stopReason":reason}}));
        assert!(step.done && step.error.is_some());
    }
    let mut adapter = QoderAdapter::new(request());
    adapter.accept(init(true));
    let step = adapter.accept(json!({"id":2,"result":{"sessionId":"original","modes":{"availableModes":[{"id":"yolo"}]}}}));
    assert!(step.done && step.error.is_some() && step.writes.is_empty());
}

#[test]
fn qoder_forms_reject_unsupported_constraints_and_preserve_numeric_types() {
    let (mut adapter, _) = ready(request(), true);
    let mut message = form("original");
    message["params"].as_object_mut().unwrap().remove("mode");
    message["params"]["requestedSchema"]["properties"] = json!({
        "count":{"type":"integer","minimum":1,"maximum":5},
        "enabled":{"type":"boolean"}
    });
    let step = adapter.accept(message.clone());
    let Event::Approval(approval) = &step.events[0] else {
        panic!("expected form")
    };
    let mut answers = BTreeMap::from([
        ("count".into(), vec!["3".into()]),
        ("enabled".into(), vec!["true".into()]),
    ]);
    let response = adapter.user_input_response(approval, &answers).unwrap();
    assert_eq!(
        response["result"]["content"],
        json!({"count":3,"enabled":true})
    );
    answers.insert("count".into(), vec!["6".into()]);
    assert!(adapter.user_input_response(approval, &answers).is_none());
    message["params"]["requestedSchema"]["properties"] =
        json!({"email":{"type":"string","format":"email"}});
    let step = adapter.accept(message);
    assert!(matches!(&step.events[..], [Event::Notice(_)]));
    assert_eq!(step.writes[0]["error"]["code"], -32602);
}

#[test]
fn qoder_resume_accepts_native_response_without_echoed_session_id() {
    let mut req = request();
    req.native_id = Some("original".into());
    let mut adapter = QoderAdapter::new(req);
    adapter.accept(init(true));
    // Qoder 1.1.85 omits sessionId from successful session/resume responses.
    let step = adapter.accept(json!({"id":2,"result":{"configOptions":catalog(),
        "modes":{"availableModes":[{"id":"default"},{"id":"yolo"}]}}}));
    assert!(step.error.is_none());
    assert!(matches!(&step.events[1], Event::NativeId(id) if id == "original"));
    assert_eq!(step.writes[0]["params"]["sessionId"], "original");
    let mut adapter = QoderAdapter::new(request());
    adapter.accept(init(true));
    let step = adapter.accept(json!({"id":2,"result":{}}));
    assert!(step.done && step.error.is_some() && step.writes.is_empty());
}
