//! OpenCode 1.19 ACP adapter. Transport and process ownership stay in ChatRuntime.
use super::*;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
mod commands;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AcpSettings {
    /// Engine-specific variant. Do not translate xhigh to max implicitly.
    #[serde(default)]
    pub variant: Option<String>,
    /// Last effective session catalog, never credentials or raw provider config.
    #[serde(default)]
    pub options: Value,
}

impl AcpSettings {
    /// Respect explicit choices and otherwise report the engine's current value.
    /// The application's "follow default" is None, not a native variant string.
    pub fn effective_variant(&self) -> Option<&str> {
        self.variant.as_deref().or_else(|| {
            let option = self.effort_option();
            let current = option["currentValue"].as_str()?;
            option["options"]
                .as_array()?
                .iter()
                .any(|item| item["value"] == current)
                .then_some(current)
        })
    }

    pub fn effort_option(&self) -> &Value {
        let qoder = self.option("reasoning_effort");
        if qoder.is_null() {
            self.option("effort")
        } else {
            qoder
        }
    }

    pub fn models(&self) -> Vec<crate::models::ModelOption> {
        let mut models = vec![];
        if let Some(options) = self.option("model")["options"].as_array() {
            for option in options {
                if let Some(group) = option.get("options").and_then(Value::as_array) {
                    for item in group {
                        push_model(&mut models, item);
                    }
                } else {
                    push_model(&mut models, option);
                }
            }
        }
        models
    }

    pub fn option(&self, id: &str) -> &Value {
        self.options
            .as_array()
            .and_then(|items| items.iter().find(|o| o["id"] == id))
            .unwrap_or(&Value::Null)
    }

    pub fn variants(&self) -> Vec<(String, String)> {
        self.effort_option()["options"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|o| {
                Some((
                    o["value"].as_str()?.to_owned(),
                    o["name"].as_str()?.to_owned(),
                ))
            })
            .collect()
    }
}

fn push_model(models: &mut Vec<crate::models::ModelOption>, option: &Value) {
    if let Some(id) = option["value"].as_str() {
        crate::models::push_model(models, id, option["name"].as_str().unwrap_or(id), "ACP");
    }
}

#[derive(Default)]
pub(super) struct State {
    command_metadata: Option<Result<Value, String>>,
    commands: Option<Result<Vec<crate::commands::Descriptor>, String>>,
    pending_commands: Option<(String, Result<Vec<crate::commands::Descriptor>, String>)>,
    commands_wait: Option<std::time::Instant>,
    question_port: u16,
    pub session_id: Option<String>,
    agent: String,
    stage: Stage,
    next_id: u64,
    pending_id: u64,
    config: VecDeque<(String, String)>,
    options: AcpSettings,
    tools: HashMap<String, Value>,
    thoughts: super::ThoughtStream,
    reply_index: u64,
    context_window: u64,
    context_tokens: Option<u64>,
    helper_directory: Option<std::path::PathBuf>,
    mcp_prefixes: Vec<String>,
}

impl State {
    pub(super) fn port(&self) -> u16 {
        self.question_port
    }
    pub fn startup_pending(&self) -> bool {
        matches!(
            self.stage,
            Stage::Initialize | Stage::Session | Stage::Configure | Stage::Commands
        )
    }
}

impl Drop for State {
    fn drop(&mut self) {
        // Protocol is dropped after the runtime's process cleanup barrier.
        if let Some(path) = &self.helper_directory {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}

#[derive(Default, PartialEq)]
enum Stage {
    #[default]
    Initialize,
    Session,
    Configure,
    Commands,
    Prompt,
    Done,
}

impl Protocol {
    pub(super) fn prepare_opencode(&mut self) -> Result<()> {
        use windows_sys::Win32::Security::Cryptography::{
            BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
        };
        let mut random = [0_u8; 32];
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                random.as_mut_ptr(),
                random.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status < 0 {
            bail!(conduit::i18n::text(
                "protocol.opencode.unable_to_generate_opencode_local_service_credentials"
            ));
        }
        let secret: String = random.iter().map(|b| format!("{b:02x}")).collect();
        self.acp.agent = format!("conduit-{}", &secret[..16]);
        if !self.text_only {
            self.acp.question_port = std::net::TcpListener::bind("127.0.0.1:0")?
                .local_addr()?
                .port();
            self.route
                .env
                .insert("OPENCODE_ENABLE_QUESTION_TOOL".into(), "true".into());
        }
        let inherited = self
            .route
            .env
            .get("OPENCODE_CONFIG_CONTENT")
            .cloned()
            .or_else(|| std::env::var("OPENCODE_CONFIG_CONTENT").ok())
            .unwrap_or_else(|| "{}".into());
        let mut config: Value =
            serde_json::from_str(&inherited).context(conduit::i18n::text_static(
                "protocol.opencode.opencode_config_content_is_not_valid_json",
            ))?;
        let mcp_names = if self.text_only {
            Default::default()
        } else {
            crate::extensions::opencode_mcp_names(std::path::Path::new(&self.cwd), &self.route.env)
        };
        let object = config.as_object_mut().context(conduit::i18n::text_static(
            "protocol.opencode.opencode_config_content_must_be_an_object",
        ))?;
        let agents = object
            .entry("agent")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .context(conduit::i18n::text_static(
                "protocol.opencode.opencode_agent_configuration_must_be_an_object",
            ))?;
        // This new agent has no user agent-specific rules. Its rules are appended
        // after inherited global rules, including inherited concrete allow rules.
        let mut permission = if self.text_only {
            json!({"*":"deny","external_directory":"deny"})
        } else if self.permission == PermissionLevel::ReadOnly {
            json!({"*":"deny","read":"allow","glob":"allow","grep":"allow","list":"allow","external_directory":"ask","question":"allow"})
        } else {
            let action = if self.permission == PermissionLevel::FullAccess {
                "allow"
            } else {
                "ask"
            };
            json!({"*":action,"read":"allow","glob":"allow","grep":"allow","list":"allow","external_directory":action,"question":"allow","plan_enter":"deny","plan_exit":"deny","task":"deny"})
        };
        if !self.text_only && self.permission == PermissionLevel::WorkspaceWrite {
            permission["websearch"] = json!("allow");
            permission["webfetch"] = json!("allow");
            permission["edit"] = json!("allow");
            permission["external_directory"] = json!("deny");
        }
        if !self.text_only {
            // A server prefix can overlap a built-in permission such as
            // `plan_enter` or `doom_loop`; keep those exact rules authoritative.
            permission["plan_enter"] = json!("deny");
            permission["plan_exit"] = json!("deny");
            permission["doom_loop"] = permission["*"].clone();
            self.acp.mcp_prefixes = mcp_names
                .iter()
                .filter(|name| !name.is_empty())
                .map(|name| {
                    let name: String = name
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                                c
                            } else {
                                '_'
                            }
                        })
                        .collect();
                    format!("{name}_")
                })
                .collect();
            for prefix in &self.acp.mcp_prefixes {
                permission[format!("{prefix}*")] =
                    json!(if self.tool_policy == ToolPolicy::Automation {
                        "deny"
                    } else {
                        "allow"
                    });
            }
        }
        if !self.text_only {
            // Task delegation is restricted to a managed worker with the same permission
            // profile. User-defined agents may have broader rules and cannot be used
            // to bypass the selected Conduit permission level.
            let worker = format!("{}-worker", self.acp.agent);
            let action = if self.permission == PermissionLevel::WorkspaceWrite {
                "ask"
            } else {
                "allow"
            };
            permission["task"] = json!({"*":"deny", worker.clone():action});
            agents.insert(worker, json!({"mode":"subagent","description":"Delegate a focused task using the current Conduit permissions", "permission":permission.clone()}));
        }
        agents.insert(self.acp.agent.clone(), json!({"mode":"primary","description":"Conduit managed permissions","permission":permission}));
        if self.tool_policy == ToolPolicy::Automation {
            let servers = object
                .entry("mcp")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .context(conduit::i18n::text_static(
                    "automation.invalid_engine_config",
                ))?;
            for name in mcp_names {
                servers.insert(name, json!({"enabled":false}));
            }
        }
        if self.text_only {
            // `run --format json` reports session.error immediately, whereas
            // ACP 1.19 can wait indefinitely for an idle event after API errors.
            object.insert("default_agent".into(), json!(self.acp.agent));
            object.insert("tools".into(), json!({"*":false}));
            object.get_mut("agent").unwrap()["title"] = json!({"disable":true});
        }
        self.route
            .env
            .insert("OPENCODE_CONFIG_CONTENT".into(), config.to_string());
        self.route
            .env
            .insert("OPENCODE_SERVER_PASSWORD".into(), secret.clone());
        self.route
            .env
            .insert("OPENCODE_SERVER_USERNAME".into(), "conduit".into());
        self.route
            .env
            .insert("OPENCODE_DISABLE_AUTOUPDATE".into(), "1".into());
        if self.text_only {
            let directory =
                std::env::temp_dir().join(format!("conduit-opencode-helper-{}", &secret[..24]));
            std::fs::create_dir(&directory).context(conduit::i18n::text_static(
                "protocol.opencode.unable_to_create_opencode_helper_task_directory",
            ))?;
            self.route.env.insert(
                "OPENCODE_DB".into(),
                directory
                    .join("helper.sqlite")
                    .to_string_lossy()
                    .into_owned(),
            );
            // Keep workspace provider/model configuration. Managed permissions,
            // disabled tools and the private DB still isolate helper side effects.
            self.acp.helper_directory = Some(directory);
        }
        Ok(())
    }

    pub(super) fn opencode(&mut self, value: Value) -> Step {
        let mut step = Step::new();
        if self.text_only {
            match value["type"].as_str() {
                Some("text") => step.events.push(Event::Text {
                    key: value["part"]["id"]
                        .as_str()
                        .unwrap_or("helper-reply")
                        .into(),
                    text: text(&value["part"], "text").into(),
                }),
                Some("error") => {
                    step.done = true;
                    step.error = Some(format!(
                        "OpenCode：{}",
                        value["error"]["data"]["message"]
                            .as_str()
                            .or_else(|| value["error"]["message"].as_str())
                            .or_else(|| value["error"]["name"].as_str())
                            .unwrap_or(conduit::i18n::text_static(
                                "protocol.opencode.model_request_failed"
                            ))
                    ));
                }
                Some("tool_use") => {
                    step.done = true;
                    step.error = Some(
                        conduit::i18n::text_static(
                            "protocol.opencode.opencode_helper_task_attempted_a_tool_call",
                        )
                        .into(),
                    );
                }
                _ => {}
            }
            return step;
        }
        if value["method"] == "conduit/question" {
            if (value["params"]["sessionID"].as_str() == self.acp.session_id.as_deref()
                && (self.acp.stage == Stage::Prompt || self.agents.active()))
                || value["params"]["sessionID"]
                    .as_str()
                    .is_some_and(|id| self.agents.records.contains_key(id))
            {
                self.accept_user_input(
                    &value["id"],
                    value["params"].clone(),
                    ApprovalKind::OpenCodeUserInput,
                    &mut step,
                );
            }
            return step;
        }
        if value["method"] == "conduit/questionCancelled" {
            step.events
                .push(Event::ApprovalCancelled(id_text(&value["params"]["id"])));
            return step;
        }
        if value["method"] == "session/request_permission" && value.get("id").is_some() {
            self.acp_permission(value, &mut step);
            return step;
        }
        if let Some(method) = value["method"].as_str() {
            if method == "session/update" {
                self.acp_update(&value["params"], &mut step);
            } else if value.get("id").is_some() {
                self.presentation
                    .unsupported(&format!("OpenCode request/{method}"), &mut step);
                step.writes.push(json!({"jsonrpc":"2.0","id":value["id"],"error":{"code":-32601,"message":"Conduit does not implement this client capability"}}));
            }
            return step;
        }
        let expected = if self.acp.stage == Stage::Initialize {
            1
        } else {
            self.acp.pending_id
        };
        if value["id"].as_u64() != Some(expected) {
            return step;
        }
        if let Some(error) = value.get("error") {
            self.acp.stage = Stage::Done;
            step.done = true;
            step.error = Some(format!(
                "OpenCode：{}",
                error["message"]
                    .as_str()
                    .unwrap_or(conduit::i18n::text_static(
                        "protocol.opencode.acp_request_failed"
                    ))
            ));
            return step;
        }
        let Some(result) = value.get("result") else {
            return step;
        };
        match self.acp.stage {
            Stage::Initialize => {
                if result["protocolVersion"] != 1 || result["agentInfo"]["name"] != "OpenCode" {
                    step.done = true;
                    step.error = Some(conduit::i18n::text_static("protocol.opencode.incompatible_opencode_acp_protocol_or_program_identity").into());
                    return step;
                }
                self.acp.stage = Stage::Session;
                let params = json!({"cwd":self.cwd,"mcpServers":[]});
                if let Some(id) = &self.native_id {
                    let mut params = params;
                    params["sessionId"] = json!(id);
                    let resume = result
                        .pointer("/agentCapabilities/sessionCapabilities/resume")
                        .is_some();
                    if !resume && result["agentCapabilities"]["loadSession"] != true {
                        step.done = true;
                        step.error = Some(
                            conduit::i18n::text_static(
                                "protocol.opencode.opencode_does_not_support_native_session_resume",
                            )
                            .into(),
                        );
                        return step;
                    }
                    self.acp.session_id = Some(id.clone());
                    self.acp_request(
                        if resume {
                            "session/resume"
                        } else {
                            "session/load"
                        },
                        params,
                        &mut step,
                    );
                } else {
                    self.acp_request("session/new", params, &mut step);
                }
            }
            Stage::Session => {
                if let Some(actual) = result["sessionId"].as_str()
                    && self
                        .native_id
                        .as_deref()
                        .is_some_and(|expected| actual != expected)
                {
                    step.done = true;
                    step.error = Some(conduit::i18n::text("commands.stale"));
                    self.acp.stage = Stage::Done;
                    return step;
                }
                if self.native_id.is_none() {
                    self.acp.session_id = result["sessionId"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                }
                let Some(id) = &self.acp.session_id else {
                    step.done = true;
                    step.error = Some(
                        conduit::i18n::text_static(
                            "protocol.opencode.opencode_returned_no_native_session_id",
                        )
                        .into(),
                    );
                    return step;
                };
                step.events.push(Event::NativeId(id.clone()));
                if let Some((pending_id, commands)) = self.acp.pending_commands.take()
                    && self.acp.session_id.as_ref() == Some(&pending_id)
                {
                    self.acp.commands = Some(commands.clone());
                    step.events.push(Event::CommandCatalog(commands));
                }
                if matches!(self.intent, crate::commands::RequestIntent::Discover) {
                    self.acp.stage = Stage::Commands;
                    self.acp.commands_wait = Some(std::time::Instant::now());
                    self.acp_command_ready(&mut step);
                    return step;
                }
                self.acp_catalog(result, &mut step);
                self.acp
                    .config
                    .push_back(("mode".into(), self.acp.agent.clone()));
                if let Some(model) = &self.model {
                    self.acp.config.push_back(("model".into(), model.clone()));
                }
                // Setting model changes the effort catalog. Validate the desired
                // effort only when preceding configuration replies have arrived.
                let variant = self
                    .route
                    .acp_variant
                    .clone()
                    .or_else(|| self.reasoning_effort.wire().map(str::to_owned));
                self.acp
                    .config
                    .push_back(("effort".into(), variant.unwrap_or_else(|| "default".into())));
                self.acp.stage = Stage::Configure;
                self.acp_next(&mut step);
            }
            Stage::Configure => {
                self.acp_catalog(result, &mut step);
                self.acp_next(&mut step);
            }
            Stage::Prompt => {
                self.acp.thoughts.finish(&mut step.events);
                if let Some(usage) = result.get("usage") {
                    self.acp_usage(usage, &mut step);
                }
                self.acp.stage = Stage::Done;
                step.done = true;
                match result["stopReason"].as_str() {
                    Some("end_turn") => {}
                    Some("cancelled") => {
                        // Local cancellation is carried by the runtime flag. An
                        // unsolicited native stop must never look like success.
                        step.error = Some(conduit::i18n::text("commands.native_cancelled"));
                    }
                    Some("max_tokens") => {
                        step.error = Some(
                            conduit::i18n::text_static(
                                "protocol.opencode.opencode_reached_the_model_output_limit",
                            )
                            .into(),
                        )
                    }
                    Some("refusal") => {
                        step.error = Some(
                            conduit::i18n::text_static(
                                "protocol.opencode.opencode_model_refused_this_request",
                            )
                            .into(),
                        )
                    }
                    other => {
                        step.error = Some(conduit::i18n::format(
                            "protocol.opencode.opencode_returned_an_unsupported_completion_reason",
                            &[("other", format!("{:?}", other))],
                        ))
                    }
                }
            }
            Stage::Commands | Stage::Done => {}
        }
        step
    }

    pub fn opencode_question_connection(&self) -> Option<(u16, &str)> {
        if self.provider != Provider::OpenCode || self.text_only || self.acp.question_port == 0 {
            return None;
        }
        Some((
            self.acp.question_port,
            self.route.env.get("OPENCODE_SERVER_PASSWORD")?,
        ))
    }

    pub fn opencode_question_session(&self) -> Option<&str> {
        (self.provider == Provider::OpenCode && self.acp.stage == Stage::Prompt)
            .then_some(self.acp.session_id.as_deref())
            .flatten()
    }

    fn acp_request(&mut self, method: &str, params: Value, step: &mut Step) {
        self.acp.next_id = self.acp.next_id.max(1) + 1;
        self.acp.pending_id = self.acp.next_id;
        step.writes.push(
            json!({"jsonrpc":"2.0","id":self.acp.pending_id,"method":method,"params":params}),
        );
    }

    fn acp_catalog(&mut self, result: &Value, step: &mut Step) {
        if let Some(options) = result.get("configOptions").filter(|v| v.is_array()) {
            self.acp.options.options = options.clone();
            // Expose model/effort only. The private permission agent is not a
            // user-selectable permission mode and should never enter UI state.
            let options: Vec<Value> = options
                .as_array()
                .unwrap()
                .iter()
                .filter(|o| matches!(o["id"].as_str(), Some("model" | "effort")))
                .cloned()
                .collect();
            step.events.push(Event::AcpConfig(json!(options)));
        }
    }

    fn acp_next(&mut self, step: &mut Step) {
        while let Some((key, selection)) = self.acp.config.pop_front() {
            let option = self.acp.options.option(&key);
            // Some engines have a real `default` variant; others only have
            // named levels. Never send the UI's synthetic default to the latter.
            if key == "effort"
                && selection == "default"
                && !option["options"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["value"] == "default"))
            {
                continue;
            }
            let valid = if key == "model" {
                self.acp.options.models().iter().any(|m| m.id == selection)
            } else {
                option["options"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["value"] == selection))
            };
            if !valid {
                step.done = true;
                step.error = Some(conduit::i18n::format(
                    "protocol.opencode.opencode_does_not_support_refresh_model_configuration",
                    &[
                        ("key", key.to_string()),
                        ("selection", selection.to_string()),
                    ],
                ));
                return;
            }
            self.acp_request(
                "session/set_config_option",
                json!({"sessionId":self.acp.session_id,"configId":key,"value":selection}),
                step,
            );
            return;
        }
        if !matches!(self.intent, crate::commands::RequestIntent::Message) {
            if let crate::commands::RequestIntent::Command(call) = &self.intent
                && call.context().native_id.is_some()
                && call.verify(
                    crate::cli_adapter::OPENCODE_COMMANDS,
                    self.acp.session_id.as_deref(),
                    &(crate::cli_adapter::OPENCODE_COMMANDS.builtins)(),
                )
                && call.text() == self.prompt
            {
                // ACP handles /compact as native session.summarize, outside the
                // user prompt-command metadata endpoint. Never expand a template.
                self.prompt = "/compact".into();
                self.acp_send_prompt(step);
                return;
            }
            self.acp.stage = Stage::Commands;
            self.acp.commands_wait = Some(std::time::Instant::now());
            self.acp_command_ready(step);
            return;
        }
        self.acp_send_prompt(step);
    }

    fn acp_send_prompt(&mut self, step: &mut Step) {
        self.acp.stage = Stage::Prompt;
        self.acp_request(
            "session/prompt",
            json!({"sessionId":self.acp.session_id,"prompt":[{"type":"text","text":self.prompt}]}),
            step,
        );
    }

    fn acp_permission(&mut self, value: Value, step: &mut Step) {
        let params = &value["params"];
        let options = params["options"].as_array();
        let allow_once = options.is_some_and(|items| {
            items
                .iter()
                .any(|o| o["kind"] == "allow_once" && o["optionId"].is_string())
        });
        let approval = Approval {
            id: format!("acp:{}", id_text(&value["id"])),
            title: params["toolCall"]["title"].as_str().unwrap_or(conduit::i18n::text_static("protocol.opencode.request_to_run_an_opencode_tool")).into(),
            detail: json!({"toolCallId":params["toolCall"]["toolCallId"],"toolCall":params["toolCall"],"options":params["options"]}).to_string(),
            wire_id: value["id"].clone(), input: params.clone(), allow_once,
            kind: if text(&params["toolCall"], "kind") == "other"
                && !matches!(text(&params["toolCall"], "title"), "external_directory" | "plan_enter" | "plan_exit" | "doom_loop")
                && self.acp.mcp_prefixes.iter().any(|prefix| {
                text(&params["toolCall"], "title").strip_prefix(prefix).is_some_and(|tool| !tool.is_empty())
            }) { ApprovalKind::McpTool } else { ApprovalKind::OpenCodeTool },
        };
        if (params["sessionId"].as_str() != self.acp.session_id.as_deref()
            || (self.acp.stage != Stage::Prompt && !self.agents.active()))
            && !params["sessionId"]
                .as_str()
                .is_some_and(|id| self.agents.records.contains_key(id))
            || self.text_only
        {
            step.writes.push(approval_response(&approval, false));
        } else {
            step.events.push(Event::Approval(approval));
        }
    }

    fn acp_update(&mut self, params: &Value, step: &mut Step) {
        if self.acp.stage == Stage::Done {
            return;
        }
        if params["update"]["sessionUpdate"] == "available_commands_update" {
            self.acp_commands_update(params, step);
            return;
        }
        if params["sessionId"].as_str() != self.acp.session_id.as_deref() {
            return;
        }
        let update = &params["update"];
        if update["sessionUpdate"] == "config_option_update" {
            self.acp_catalog(update, step);
            return;
        }
        // session/load replays history before its response; local transcripts
        // already contain that history. Only append the new prompt's events.
        if self.acp.stage != Stage::Prompt {
            return;
        }
        match update["sessionUpdate"].as_str() {
            Some("agent_thought_chunk")
                if !self.text_only && update["content"]["type"] == "text" =>
            {
                if self.acp.thoughts.push_with_id(
                    "acp",
                    update["messageId"].as_str(),
                    text(&update["content"], "text"),
                    &mut step.events,
                ) {
                    self.acp.reply_index += 1;
                }
            }
            Some("agent_message_chunk") => {
                self.acp.thoughts.finish(&mut step.events);
                if let Some(text) = self.presentation.content(&update["content"], step) {
                    step.events.push(Event::Delta {
                        key: update["messageId"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| format!("acp-reply-{}", self.acp.reply_index)),
                        text,
                    });
                }
            }
            Some("tool_call" | "tool_call_update") => {
                let Some(id) = update["toolCallId"].as_str() else {
                    return;
                };
                if !self.acp.tools.contains_key(id) {
                    self.acp.thoughts.finish(&mut step.events);
                    self.acp.reply_index += 1;
                }
                let merged = self.acp.tools.entry(id.into()).or_insert_with(|| json!({}));
                for (k, v) in update.as_object().into_iter().flatten() {
                    merged[k] = v.clone();
                }
                let status = crate::message_status::ToolStatus::from_wire(
                    merged["status"].as_str().unwrap_or("running"),
                );
                step.events.push(Event::Tool {
                    key: id.into(),
                    title: merged["title"].as_str().unwrap_or(conduit::i18n::text_static("protocol.opencode.opencode_tool")).into(),
                    detail: pretty(&json!({"acpKind":merged["kind"],"content":merged["content"],"output":merged["rawOutput"],"locations":merged["locations"]})),
                    status,
                });
                if let Some(input) = merged.get("rawInput") {
                    step.events.push(Event::ToolInput {
                        key: id.into(),
                        input: pretty(input),
                    });
                }
            }
            Some("plan") => {
                let steps = update["entries"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| {
                        Some((
                            v["content"].as_str()?.to_owned(),
                            v["status"].as_str()?.to_owned(),
                        ))
                    })
                    .collect();
                step.events.push(Event::Plan { steps });
            }
            Some("usage_update") => {
                self.acp.context_window = update["size"].as_u64().unwrap_or(0);
                self.acp.context_tokens = update["used"].as_u64();
                // Full token counts arrive with the prompt response. Context
                // updates are not a cumulative session token counter.
            }
            Some("user_message_chunk" | "current_mode_update" | "available_commands_update") => {}
            Some(kind) => self
                .presentation
                .ignored(&format!("OpenCode update/{kind}")),
            None => self.presentation.ignored("OpenCode update/malformed"),
        }
    }

    fn acp_usage(&self, usage: &Value, step: &mut Step) {
        // OpenCode reports `tokens.input` excluding both cache categories and
        // omits cache counts that are zero. Normalize to inclusive input.
        let input = usage["inputTokens"].as_u64();
        let read = usage["cachedReadTokens"].as_u64().unwrap_or(0);
        let written = usage["cachedWriteTokens"].as_u64().unwrap_or(0);
        step.events.push(Event::Usage(Usage {
            input_tokens_known: input.is_some(),
            cached_input_tokens_known: input.is_some(),
            output_tokens_known: usage["outputTokens"].as_u64().is_some(),
            input_tokens: input
                .unwrap_or(0)
                .saturating_add(read)
                .saturating_add(written),
            cached_input_tokens: read,
            cache_write_input_tokens: input.map(|_| written),
            output_tokens: usage["outputTokens"].as_u64().unwrap_or(0),
            total_tokens: usage["totalTokens"].as_u64().unwrap_or(0),
            context_window: self.acp.context_window,
            context_tokens: self.acp.context_tokens,
            turn_output_tokens: usage["outputTokens"].as_u64(),
            ..Default::default()
        }));
    }
}

pub(super) fn permission_option<'a>(approval: &'a Approval, kind: &str) -> Option<&'a str> {
    approval.input["options"]
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|v| v["kind"] == kind && v["optionId"].is_string())
        })
        .and_then(|v| v["optionId"].as_str())
}

pub(super) fn approval_response(approval: &Approval, allow: bool) -> Value {
    approval_response_with_fallback(approval, allow, false)
}

pub(super) fn approval_response_with_fallback(
    approval: &Approval,
    allow: bool,
    allow_persistent: bool,
) -> Value {
    let kind = if allow { "allow_once" } else { "reject_once" };
    // Prefer a one-shot choice. Full access and native MCP calls may use a
    // persistent grant when the server provides no one-shot option.
    let option = permission_option(approval, kind).or_else(|| {
        if allow && allow_persistent {
            permission_option(approval, "allow_always")
        } else {
            None
        }
    });
    let outcome = match option {
        Some(id) => json!({"outcome":"selected","optionId":id}),
        None => json!({"outcome":"cancelled"}),
    };
    json!({"jsonrpc":"2.0","id":approval.wire_id,"result":{"outcome":outcome}})
}

#[cfg(test)]
mod tests;
