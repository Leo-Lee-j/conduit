//! Provider-specific wire formats translated into presentation events.
use crate::{
    cli_adapter::ToolPolicy,
    domain::{PermissionLevel, Provider, Usage},
};
use serde_json::{Value, json};
mod automation;
mod claude_blocks;
mod claude_commands;
mod claude_continuation;
mod claude_tasks;
mod codex_async_input;
mod codex_commands;
mod codex_fork;
mod codex_items;
mod codex_model_switch;
mod codex_provider_resume;
#[cfg(windows)]
mod codex_windows;
#[cfg(all(test, windows))]
#[path = "protocol/codex_windows/integration_tests.rs"]
mod codex_windows_integration_tests;
mod design_confinement;
pub(crate) mod file_proposals;
mod notifications;
mod opencode;
pub(crate) mod presentation;
pub use claude_commands::SOURCE as CLAUDE_COMMANDS;
pub use codex_commands::SOURCE as CODEX_COMMANDS;
mod reasoning;
mod subagents;
pub(crate) use reasoning::ThoughtStream;
mod user_input;
pub use opencode::AcpSettings;
pub use user_input::UserQuestion;

/// Which wire request an approval answers. The response shape differs per
/// request type, so the decision must not be inferred from the ticket text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApprovalKind {
    Command,
    FileChange,
    Permissions,
    ClaudeTool,
    OpenCodeTool,
    QoderTool,
    GeminiTool,
    /// A native CLI MCP call, independent of the chat filesystem permission.
    McpTool,
    CodexUserInput,
    CodexAsyncUserInput,
    ClaudeUserInput,
    OpenCodeUserInput,
    QoderUserInput,
}
#[derive(Clone, Debug)]
pub struct Approval {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub wire_id: Value,
    pub input: Value,
    pub allow_once: bool,
    pub kind: ApprovalKind,
}
#[derive(Clone, Debug)]
pub enum Event {
    ContextCompacted,
    Child {
        thread_id: String,
        turn_id: String,
        event: Box<Event>,
    },
    Subagent(crate::subagents::Agent),
    NativeTurnCompleted {
        thread_id: String,
        turn_id: String,
    },
    CommandCatalog(Result<Vec<crate::commands::Descriptor>, String>),
    AcpConfig(Value),
    NativeId(String),
    Usage(Usage),
    Delta {
        key: String,
        text: String,
    },
    Text {
        key: String,
        text: String,
    },
    /// Provider-published display text (reasoning text, summaries or CLI thinking blocks).
    /// Never populated from encrypted, redacted, or undisclosed reasoning.
    ReasoningSummary {
        key: String,
        text: String,
        summary_index: u64,
        snapshot: bool,
        /// Distinguish a provider summary from its published reasoning text.
        summary: bool,
        /// Time since the native reasoning item started, when observed.
        elapsed_ms: Option<u64>,
        /// Replace the current display text, including an empty authoritative snapshot.
        replace: bool,
    },
    /// Step list of the current turn, as reported by the provider's plan tool.
    Plan {
        steps: Vec<(String, String)>,
    },
    Tasks(crate::task_list::Change),
    Tool {
        key: String,
        title: String,
        detail: String,
        status: crate::message_status::ToolStatus,
    },
    /// Ephemeral parameter previews; never persisted as authoritative tool input.
    FileProposal {
        key: String,
        update: file_proposals::Update,
    },
    ToolInput {
        key: String,
        input: String,
    },
    Approval(Approval),
    ApprovalCancelled(String),
    ApprovalResolved {
        id: String,
        allow: bool,
    },
    Notice(String),
    /// A recurring, actionable problem, deduplicated across turns and restarts
    /// within this session. Ordinary progress notices remain turn-scoped.
    SessionNotice {
        key: String,
        message: String,
    },
    /// Current CLI activity; replaces the status line without adding transcript rows.
    Activity(String),
    /// A recoverable or fatal CLI error. The application coalesces these into
    /// persisted error cards and presents retry progress in the activity line.
    Failure(crate::failure::StreamFailure),
    /// Cleanup has timed out; the process tree is still owned and monitored.
    CleanupBlocked(String),
    Finished {
        error: Option<String>,
        cancelled: bool,
    },
}
pub struct Step {
    pub writes: Vec<Value>,
    pub events: Vec<Event>,
    pub done: bool,
    pub error: Option<String>,
}
impl Step {
    pub(crate) fn new() -> Self {
        Self {
            writes: vec![],
            events: vec![],
            done: false,
            error: None,
        }
    }
}

/// Claude cache read/write are disjoint input components. Merge partial stream
/// snapshots by response ID; output snapshots are cumulative, not deltas.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct ClaudeUsage {
    input: u64,
    input_reported: bool,
    cache_reported: bool,
    cache_write_reported: bool,
    output_reported: bool,
    model: Option<String>,
    cache_read: u64,
    cache_write: u64,
    output: u64,
}
impl ClaudeUsage {
    pub(crate) fn merge(&mut self, value: &Value) {
        self.input_reported |= value["input_tokens"].as_u64().is_some();
        self.cache_reported |= value["cache_read_input_tokens"].as_u64().is_some();
        self.cache_write_reported |= value["cache_creation_input_tokens"].as_u64().is_some();
        self.output_reported |= value["output_tokens"].as_u64().is_some();
        for (field, target) in [
            ("input_tokens", &mut self.input),
            ("cache_read_input_tokens", &mut self.cache_read),
            ("cache_creation_input_tokens", &mut self.cache_write),
        ] {
            if let Some(number) = value[field].as_u64() {
                *target = number;
            }
        }
        if let Some(output) = value["output_tokens"].as_u64() {
            // An assistant snapshot may still carry message_start's placeholder.
            self.output = self.output.max(output);
        }
    }
    pub(crate) fn snapshot(&self) -> Usage {
        let input = self
            .input
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write);
        Usage {
            input_tokens_known: self.input_reported
                && self.cache_reported
                && self.cache_write_reported,
            cached_input_tokens_known: self.cache_reported,
            output_tokens_known: self.output_reported,
            input_tokens: input,
            cached_input_tokens: self.cache_read,
            cache_write_input_tokens: self.cache_write_reported.then_some(self.cache_write),
            output_tokens: self.output,
            total_tokens: input.saturating_add(self.output),
            turn_output_tokens: Some(self.output),
            ..Default::default()
        }
    }
}

pub struct Protocol {
    intent: crate::commands::RequestIntent,
    provider: Provider,
    initialized: bool,
    codex_ready: bool,
    image_previews: crate::file_ref::ImagePreviews,
    acp: opencode::State,
    cwd: String,
    additional_directories: Vec<std::path::PathBuf>,
    prompt: String,
    native_id: Option<String>,
    model: Option<String>,
    permission: PermissionLevel,
    tool_policy: ToolPolicy,
    /// Design conversation: writes stay inside `cwd`; see design_confinement.
    design_confined: bool,
    codex_automation_config_pending: bool,
    reasoning_effort: crate::providers::ReasoningEffort,
    codex_reasoning: reasoning::CodexReasoning,
    codex_async_input: Option<codex_async_input::PendingInput>,
    codex_fork_id: Option<String>,
    codex_model_switch: codex_model_switch::Recovery,
    codex_provider_resume_retried: bool,
    agents: subagents::Agents,
    route: crate::providers::RuntimeRoute,
    text_only: bool,
    thread_id: Option<String>,
    turn_id: Option<String>,
    claude_message: String,
    claude_compaction_completed: bool,
    claude_file_proposals: file_proposals::Streams,
    claude_usage: std::collections::HashMap<String, ClaudeUsage>,
    claude_latest_usage: Option<String>,
    claude_usage_message: Option<String>,
    claude_text_blocks: claude_blocks::Blocks,
    claude_thinking_blocks: claude_blocks::Blocks,
    claude_task_list: crate::task_list::claude::Tracker,
    claude_continuation: claude_continuation::Continuation,
    tool_inputs: std::collections::HashMap<String, Value>,
    presentation: presentation::Presentation,
    #[cfg(test)]
    pub approval_test: bool,
    #[cfg(test)]
    pub test_model: Option<String>,
    #[cfg(test)]
    pub test_permission_mode: Option<String>,
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}
/// Keep the native cause and top-level retry flag for localized presentation.
/// Reducing this to a message string loses retry state and diagnostic details.
fn codex_error_diagnostic(params: &Value) -> crate::failure::StreamFailure {
    crate::failure::StreamFailure::codex(params)
}
/// `modelUsage` is keyed by the requested model (e.g. a ccs/proxy alias), while
/// assistant messages carry the upstream model; `canonicalModel` links the two.
fn claude_context_window(model_usage: &Value, model: &str) -> Option<u64> {
    let window = |entry: &Value| entry["contextWindow"].as_u64().filter(|w| *w > 0);
    window(&model_usage[model]).or_else(|| {
        let mut matches = model_usage
            .as_object()?
            .values()
            .filter(|entry| entry["canonicalModel"].as_str() == Some(model))
            .filter_map(window);
        let first = matches.next()?;
        // Ambiguous canonical matches (different windows) are not trusted.
        matches.all(|w| w == first).then_some(first)
    })
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap_or_default()
}

pub(crate) fn is_mcp_tool_name(name: &str) -> bool {
    name.strip_prefix("mcp__")
        .and_then(|name| name.split_once("__"))
        .is_some_and(|(server, tool)| !server.is_empty() && !tool.is_empty())
}

pub(crate) fn is_web_tool_name(name: &str) -> bool {
    matches!(
        name,
        "WebSearch" | "WebFetch" | "web_search" | "web_fetch" | "websearch" | "webfetch"
    )
}

fn id_text(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| v.to_string())
}

impl Protocol {
    pub fn new(provider: Provider, cwd: String, prompt: String, native_id: Option<String>) -> Self {
        Self {
            intent: Default::default(),
            provider,
            initialized: false,
            codex_ready: false,
            image_previews: Default::default(),
            acp: Default::default(),
            cwd,
            additional_directories: Vec::new(),
            prompt,
            native_id,
            model: None,
            reasoning_effort: Default::default(),
            codex_reasoning: Default::default(),
            codex_async_input: None,
            codex_fork_id: None,
            codex_model_switch: Default::default(),
            codex_provider_resume_retried: false,
            agents: Default::default(),
            route: Default::default(),
            permission: PermissionLevel::default(),
            tool_policy: ToolPolicy::default(),
            design_confined: false,
            codex_automation_config_pending: false,
            text_only: false,
            thread_id: None,
            turn_id: None,
            claude_message: String::new(),
            claude_compaction_completed: false,
            claude_file_proposals: Default::default(),
            claude_usage: Default::default(),
            claude_latest_usage: None,
            claude_usage_message: None,
            claude_text_blocks: Default::default(),
            claude_thinking_blocks: Default::default(),
            claude_task_list: Default::default(),
            claude_continuation: Default::default(),
            tool_inputs: Default::default(),
            presentation: Default::default(),
            #[cfg(test)]
            approval_test: false,
            #[cfg(test)]
            test_model: None,
            #[cfg(test)]
            test_permission_mode: None,
        }
    }
    pub fn with_model(mut self, model: Option<String>) -> Self {
        self.model = model;
        self
    }
    pub fn with_intent(mut self, intent: crate::commands::RequestIntent) -> Self {
        self.intent = intent;
        self
    }
    #[cfg(test)]
    pub(crate) fn provider(&self) -> Provider {
        self.provider
    }
    pub fn with_permission(mut self, permission: PermissionLevel) -> Self {
        self.permission = self.confined_permission(self.tool_policy.permission(permission));
        self
    }
    pub fn with_tool_policy(mut self, tool_policy: ToolPolicy) -> Self {
        self.tool_policy = tool_policy;
        self.permission = self.confined_permission(tool_policy.permission(self.permission));
        self
    }
    /// Design conversations can narrow access but can never escalate.
    pub fn with_design_confinement(mut self, confined: bool) -> Self {
        self.design_confined = confined;
        self.permission = self.confined_permission(self.permission);
        self
    }
    fn confined_permission(&self, permission: PermissionLevel) -> PermissionLevel {
        if self.design_confined && permission == PermissionLevel::FullAccess {
            PermissionLevel::WorkspaceWrite
        } else {
            permission
        }
    }
    pub fn with_additional_directories(mut self, directories: Vec<std::path::PathBuf>) -> Self {
        self.additional_directories = directories;
        self
    }
    pub fn with_options(
        mut self,
        effort: crate::providers::ReasoningEffort,
        route: crate::providers::RuntimeRoute,
    ) -> Self {
        self.reasoning_effort = effort;
        if self.model.is_none() {
            self.model = route.default_model.clone();
        }
        self.route = route;
        self
    }
    pub fn environment(&self) -> &std::collections::BTreeMap<String, String> {
        &self.route.env
    }
    /// An explicit full-access selection may also authorize the current turn's
    /// approval gates. It does not pretend to reconfigure a running CLI sandbox.
    pub fn enable_full_access(&mut self) {
        if !self.text_only && !self.design_confined && self.tool_policy != ToolPolicy::Automation {
            self.permission = PermissionLevel::FullAccess;
        }
    }
    pub fn automatic_approval(&self, approval: &Approval) -> Option<bool> {
        if approval.is_user_input() {
            return self.text_only.then_some(false);
        }
        if self.text_only
            || self.tool_policy == ToolPolicy::Automation
            || (self.design_confined && self.permission == PermissionLevel::ReadOnly)
        {
            Some(false)
        } else if approval.kind == ApprovalKind::McpTool {
            Some(
                approval.allow_once
                    || opencode::permission_option(approval, "allow_always").is_some(),
            )
        } else if self.permission == PermissionLevel::ReadOnly {
            Some(false)
        } else if self.design_confined && self.provider == Provider::Claude {
            // Claude has no native write sandbox: settle path-checkable tools
            // here and leave unverifiable commands to the user.
            design_confinement::claude_decision(&self.cwd, approval)
        } else if self.permission == PermissionLevel::WorkspaceWrite
            && self.provider == Provider::Codex
        {
            // Explicit native approval fixtures use an untrusted/read-only
            // profile to exercise the broker instead of ordinary workspace chat.
            #[cfg(test)]
            if self.approval_test {
                return None;
            }
            // In-sandbox tools need no approval. A request here would extend
            // the workspace grant, so never offer an unrestricted retry.
            Some(false)
        } else if self.permission == PermissionLevel::WorkspaceWrite
            && approval.kind == ApprovalKind::ClaudeTool
            && serde_json::from_str::<Value>(&approval.detail)
                .ok()
                .is_some_and(|request| is_web_tool_name(text(&request, "tool_name")))
        {
            Some(approval.allow_once)
        } else if self.permission == PermissionLevel::FullAccess {
            // Fully authorized runs never fall back to a UI permission gate.
            // Some CLI versions offer only a session/permanent allow option;
            // if no recognized grant is offered, safely decline instead.
            Some(
                approval.allow_once
                    || match approval.kind {
                        ApprovalKind::Command | ApprovalKind::FileChange => {
                            approval.input["availableDecisions"]
                                .as_array()
                                .is_some_and(|items| {
                                    items
                                        .iter()
                                        .any(|item| item.as_str() == Some("acceptForSession"))
                                })
                        }
                        ApprovalKind::OpenCodeTool | ApprovalKind::QoderTool => {
                            opencode::permission_option(approval, "allow_always").is_some()
                        }
                        ApprovalKind::Permissions
                        | ApprovalKind::GeminiTool
                        | ApprovalKind::ClaudeTool
                        | ApprovalKind::McpTool => false,
                        ApprovalKind::CodexUserInput
                        | ApprovalKind::CodexAsyncUserInput
                        | ApprovalKind::ClaudeUserInput
                        | ApprovalKind::OpenCodeUserInput
                        | ApprovalKind::QoderUserInput => false,
                    },
            )
        } else {
            None
        }
    }
    pub fn text_only(mut self) -> Self {
        self.text_only = true;
        self
    }
    fn codex_workspace_writable_roots(&self) -> Vec<String> {
        let mut roots = vec![self.cwd.clone()];
        let workspace = std::path::Path::new(&self.cwd);
        // Native sandboxes protect configuration and Git metadata even within
        // a writable root. Grant those local directories explicitly, including
        // ones not created yet, but never follow a link or a worktree .git file.
        if workspace.is_absolute()
            && let Ok(root) = std::fs::canonicalize(workspace)
        {
            for name in [".git", ".agents", ".codex", ".aws"] {
                let path = workspace.join(name);
                let local = match std::fs::symlink_metadata(&path) {
                    Ok(meta) => {
                        meta.is_dir()
                            && std::fs::canonicalize(&path)
                                .is_ok_and(|resolved| resolved == root.join(name))
                    }
                    Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                };
                if local && let Some(path) = path.to_str() {
                    roots.push(path.to_string());
                }
            }
        }
        if !self.text_only
            && self.tool_policy == ToolPolicy::Chat
            && self.permission == PermissionLevel::WorkspaceWrite
            && !self.design_confined
        {
            for directory in &self.additional_directories {
                if directory.is_absolute() {
                    let path = crate::workspace_files::display_path(directory);
                    if !roots.contains(&path) {
                        roots.push(path);
                    }
                }
            }
        }
        roots
    }

    fn codex_config(&self) -> serde_json::Map<String, Value> {
        let mut config = self.route.config.clone();
        if self.design_confined
            && self.tool_policy == ToolPolicy::Chat
            && !self.text_only
            && self.permission == PermissionLevel::WorkspaceWrite
            && let Some(server) = &self.route.design_server
        {
            config.insert("mcp_servers.conduit_design".into(), server.clone());
        }
        if !self.text_only && self.permission == PermissionLevel::WorkspaceWrite {
            // Apply the same boundary to process startup, new threads and
            // resumes. Selected routes must not add external writable roots.
            config.retain(|key, _| {
                key != "sandbox_workspace_write" && !key.starts_with("sandbox_workspace_write.")
            });
            config.insert("web_search".into(), json!("live"));
            config.insert("sandbox_workspace_write.network_access".into(), json!(true));
            config.insert(
                "sandbox_workspace_write.writable_roots".into(),
                json!(self.codex_workspace_writable_roots()),
            );
            config.insert(
                "sandbox_workspace_write.exclude_tmpdir_env_var".into(),
                json!(true),
            );
            config.insert(
                "sandbox_workspace_write.exclude_slash_tmp".into(),
                json!(true),
            );
        }
        // Conduit renders structured questions in ordinary chat as well as plan
        // mode. Enable the CLI tool before a thread is started or resumed.
        config.insert(
            "features.default_mode_request_user_input".into(),
            json!(!self.text_only),
        );
        // That flag is Conduit's choice, so the CLI's "under-development
        // features enabled" warning is not something the user can act on.
        if !self.text_only {
            config.insert("suppress_unstable_features_warning".into(), json!(true));
        }
        if self.tool_policy == ToolPolicy::Automation {
            // Extensions and hooks can perform external writes outside the file sandbox.
            for key in [
                "features.apps",
                "features.plugins",
                "features.hooks",
                "features.multi_agent",
            ] {
                config.insert(key.into(), json!(false));
            }
        }
        config
    }
    fn claude_permission_mode(&self) -> &str {
        #[cfg(test)]
        if let Some(mode) = &self.test_permission_mode {
            return mode;
        }
        self.permission.claude_permission_mode()
    }
    pub fn args(&self) -> Vec<String> {
        if self.opencode_text_run() {
            let mut args = vec![
                "run".into(),
                "--pure".into(),
                "--format".into(),
                "json".into(),
            ];
            if let Some(model) = &self.model {
                args.extend(["--model".into(), model.clone()]);
            }
            return args;
        }
        match self.provider {
            Provider::Qoder | Provider::Gemini => unreachable!("Engine uses its own CliAdapter"),
            Provider::OpenCode => vec![
                "acp".into(),
                "--pure".into(),
                "--hostname".into(),
                "127.0.0.1".into(),
                "--port".into(),
                self.acp.port().to_string(),
                "--mdns=false".into(),
                "--cwd".into(),
                self.cwd.clone(),
            ],
            Provider::Codex => {
                let mut args = vec!["app-server".into(), "--stdio".into()];
                // Resume checks the process provider before applying request
                // overrides, so the selected route must also be set at startup.
                for (key, value) in &self.codex_config() {
                    let value = toml::Value::try_from(value)
                        .expect("runtime route config must contain TOML-compatible values");
                    args.extend(["-c".into(), format!("{key}={value}")]);
                }
                if let Some(model) = &self.model {
                    args.extend([
                        "-c".into(),
                        format!("model={}", toml::Value::String(model.clone())),
                    ]);
                }
                args
            }
            Provider::Claude => {
                let mut args: Vec<String> = [
                    "--print",
                    "--verbose",
                    "--output-format",
                    "stream-json",
                    "--input-format",
                    "stream-json",
                    "--include-partial-messages",
                    "--permission-prompt-tool",
                    "stdio",
                    "--permission-mode",
                ]
                .map(String::from)
                .into();
                args.push(self.claude_permission_mode().into());
                if self.design_confined
                    && self.tool_policy == ToolPolicy::Chat
                    && !self.text_only
                    && self.permission == PermissionLevel::WorkspaceWrite
                    && let Some(server) = &self.route.design_server
                {
                    args.extend([
                        "--mcp-config".into(),
                        json!({"mcpServers":{"conduit_design":server}}).to_string(),
                    ]);
                }
                if !self.text_only
                    && self.tool_policy == ToolPolicy::Chat
                    && self.permission != PermissionLevel::ReadOnly
                    && !self.design_confined
                {
                    for directory in &self.additional_directories {
                        if directory.is_absolute() {
                            args.extend([
                                "--add-dir".into(),
                                crate::workspace_files::display_path(directory),
                            ]);
                        }
                    }
                }
                if self.permission == PermissionLevel::FullAccess && !self.text_only {
                    args.push("--dangerously-skip-permissions".into());
                }
                if self.permission == PermissionLevel::ReadOnly && !self.text_only {
                    args.extend(
                        [
                            "--tools",
                            "Read,Glob,Grep,AskUserQuestion",
                            "--settings",
                            "{\"disableAllHooks\":true}",
                        ]
                        .map(String::from),
                    );
                    if !matches!(self.intent, crate::commands::RequestIntent::Command(_)) {
                        args.push("--disable-slash-commands".into());
                    }
                }
                if let Some(effort) = self.reasoning_effort.wire() {
                    args.extend(["--effort".into(), effort.into()]);
                }
                if self.tool_policy == ToolPolicy::Automation {
                    args.extend(
                        ["--strict-mcp-config", "--mcp-config", "{\"mcpServers\":{}}"]
                            .map(String::from),
                    );
                }
                if self.text_only {
                    args.extend(
                        [
                            "--tools",
                            "",
                            "--strict-mcp-config",
                            "--disable-slash-commands",
                            "--no-session-persistence",
                            "--settings",
                            "{\"disableAllHooks\":true}",
                        ]
                        .map(String::from),
                    );
                }
                if let Some(model) = &self.model {
                    args.push("--model".into());
                    args.push(model.clone());
                }
                #[cfg(test)]
                if let Some(model) = &self.test_model {
                    args.push("--model".into());
                    args.push(model.clone());
                }
                if let Some(id) = &self.native_id {
                    args.push(format!("--resume={id}"));
                }
                args
            }
        }
    }
    pub fn prepare(&mut self) -> anyhow::Result<()> {
        if let crate::commands::RequestIntent::Fork(request) = &self.intent {
            anyhow::ensure!(
                self.provider == Provider::Codex
                    && self.native_id.is_none()
                    && !self.text_only
                    && request.valid(),
                conduit::i18n::text("branching.unsupported")
            );
        }
        anyhow::ensure!(
            matches!(self.intent, crate::commands::RequestIntent::Message)
                || (!self.text_only && self.provider.descriptor().commands.is_some()),
            conduit::i18n::text("commands.unsupported")
        );
        if self.provider == Provider::Codex
            && self.model.as_deref() == Some("gpt-6.3-astra")
            && !self.route.image_references.is_empty()
        {
            self.image_previews
                .prepare(
                    &mut self.prompt,
                    &std::mem::take(&mut self.route.image_references),
                )
                .map_err(|error| {
                    anyhow::anyhow!(conduit::i18n::format(
                        "failure.image_preview_failed",
                        &[("error", error.to_string())]
                    ))
                })?;
        }
        if self.provider == Provider::OpenCode {
            self.prepare_opencode()?;
        }
        if self.provider == Provider::Claude {
            self.validate_claude_command()?;
        }
        #[cfg(windows)]
        if self.provider == Provider::Codex
            && self.permission == PermissionLevel::WorkspaceWrite
            && !self.text_only
            && self.tool_policy != ToolPolicy::Automation
        {
            codex_windows::prepare(
                std::path::Path::new(&self.cwd),
                &self.codex_workspace_writable_roots(),
                &self.route.env,
            )?;
        }
        Ok(())
    }
    pub fn cancel_message(&self) -> Option<Value> {
        if self.provider != Provider::OpenCode
            || self.opencode_text_run()
            || self.acp.startup_pending()
        {
            return None;
        }
        let id = self.acp.session_id.as_ref()?;
        Some(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":id}}))
    }
    pub fn startup_pending(&self) -> bool {
        if self.provider == Provider::OpenCode && !self.text_only {
            self.acp.startup_pending()
        } else if self.provider == Provider::Codex {
            !self.codex_ready
        } else {
            !self.initialized
        }
    }
    pub fn opencode_text_run(&self) -> bool {
        self.provider == Provider::OpenCode && self.text_only
    }
    pub fn opencode_text_input(&self) -> Option<String> {
        self.opencode_text_run().then(|| self.prompt.clone())
    }
    pub fn initialize(&self) -> Value {
        match self.provider {
            Provider::Qoder | Provider::Gemini => unreachable!("Engine uses its own CliAdapter"),
            Provider::OpenCode => {
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}}})
            }
            Provider::Codex => {
                // Keep the native CLI identity in provider requests. The required
                // client version stays empty; Codex supplies its own engine version.
                json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"codex_cli_rs","version":""},"capabilities":{"experimentalApi":true}}})
            }
            Provider::Claude => {
                json!({"type":"control_request","request_id":"conduit-init","request":{"subtype":"initialize","hooks":{}}})
            }
        }
    }
    /// Decode explicitly published history with the same allowlist as live output.
    /// This entry point never runs handshake, approval, or task-control handlers.
    pub(crate) fn history_item(&mut self, item: &Value) -> Vec<Event> {
        let mut step = Step::new();
        match text(item, "type") {
            "agentMessage" => step.events.push(Event::Text {
                key: text(item, "id").into(),
                text: text(item, "text").into(),
            }),
            "reasoning" => self.codex_reasoning.complete(item, &mut step.events),
            _ => self.codex_item(item, true, &mut step),
        }
        step.events
    }

    pub fn accept(&mut self, value: Value) -> Step {
        self.initialized |= match self.provider {
            Provider::Qoder | Provider::Gemini => unreachable!("Engine uses its own CliAdapter"),
            Provider::Codex => {
                value["id"] == 1 && value.get("result").is_some() && value.get("error").is_none()
            }
            Provider::Claude => {
                value["type"] == "control_response"
                    && value["response"]["request_id"] == "conduit-init"
                    && value["response"]["subtype"] == "success"
            }
            Provider::OpenCode => self.text_only && value["type"] == "text",
        };
        let continuation =
            (self.provider == Provider::Claude).then(|| claude_continuation::Frame::of(&value));
        let mut step = match self.provider {
            Provider::Qoder | Provider::Gemini => unreachable!("Engine uses its own CliAdapter"),
            Provider::Codex => self.codex(value),
            // Synthetic timer frame: never parsed as CLI output.
            Provider::Claude if continuation.as_ref().is_some_and(|frame| frame.tick) => {
                Step::new()
            }
            Provider::Claude => self.claude(value),
            Provider::OpenCode => self.opencode(value),
        };
        if self.provider != Provider::OpenCode {
            self.agents.publish(&mut step);
        }
        if let Some(frame) = &continuation {
            self.track_claude_continuation(frame);
            self.hold_for_claude_continuation(&mut step);
        }
        if self.provider != Provider::OpenCode
            && step.done
            && step.error.is_none()
            && self.agents.active()
        {
            self.agents.main_done = true;
            step.done = false;
        } else if self.agents.main_done && !self.agents.active() && !self.claude_continuation.queued
        {
            step.done = true;
        }
        step
    }
    fn codex(&mut self, v: Value) -> Step {
        if matches!(self.intent, crate::commands::RequestIntent::Fork(_)) {
            return self.codex_fork(v);
        }
        let mut step = Step::new();
        if self.codex_async_interrupt_acknowledged(&v) {
            return step;
        }
        // Observer RPC failures belong to the child, not the main turn.
        if self.codex_agent_event(&v) {
            step.events.extend(self.codex_child_events(&v));
            return step;
        }
        if let Some(error) = v.get("error")
            && v.get("id").is_some()
        {
            if self.retry_codex_resume_provider(&v, &mut step) {
                return step;
            }
            step.done = true;
            step.error = Some(pretty(error));
            return step;
        }
        if self.accept_automation_config(&v, &mut step) {
            return step;
        }
        match v.get("id").and_then(Value::as_u64) {
            Some(1) if v.get("result").is_some() => {
                step.writes.push(json!({"method":"initialized"}));
                if self.tool_policy == ToolPolicy::Automation {
                    self.codex_automation_config_pending = true;
                    step.writes.push(json!({"id":automation::CONFIG_REQUEST,"method":"config/read","params":{"cwd":self.cwd,"includeLayers":false}}));
                } else {
                    step.writes.push(self.codex_start_thread());
                }
            }
            Some(2) if v.get("result").is_some() => {
                let id = v
                    .pointer("/result/thread/id")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if id.is_empty() {
                    step.done = true;
                    step.error = Some(
                        conduit::i18n::text_static("protocol.codex_returned_no_thread_id_task_not")
                            .into(),
                    );
                    return step;
                }
                if self
                    .native_id
                    .as_deref()
                    .is_some_and(|expected| expected != id)
                {
                    step.done = true;
                    step.error = Some(
                        conduit::i18n::text_static(
                            "protocol.codex_returned_a_different_thread_id_task",
                        )
                        .into(),
                    );
                    return step;
                }
                self.thread_id = Some(id.into());
                step.events.push(Event::NativeId(id.into()));
                if self.codex_command_ready(&mut step) {
                    self.codex_ready = step.done;
                    return step;
                }
                let mut params = json!({"threadId":id,"input":[{"type":"text","text":self.prompt,"text_elements":[]}]});
                if self.codex_model_switch.resume_saved_input() {
                    // The failed pre-turn compaction already persisted this prompt.
                    params["input"] = json!([]);
                }
                if let Some(model) = &self.model {
                    params["model"] = json!(model);
                }
                if !self.text_only {
                    params["summary"] = json!("auto");
                    params["approvalPolicy"] = json!(self.permission.codex_approval_policy());
                    params["sandboxPolicy"] = match self.permission {
                        PermissionLevel::ReadOnly => json!({"type":"readOnly"}),
                        PermissionLevel::WorkspaceWrite => {
                            json!({"type":"workspaceWrite","writableRoots":self.codex_workspace_writable_roots(),"networkAccess":true,"excludeTmpdirEnvVar":true,"excludeSlashTmp":true})
                        }
                        PermissionLevel::FullAccess => json!({"type":"dangerFullAccess"}),
                    };
                    #[cfg(test)]
                    if self.approval_test {
                        params.as_object_mut().unwrap().remove("approvalPolicy");
                        params.as_object_mut().unwrap().remove("sandboxPolicy");
                    }
                }
                if let Some(effort) = self.reasoning_effort.wire() {
                    params["effort"] = json!(effort);
                }
                if self.tool_policy == ToolPolicy::Automation {
                    params["approvalPolicy"] = json!("never");
                }
                step.writes
                    .push(json!({"id":3,"method":"turn/start","params":params}));
            }
            Some(3) if v.get("result").is_some() => {
                self.turn_id = v
                    .pointer("/result/turn/id")
                    .and_then(Value::as_str)
                    .map(String::from);
                self.codex_ready = self.turn_id.is_some()
                    || matches!(self.intent, crate::commands::RequestIntent::Command(_));
            }
            _ => {}
        }
        if v["method"] == "conduit/agentPoll" {
            step.writes = self.poll_subagents();
            return step;
        }
        let method = text(&v, "method");
        let p = &v["params"];
        let child_request =
            v.get("id").is_some() && self.agents.records.contains_key(text(p, "threadId"));
        // Ignore notifications belonging to a different thread or turn.
        if !child_request
            && let Some(id) = p.get("threadId").and_then(Value::as_str)
            && self
                .thread_id
                .as_deref()
                .is_some_and(|expected| expected != id)
        {
            return step;
        }
        let notification_turn = p
            .get("turnId")
            .and_then(Value::as_str)
            .or_else(|| p.pointer("/turn/id").and_then(Value::as_str));
        if !child_request
            && let (Some(expected), Some(actual)) = (self.turn_id.as_deref(), notification_turn)
            && expected != actual
        {
            return step;
        }
        if self.recover_codex_model_switch(&v, &mut step) {
            return step;
        }
        match method {
            "turn/started" => {
                self.turn_id = p
                    .pointer("/turn/id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                self.codex_ready = self.turn_id.is_some();
            }
            "item/completed"
                if self.codex_compacting() && p["item"]["type"] == "contextCompaction" =>
            {
                step.done = true;
                self.presentation.compacted(&mut step);
            }
            "item/agentMessage/delta" => step.events.push(Event::Delta {
                key: text(p, "itemId").into(),
                text: text(p, "delta").into(),
            }),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                self.codex_reasoning.delta(
                    p,
                    method == "item/reasoning/textDelta",
                    &mut step.events,
                );
            }
            "item/reasoning/summaryPartAdded" => self.codex_reasoning.summary_part(p),
            "item/started" | "item/completed" => {
                let item = &p["item"];
                let key = text(item, "id").to_string();
                let kind = text(item, "type");
                if kind == "agentMessage" {
                    if item["delivery"] == "async" && !item["questions"].is_null() {
                        self.accept_codex_async_input(p, &mut step);
                        return step;
                    }
                    if method == "item/completed" {
                        step.events.push(Event::Text {
                            key,
                            text: text(item, "text").into(),
                        });
                    }
                } else if kind == "exitedReviewMode" && method == "item/completed" {
                    step.events.push(Event::Text {
                        key,
                        text: text(item, "review").into(),
                    });
                } else if kind == "reasoning" {
                    if method == "item/completed" {
                        self.codex_reasoning.complete(item, &mut step.events);
                    } else {
                        self.codex_reasoning.start(item);
                    }
                } else {
                    self.codex_item(item, method == "item/completed", &mut step);
                }
            }
            "item/commandExecution/outputDelta" => step.events.push(Event::Tool {
                key: text(p, "itemId").into(),
                title: "命令输出".into(),
                detail: text(p, "delta").into(),
                status: "输出中".into(),
            }),
            "turn/plan/updated" => {
                let steps = p["plan"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| {
                        let label = text(entry, "step");
                        (!label.trim().is_empty())
                            .then(|| (label.to_string(), text(entry, "status").to_string()))
                    })
                    .collect();
                step.events.push(Event::Plan { steps });
            }
            "thread/tokenUsage/updated" => {
                let usage = &p["tokenUsage"];
                let number = |value: &Value| value.as_u64().unwrap_or(0);
                let total = &usage["total"];
                step.events.push(Event::Usage(Usage {
                    input_tokens_known: total["inputTokens"].as_u64().is_some(),
                    cached_input_tokens_known: total["cachedInputTokens"].as_u64().is_some(),
                    output_tokens_known: total["outputTokens"].as_u64().is_some(),
                    input_tokens: number(&total["inputTokens"]),
                    cached_input_tokens: number(&total["cachedInputTokens"]),
                    // OpenAI-style APIs have no cache-write category; known input
                    // therefore implies zero writes rather than an unknown count.
                    cache_write_input_tokens: total["cacheWriteInputTokens"]
                        .as_u64()
                        .or_else(|| total["inputTokens"].as_u64().map(|_| 0)),
                    output_tokens: number(&total["outputTokens"]),
                    total_tokens: number(&total["totalTokens"]),
                    context_window: number(&usage["modelContextWindow"]),
                    context_tokens: usage["last"]["totalTokens"].as_u64(),
                    ..Default::default()
                }));
            }
            "turn/completed" => {
                if self.codex_async_input_completed(p, &mut step) {
                    return step;
                }
                if self.codex_compacting() && self.turn_id.is_none() {
                    return step;
                }
                step.done = true;
                if text(&p["turn"], "status") != "completed" {
                    step.error = Some(
                        p["turn"]
                            .get("error")
                            .filter(|v| !v.is_null())
                            .map(pretty)
                            .unwrap_or_else(|| text(&p["turn"], "status").into()),
                    );
                } else if let (Some(thread_id), Some(turn_id)) =
                    (p.get("threadId").and_then(Value::as_str), notification_turn)
                    && self.thread_id.as_deref() == Some(thread_id)
                    && self.turn_id.as_deref() == Some(turn_id)
                {
                    step.events.push(Event::NativeTurnCompleted {
                        thread_id: thread_id.into(),
                        turn_id: turn_id.into(),
                    });
                }
            }
            "error" => {
                step.events.push(Event::Failure(codex_error_diagnostic(p)));
            }
            "serverRequest/resolved" => {
                if let Some(id) = p
                    .get("requestId")
                    .filter(|v| v.is_string() || v.is_i64() || v.is_u64())
                {
                    step.events.push(Event::ApprovalCancelled(id_text(id)));
                }
            }
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                if !v
                    .get("id")
                    .is_some_and(|v| v.is_string() || v.is_i64() || v.is_u64())
                {
                    step.done = true;
                    step.error = Some(
                        conduit::i18n::text_static(
                            "protocol.codex_approval_request_is_missing_a_valid",
                        )
                        .into(),
                    );
                    return step;
                }
                let mut details = p.clone();
                if let Some(input) = self.tool_inputs.get(text(p, "itemId")) {
                    details["toolInput"] = input.clone();
                }
                step.events.push(Event::Approval(Approval {
                    id: id_text(&v["id"]),
                    wire_id: v["id"].clone(),
                    input: p.clone(),
                    title: if p
                        .get("networkApprovalContext")
                        .is_some_and(|v| !v.is_null())
                    {
                        conduit::i18n::text_static("protocol.request_for_network_access")
                    } else if method.contains("commandExecution") {
                        conduit::i18n::text_static("protocol.request_to_run_a_command")
                    } else {
                        conduit::i18n::text_static("protocol.request_to_modify_files")
                    }
                    .into(),
                    detail: pretty(&details),
                    allow_once: p
                        .get("availableDecisions")
                        .and_then(Value::as_array)
                        .is_none_or(|decisions| {
                            decisions.iter().any(|v| v.as_str() == Some("accept"))
                        }),
                    kind: if method.contains("commandExecution") {
                        ApprovalKind::Command
                    } else {
                        ApprovalKind::FileChange
                    },
                }));
            }
            "item/tool/requestUserInput" => {
                self.accept_user_input(
                    &v["id"],
                    p.clone(),
                    ApprovalKind::CodexUserInput,
                    &mut step,
                );
            }
            "mcpServer/elicitation/request"
                if p["_meta"]["codex_approval_kind"] == "mcp_tool_call"
                    && p["_meta"]["codex_requires_user_input"] != true
                    && p["mode"] == "form"
                    && p["requestedSchema"]["type"] == "object"
                    && p["requestedSchema"]["properties"]
                        .as_object()
                        .is_some_and(|properties| properties.is_empty())
                    && p["requestedSchema"]["required"]
                        .as_array()
                        .is_none_or(|required| required.is_empty())
                    && v.get("id").is_some_and(|id| {
                        id.is_i64() || id.is_u64() || id.as_str().is_some_and(|id| !id.is_empty())
                    }) =>
            {
                // Codex wraps tool confirmations in MCP elicitation requests.
                // Only its explicit tool-approval marker authorizes an empty
                // response; actual forms/authentication still require input.
                step.events.push(Event::Approval(Approval {
                    id: id_text(&v["id"]),
                    wire_id: v["id"].clone(),
                    input: p.clone(),
                    title: text(p, "message").into(),
                    detail: pretty(p),
                    allow_once: true,
                    kind: ApprovalKind::McpTool,
                }));
            }
            "item/permissions/requestApproval" => {
                if !v
                    .get("id")
                    .is_some_and(|v| v.is_string() || v.is_i64() || v.is_u64())
                {
                    step.done = true;
                    step.error = Some(
                        conduit::i18n::text_static(
                            "protocol.codex_permission_expansion_request_is_missing_a",
                        )
                        .into(),
                    );
                    return step;
                }
                // Codex asks to extend the sandbox (additional network or
                // filesystem access) beyond the current permission profile.
                // Approving echoes the requested profile back for this turn;
                // denying grants an empty profile (the schema has no deny enum
                // and an unknown scope value would fail deserialization).
                let mut details = p.clone();
                if let Some(input) = self.tool_inputs.get(text(p, "itemId")) {
                    details["toolInput"] = input.clone();
                }
                step.events.push(Event::Approval(Approval {
                    id: id_text(&v["id"]),
                    wire_id: v["id"].clone(),
                    input: p.clone(),
                    title: conduit::i18n::text_static("protocol.request_for_expanded_permissions")
                        .into(),
                    detail: pretty(&details),
                    allow_once: true,
                    kind: ApprovalKind::Permissions,
                }));
            }
            _ if v.get("id").is_some() && !method.is_empty() => {
                // Unknown interactive protocols are rejected, never silently approved.
                step.writes.push(json!({"id":v["id"],"error":{"code":-32601,"message":conduit::i18n::text("protocol.unsupported_interaction_reply")}}));
                step.events.push(Event::Notice(conduit::i18n::format(
                    "protocol.unsupported_cli_interaction",
                    &[("method", method.to_string())],
                )));
            }
            _ => self.codex_notification(method, p, &mut step),
        }
        step
    }
    fn claude(&mut self, v: Value) -> Step {
        let mut step = Step::new();
        if let Some(id) = v
            .get("session_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            if self
                .native_id
                .as_deref()
                .is_some_and(|expected| expected != id)
            {
                step.done = true;
                step.error = Some(
                    conduit::i18n::text_static(
                        "protocol.claude_returned_a_different_session_id_stopped",
                    )
                    .into(),
                );
                return step;
            }
            if self.thread_id.as_deref() != Some(id) {
                self.thread_id = Some(id.into());
                step.events.push(Event::NativeId(id.into()));
            }
        }
        if self.claude_agent_event(&v) {
            return step;
        }
        if !self.text_only {
            step.events.extend(self.claude_file_proposals.accept(&v));
            step.events.extend(
                self.claude_task_list
                    .accept(&v)
                    .into_iter()
                    .map(Event::Tasks),
            );
        }
        match text(&v, "type") {
            "control_response" if text(&v["response"], "request_id") == "conduit-init" => {
                if text(&v["response"], "subtype") == "error" {
                    step.done = true;
                    step.error = Some(pretty(&v["response"]));
                } else if !self.claude_command_ready(&mut step) {
                    step.writes.push(
                        json!({"type":"user","message":{"role":"user","content":self.prompt}}),
                    );
                }
            }
            "stream_event" => {
                let event = &v["event"];
                let event_type = text(event, "type");
                let block_index = event["index"].as_u64().unwrap_or(0);
                if event_type == "message_start" {
                    self.claude_message = text(&event["message"], "id").into();
                    if v["parent_tool_use_id"].is_null() {
                        let id = self.claude_message.clone();
                        self.claude_usage_message = Some(id.clone());
                        self.update_claude_usage(&id, &event["message"]["usage"], &mut step);
                        self.claude_usage_model(&id, &event["message"]);
                    }
                }
                if event_type == "content_block_start"
                    && text(&event["content_block"], "type") == "text"
                {
                    self.claude_text_blocks
                        .stream(&self.claude_message, block_index);
                }
                if !self.text_only
                    && event_type == "content_block_start"
                    && text(&event["content_block"], "type") == "thinking"
                {
                    let ordinal = self
                        .claude_thinking_blocks
                        .stream(&self.claude_message, block_index);
                    step.events.push(Event::ReasoningSummary {
                        key: format!("{}-thinking-{ordinal}", self.claude_message),
                        text: text(&event["content_block"], "thinking").into(),
                        summary_index: 0,
                        snapshot: false,
                        replace: false,
                        summary: false,
                        elapsed_ms: None,
                    });
                }
                match event_type {
                    "content_block_delta"
                        if !self.text_only && text(&event["delta"], "type") == "thinking_delta" =>
                    {
                        let ordinal = self
                            .claude_thinking_blocks
                            .stream(&self.claude_message, block_index);
                        step.events.push(Event::ReasoningSummary {
                            key: format!("{}-thinking-{ordinal}", self.claude_message),
                            text: text(&event["delta"], "thinking").into(),
                            summary_index: 0,
                            snapshot: false,
                            replace: false,
                            summary: false,
                            elapsed_ms: None,
                        });
                    }
                    "content_block_stop" => {
                        if let Some(ordinal) = self
                            .claude_thinking_blocks
                            .streamed(&self.claude_message, block_index)
                        {
                            step.events.push(Event::ReasoningSummary {
                                key: format!("{}-thinking-{ordinal}", self.claude_message),
                                text: String::new(),
                                summary_index: 0,
                                snapshot: true,
                                replace: false,
                                summary: false,
                                elapsed_ms: None,
                            });
                        }
                    }
                    "message_delta" if v["parent_tool_use_id"].is_null() => {
                        if let Some(id) = self.claude_usage_message.clone() {
                            self.update_claude_usage(&id, &event["usage"], &mut step);
                        }
                    }
                    "content_block_delta" if text(&event["delta"], "type") == "text_delta" => {
                        let ordinal = self
                            .claude_text_blocks
                            .stream(&self.claude_message, block_index);
                        step.events.push(Event::Delta {
                            key: format!("{}-{}", self.claude_message, ordinal),
                            text: text(&event["delta"], "text").into(),
                        })
                    }
                    "content_block_start"
                        if text(&event["content_block"], "type") == "tool_use" =>
                    {
                        let block = &event["content_block"];
                        self.claude_task_input(block);
                        step.events.push(self.claude_task_tool_event(Event::Tool {
                            key: text(block, "id").into(),
                            title: text(block, "name").into(),
                            detail: String::new(),
                            status: "运行中".into(),
                        }));
                    }
                    _ => {}
                }
            }
            "assistant" => {
                if let Some(error) = v["error"].as_str().filter(|error| !error.is_empty()) {
                    step.events
                        .push(Event::Failure(presentation::bounded(error).into()));
                }
                let message = &v["message"];
                let id = text(message, "id");
                if v["parent_tool_use_id"].is_null() {
                    self.update_claude_usage(id, &message["usage"], &mut step);
                    self.claude_usage_model(id, message);
                }
                if let Some(blocks) = message["content"].as_array() {
                    let uuid = text(&v, "uuid");
                    let aggregate = blocks.len() > 1;
                    let mut text_ordinal = 0usize;
                    let mut thinking_ordinal = 0usize;
                    for block in blocks.iter() {
                        match text(block, "type") {
                            "thinking" if !self.text_only => {
                                let ordinal = self.claude_thinking_blocks.snapshot(
                                    id,
                                    uuid,
                                    thinking_ordinal,
                                    aggregate,
                                );
                                step.events.push(Event::ReasoningSummary {
                                    key: format!("{id}-thinking-{ordinal}"),
                                    text: text(block, "thinking").into(),
                                    summary_index: 0,
                                    snapshot: true,
                                    replace: true,
                                    summary: false,
                                    elapsed_ms: None,
                                });
                                thinking_ordinal += 1;
                            }
                            "text" => {
                                let ordinal = self.claude_text_blocks.snapshot(
                                    id,
                                    uuid,
                                    text_ordinal,
                                    aggregate,
                                );
                                step.events.push(Event::Text {
                                    key: format!("{id}-{ordinal}"),
                                    text: text(block, "text").into(),
                                });
                                text_ordinal += 1;
                            }
                            "tool_use" => {
                                step.events.push(self.claude_task_tool_event(Event::Tool {
                                    key: text(block, "id").into(),
                                    title: text(block, "name").into(),
                                    detail: String::new(),
                                    status: "运行中".into(),
                                }))
                            }
                            _ => {}
                        }
                        if text(block, "type") == "tool_use" {
                            self.claude_task_input(block);
                            step.events.push(Event::ToolInput {
                                key: text(block, "id").into(),
                                input: pretty(&block["input"]),
                            });
                        }
                    }
                }
            }
            "user" => {
                if let Some(blocks) = v.pointer("/message/content").and_then(Value::as_array) {
                    for block in blocks.iter().filter(|b| text(b, "type") == "tool_result") {
                        self.claude_task_result(
                            text(block, "tool_use_id"),
                            if blocks.len() == 1 {
                                &v["tool_use_result"]
                            } else {
                                &Value::Null
                            },
                            block["is_error"] == true,
                        );
                        step.events.push(self.claude_task_tool_event(Event::Tool {
                            key: text(block, "tool_use_id").into(),
                            title: String::new(),
                            detail: if let Some(t) = block["content"].as_str() {
                                t.into()
                            } else {
                                pretty(&block["content"])
                            },
                            status: if block["is_error"].as_bool().unwrap_or(false)
                                || (blocks.len() == 1 && v["tool_use_result"]["success"] == false)
                            {
                                crate::message_status::ToolStatus::Failed
                            } else {
                                crate::message_status::ToolStatus::Completed
                            },
                        }));
                    }
                }
            }
            "control_request" => {
                let request = &v["request"];
                let id = text(&v, "request_id");
                if text(request, "subtype") == "can_use_tool" {
                    if id.is_empty() {
                        step.done = true;
                        step.error = Some(
                            conduit::i18n::text_static(
                                "protocol.claude_approval_request_is_missing_a_valid",
                            )
                            .into(),
                        );
                        return step;
                    }
                    if text(request, "tool_name") == "AskUserQuestion" {
                        self.accept_user_input(
                            &json!(id),
                            request["input"].clone(),
                            ApprovalKind::ClaudeUserInput,
                            &mut step,
                        );
                        return step;
                    }
                    step.events.push(Event::Approval(Approval {
                        id: id.into(),
                        wire_id: json!(id),
                        title: conduit::i18n::format(
                            "protocol.request_to_use",
                            &[("arg0", text(request, "tool_name").to_string())],
                        ),
                        detail: pretty(request),
                        input: request["input"].clone(),
                        allow_once: true,
                        kind: if is_mcp_tool_name(text(request, "tool_name")) {
                            ApprovalKind::McpTool
                        } else {
                            ApprovalKind::ClaudeTool
                        },
                    }));
                } else {
                    step.writes.push(json!({"type":"control_response","response":{"subtype":"error","request_id":id,"error":"Unsupported control request"}}));
                    step.events.push(Event::Notice(conduit::i18n::format(
                        "protocol.unsupported_claude_control_request",
                        &[("arg0", text(request, "subtype").to_string())],
                    )));
                }
            }
            "control_cancel_request" => step
                .events
                .push(Event::ApprovalCancelled(text(&v, "request_id").into())),
            "result" => {
                self.finish_claude_background_tasks();
                // result.usage is the main agent's final turn total. modelUsage
                // can include resumed history/subagents and must not be added.
                if v["usage"].is_object() {
                    let mut final_usage = ClaudeUsage::default();
                    final_usage.merge(&v["usage"]);
                    let mut usage = final_usage.snapshot();
                    usage.context_tokens = self.claude_context_tokens();
                    // Only the latest main-agent model's window is applicable.
                    // Do not sum modelUsage (it may include history/subagents).
                    usage.context_window = self
                        .claude_latest_usage
                        .as_ref()
                        .and_then(|id| self.claude_usage.get(id))
                        .and_then(|response| response.model.as_ref())
                        .and_then(|model| claude_context_window(&v["modelUsage"], model))
                        .unwrap_or(0);
                    step.events.push(Event::Usage(usage));
                }
                step.done = true;
                if v["is_error"].as_bool().unwrap_or(false)
                    || text(&v, "subtype").starts_with("error")
                {
                    step.error = Some(
                        v.get("errors")
                            .map(pretty)
                            .unwrap_or_else(|| text(&v, "result").into()),
                    );
                } else if matches!(self.intent, crate::commands::RequestIntent::Command(_))
                    && !self.claude_compaction_completed
                {
                    step.error = Some(conduit::i18n::text("protocol.compaction_failed"));
                }
            }
            _ => self.claude_notification(&v, &mut step),
        }
        step
    }
    fn claude_context_tokens(&self) -> Option<u64> {
        self.claude_latest_usage
            .as_ref()
            .and_then(|id| self.claude_usage.get(id))
            .filter(|usage| usage.input_reported)
            .map(|usage| usage.snapshot().total_tokens)
    }

    fn claude_usage_model(&mut self, id: &str, message: &Value) {
        if let Some(usage) = self.claude_usage.get_mut(id)
            && let Some(model) = message["model"].as_str()
        {
            usage.model = Some(model.into());
        }
    }

    fn update_claude_usage(&mut self, id: &str, value: &Value, step: &mut Step) {
        if id.is_empty() || !value.is_object() {
            return;
        }
        if !self.claude_usage.contains_key(id) {
            self.claude_latest_usage = Some(id.into());
        }
        self.claude_usage.entry(id.into()).or_default().merge(value);
        let mut total = Usage {
            input_tokens_known: self
                .claude_usage
                .values()
                .all(|u| u.snapshot().input_tokens_known),
            cached_input_tokens_known: self.claude_usage.values().all(|u| u.cache_reported),
            cache_write_input_tokens: self
                .claude_usage
                .values()
                .all(|u| u.cache_write_reported)
                .then_some(0),
            output_tokens_known: self.claude_usage.values().all(|u| u.output_reported),
            ..Default::default()
        };
        for response in self.claude_usage.values() {
            let usage = response.snapshot();
            total.input_tokens = total.input_tokens.saturating_add(usage.input_tokens);
            total.cached_input_tokens = total
                .cached_input_tokens
                .saturating_add(usage.cached_input_tokens);
            total.output_tokens = total.output_tokens.saturating_add(usage.output_tokens);
            if let Some(written) = total.cache_write_input_tokens.as_mut() {
                *written = written.saturating_add(usage.cache_write_input_tokens.unwrap_or(0));
            }
        }
        total.total_tokens = total.input_tokens.saturating_add(total.output_tokens);
        total.turn_output_tokens = Some(total.output_tokens);
        total.context_tokens = self.claude_context_tokens();
        step.events.push(Event::Usage(total));
    }

    pub fn approval_response(&self, approval: &Approval, allow: bool) -> Value {
        if approval.is_user_input() {
            // A permission click cannot supply an answer to a question.
            return self.user_input_cancel_response(approval);
        }
        let allow = allow && self.tool_policy != ToolPolicy::Automation;
        match self.provider {
            Provider::Qoder | Provider::Gemini => unreachable!("Engine uses its own CliAdapter"),
            Provider::OpenCode => opencode::approval_response_with_fallback(
                approval,
                allow,
                !self.text_only
                    && (self.permission == PermissionLevel::FullAccess
                        || approval.kind == ApprovalKind::McpTool),
            ),
            Provider::Codex => match approval.kind {
                ApprovalKind::McpTool => {
                    let allow = allow && !self.text_only;
                    json!({"id":approval.wire_id,"result":{
                        "action":if allow { "accept" } else { "decline" },
                        "content": if allow { json!({}) } else { Value::Null }
                    }})
                }
                ApprovalKind::Command | ApprovalKind::FileChange => {
                    let decision = if !allow {
                        "decline"
                    } else if approval.allow_once {
                        "accept"
                    } else if self.permission == PermissionLevel::FullAccess
                        && self.automatic_approval(approval) == Some(true)
                    {
                        "acceptForSession"
                    } else {
                        "decline"
                    };
                    json!({"id":approval.wire_id,"result":{"decision":decision}})
                }
                ApprovalKind::Permissions => {
                    // Grant nothing on denial: the response schema has no deny
                    // enum, an empty profile is the documented safe denial.
                    let permissions = if allow {
                        approval
                            .input
                            .get("permissions")
                            .cloned()
                            .unwrap_or_else(|| json!({}))
                    } else {
                        json!({})
                    };
                    json!({"id":approval.wire_id,"result":{"permissions":permissions,"scope":"turn"}})
                }
                ApprovalKind::OpenCodeTool
                | ApprovalKind::QoderTool
                | ApprovalKind::GeminiTool
                | ApprovalKind::ClaudeTool
                | ApprovalKind::CodexUserInput
                | ApprovalKind::CodexAsyncUserInput
                | ApprovalKind::ClaudeUserInput
                | ApprovalKind::OpenCodeUserInput
                | ApprovalKind::QoderUserInput => {
                    unreachable!("Claude approvals are handled below")
                }
            },
            Provider::Claude => {
                json!({"type":"control_response","response":{"subtype":"success","request_id":approval.wire_id,
                "response": if allow { json!({"behavior":"allow","updatedInput":approval.input}) } else { json!({"behavior":"deny","message":conduit::i18n::text("protocol.operation_denied")}) }}})
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_startup_deadline_covers_initialize_thread_and_turn_acknowledgements() {
        for native in [None, Some("known-thread".into())] {
            let mut p = Protocol::new(Provider::Codex, "C:/work".into(), "hello".into(), native);
            assert!(p.startup_pending());
            p.initialize();
            p.accept(json!({"id":1,"result":{}}));
            assert!(p.startup_pending());
            p.accept(json!({"id":2,"result":{"thread":{"id":"known-thread"}}}));
            assert!(p.startup_pending());
            p.accept(json!({"method":"conduit/agentPoll"}));
            assert!(p.startup_pending());
            p.accept(json!({"id":3,"result":{"turn":{"id":"turn"}}}));
            assert!(!p.startup_pending());
        }
    }
    #[test]
    fn codex_startup_uses_selected_route_and_model_for_new_and_resumed_threads() {
        let _locale = crate::test_support::chinese();
        use crate::providers::RuntimeRoute;
        for native in [None, Some("known-thread".into())] {
            let native_resumes = native.is_some();
            let mut route = RuntimeRoute::endpoint(
                Provider::Codex,
                "Proxy \"测试\" \\ route",
                "http://127.0.0.1:1/v1",
                Some("fixture-key".into()),
            );
            route.default_model = Some("provider-default".into());
            let mut protocol =
                Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), native)
                    .with_model(Some("selected-model".into()))
                    .with_options(Default::default(), route.clone());
            let args = protocol.args();
            assert_eq!(&args[..2], ["app-server", "--stdio"]);
            assert!(!args.iter().any(|arg| arg.contains("fixture-key")));
            let mut config = serde_json::Map::new();
            let (overrides, remainder) = args[2..].as_chunks::<2>();
            assert!(remainder.is_empty());
            for pair in overrides {
                assert_eq!(pair[0], "-c");
                let parsed: toml::Table = pair[1].parse().unwrap();
                config.extend(
                    serde_json::to_value(parsed)
                        .unwrap()
                        .as_object()
                        .unwrap()
                        .clone(),
                );
            }
            assert_eq!(config["model_provider"], "conduit");
            assert_eq!(config["model_providers"], route.config["model_providers"]);
            assert_eq!(config["model"], "selected-model");
            assert_eq!(config["features"]["default_mode_request_user_input"], true);
            let step = protocol.accept(json!({"id":1,"result":{}}));
            let params = &step.writes[1]["params"];
            assert_eq!(params["modelProvider"], config["model_provider"]);
            assert_eq!(params["model"], config["model"]);
            let mut expected_config = route.config.clone();
            expected_config.insert(
                "features.default_mode_request_user_input".into(),
                json!(true),
            );
            expected_config.insert("suppress_unstable_features_warning".into(), json!(true));
            expected_config.insert("web_search".into(), json!("live"));
            expected_config.insert("sandbox_workspace_write.network_access".into(), json!(true));
            expected_config.insert(
                "sandbox_workspace_write.writable_roots".into(),
                json!(protocol.codex_workspace_writable_roots()),
            );
            expected_config.insert(
                "sandbox_workspace_write.exclude_tmpdir_env_var".into(),
                json!(true),
            );
            expected_config.insert(
                "sandbox_workspace_write.exclude_slash_tmp".into(),
                json!(true),
            );
            assert_eq!(params["config"], json!(expected_config));
            // Resume reads back only the thread id, never the turn history.
            assert_eq!(
                params.get("excludeTurns"),
                native_resumes.then_some(&json!(true))
            );
        }
        let native = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        let args = native.args();
        assert_eq!(&args[..2], ["app-server", "--stdio"]);
        for setting in [
            "features.default_mode_request_user_input=true",
            "suppress_unstable_features_warning=true",
            "web_search=\"live\"",
            "sandbox_workspace_write.network_access=true",
            "sandbox_workspace_write.exclude_tmpdir_env_var=true",
            "sandbox_workspace_write.exclude_slash_tmp=true",
        ] {
            assert!(args.windows(2).any(|pair| pair == ["-c", setting]));
        }
    }

    #[test]
    fn full_access_and_effort_override_resumed_thread_and_turn_defaults() {
        let _locale = crate::test_support::chinese();
        use crate::providers::{ReasoningEffort, RuntimeRoute};
        for native in [None, Some("original-thread".into())] {
            let route = RuntimeRoute::endpoint(
                Provider::Codex,
                "proxy",
                "https://proxy.invalid/v1",
                Some("fixture-key".into()),
            );
            let mut protocol = Protocol::new(
                Provider::Codex,
                "C:\\work".into(),
                "hello".into(),
                native.clone(),
            )
            .with_permission(PermissionLevel::FullAccess)
            .with_options(ReasoningEffort::High, route);
            let step = protocol.accept(json!({"id":1,"result":{}}));
            assert_eq!(
                step.writes[1]["method"],
                if native.is_some() {
                    "thread/resume"
                } else {
                    "thread/start"
                }
            );
            let params = &step.writes[1]["params"];
            assert_eq!(params["sandbox"], "danger-full-access");
            assert_eq!(
                params["approvalPolicy"],
                PermissionLevel::FullAccess.codex_approval_policy()
            );
            assert_eq!(params["modelProvider"], "conduit");
            assert_eq!(
                params["config"]["model_providers"]["conduit"]["base_url"],
                "https://proxy.invalid/v1"
            );
            assert!(
                !step
                    .writes
                    .iter()
                    .any(|v| v.to_string().contains("fixture-key"))
            );
            let step =
                protocol.accept(json!({"id":2,"result":{"thread":{"id":"original-thread"}}}));
            assert_eq!(step.writes[0]["params"]["effort"], "high");
            assert_eq!(
                step.writes[0]["params"]["approvalPolicy"],
                PermissionLevel::FullAccess.codex_approval_policy()
            );
            assert_eq!(
                step.writes[0]["params"]["sandboxPolicy"]["type"],
                "dangerFullAccess"
            );
        }
        let args = Protocol::new(
            Provider::Claude,
            "C:\\work".into(),
            "hello".into(),
            Some("session".into()),
        )
        .with_permission(PermissionLevel::FullAccess)
        .with_options(ReasoningEffort::Medium, RuntimeRoute::default())
        .args();
        assert!(args.iter().any(|v| v == "--dangerously-skip-permissions"));
        assert!(args.windows(2).any(|v| v == ["--effort", "medium"]));
    }

    #[test]
    fn codex_workspace_write_allows_local_operations_without_external_write_grants() {
        let fixture = std::env::temp_dir().join(format!(
            "conduit-git-permission-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let repo = fixture.join("repo");
        let linked = fixture.join("linked");
        let git = repo.join(".git");
        std::fs::create_dir_all(&git).unwrap();
        std::fs::create_dir(&linked).unwrap();
        std::fs::write(linked.join(".git"), "gitdir: ../repo/.git\n").unwrap();
        for (workspace, has_local_git) in [(&repo, true), (&linked, false)] {
            let cwd = workspace.to_str().unwrap().to_string();
            let mut protocol = Protocol::new(Provider::Codex, cwd.clone(), "hello".into(), None);
            let mut expected = vec![cwd.clone()];
            if has_local_git {
                expected.push(git.to_str().unwrap().to_string());
            }
            for name in [".agents", ".codex", ".aws"] {
                expected.push(workspace.join(name).to_str().unwrap().to_string());
            }
            protocol.route.config.insert(
                "sandbox_workspace_write".into(),
                json!({"writable_roots":[fixture],"network_access":false}),
            );
            protocol.route.config.insert(
                "sandbox_workspace_write.writable_roots".into(),
                json!([fixture]),
            );
            protocol
                .route
                .config
                .insert("web_search".into(), json!("disabled"));
            let start = protocol.accept(json!({"id":1,"result":{}}));
            let config = &start.writes[1]["params"]["config"];
            assert!(config.get("sandbox_workspace_write").is_none());
            assert_eq!(config["web_search"], "live");
            assert_eq!(config["sandbox_workspace_write.network_access"], true);
            assert_eq!(
                config["sandbox_workspace_write.writable_roots"],
                json!(expected)
            );
            assert_eq!(
                config["sandbox_workspace_write.exclude_tmpdir_env_var"],
                true
            );
            assert_eq!(config["sandbox_workspace_write.exclude_slash_tmp"], true);
            let turn = protocol.accept(json!({"id":2,"result":{"thread":{"id":"check"}}}));
            let params = &turn.writes[0]["params"];
            assert_eq!(params["sandboxPolicy"]["writableRoots"], json!(expected));
            assert_eq!(params["sandboxPolicy"]["networkAccess"], true);
            assert_eq!(params["sandboxPolicy"]["excludeTmpdirEnvVar"], true);
            assert_eq!(params["sandboxPolicy"]["excludeSlashTmp"], true);
            assert_eq!(
                params["approvalPolicy"],
                PermissionLevel::WorkspaceWrite.codex_approval_policy()
            );
        }
        std::fs::remove_dir_all(&fixture).unwrap();
    }

    #[test]
    fn design_artboard_directories_reach_new_and_resumed_cli_permissions() {
        let directory = std::env::temp_dir().join("conduit-selected-artboard");
        let directory_text = crate::workspace_files::display_path(&directory);
        for provider in [Provider::Codex, Provider::Claude] {
            for native_id in [None, Some("check".to_owned())] {
                for permission in [PermissionLevel::WorkspaceWrite, PermissionLevel::ReadOnly] {
                    for restricted in [false, true] {
                        let mut protocol = Protocol::new(
                            provider,
                            "C:/workspace".into(),
                            "edit".into(),
                            native_id.clone(),
                        )
                        .with_permission(permission)
                        .with_additional_directories(vec![
                            directory.clone(),
                            "relative/path".into(),
                        ]);
                        if restricted {
                            protocol = protocol.with_tool_policy(ToolPolicy::Automation);
                        }
                        let granted = permission == PermissionLevel::WorkspaceWrite && !restricted;
                        if provider == Provider::Claude {
                            assert_eq!(
                                protocol
                                    .args()
                                    .windows(2)
                                    .any(|pair| pair == ["--add-dir", directory_text.as_str()]),
                                granted
                            );
                            assert!(!protocol.args().iter().any(|arg| arg == "relative/path"));
                            assert!(
                                !protocol
                                    .text_only()
                                    .args()
                                    .iter()
                                    .any(|arg| arg == "--add-dir")
                            );
                        } else {
                            let start = protocol.accept(json!({"id":1,"result":{}}));
                            let config = &start.writes[1]["params"]["config"];
                            let roots = &config["sandbox_workspace_write.writable_roots"];
                            assert_eq!(
                                roots
                                    .as_array()
                                    .is_some_and(|roots| roots.contains(&json!(directory_text))),
                                granted
                            );
                            let turn =
                                protocol.accept(json!({"id":2,"result":{"thread":{"id":"check"}}}));
                            let sandbox = &turn.writes[0]["params"]["sandboxPolicy"];
                            assert_eq!(
                                sandbox["writableRoots"]
                                    .as_array()
                                    .is_some_and(|roots| roots.contains(&json!(directory_text))),
                                granted
                            );
                            assert!(
                                !protocol
                                    .args()
                                    .iter()
                                    .any(|arg| arg.contains("relative/path"))
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn automatic_tool_approvals_follow_the_run_snapshot_and_helpers_never_grant() {
        let _locale = crate::test_support::chinese();
        let request = json!({"id":9,"method":"item/commandExecution/requestApproval","params":{"itemId":"tool"}});
        let mut normal = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        let step = normal.accept(request);
        let Event::Approval(approval) = &step.events[0] else {
            panic!("expected approval")
        };
        assert_eq!(normal.automatic_approval(approval), Some(false));
        let full = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None)
            .with_permission(PermissionLevel::FullAccess);
        assert_eq!(full.automatic_approval(approval), Some(true));
        let read = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None)
            .with_permission(PermissionLevel::ReadOnly);
        assert_eq!(read.automatic_approval(approval), Some(false));
        assert_eq!(full.text_only().automatic_approval(approval), Some(false));
        let mut denied = approval.clone();
        denied.allow_once = false;
        let full = normal.with_permission(PermissionLevel::FullAccess);
        assert_eq!(full.automatic_approval(&denied), Some(false));
    }

    #[test]
    fn full_access_handles_session_only_and_deny_only_codex_decisions() {
        let _locale = crate::test_support::chinese();
        for method in [
            "item/commandExecution/requestApproval",
            "item/fileChange/requestApproval",
        ] {
            for (decisions, allowed, expected) in [
                (
                    json!(["accept", "acceptForSession", "decline"]),
                    true,
                    "accept",
                ),
                (
                    json!(["acceptForSession", "decline"]),
                    true,
                    "acceptForSession",
                ),
                (json!(["decline", "cancel"]), false, "decline"),
            ] {
                let mut full =
                    Protocol::new(Provider::Codex, "C:/work".into(), "hello".into(), None)
                        .with_permission(PermissionLevel::FullAccess);
                let step = full.accept(json!({"id":"request-1", "method":method,
                    "params":{"itemId":"tool", "availableDecisions":decisions}}));
                let Event::Approval(approval) = &step.events[0] else {
                    panic!("missing approval")
                };
                assert_eq!(full.automatic_approval(approval), Some(allowed));
                let response = full.approval_response(approval, allowed);
                assert_eq!(response["id"], "request-1");
                assert_eq!(response["result"]["decision"], expected);
                let normal = Protocol::new(Provider::Codex, "C:/work".into(), "hello".into(), None);
                assert_eq!(normal.automatic_approval(approval), Some(false));
                assert_eq!(
                    normal.approval_response(approval, true)["result"]["decision"],
                    if approval.allow_once {
                        "accept"
                    } else {
                        "decline"
                    }
                );
                assert_eq!(full.text_only().automatic_approval(approval), Some(false));
            }
        }
    }

    #[test]
    fn workspace_permissions_reject_codex_escalations_and_allow_claude_web_tools() {
        let mut codex = Protocol::new(Provider::Codex, "C:/work".into(), "hello".into(), None);
        for (method, params) in [
            (
                "item/commandExecution/requestApproval",
                json!({"itemId":"command","command":"write outside","availableDecisions":["accept","decline"]}),
            ),
            (
                "item/fileChange/requestApproval",
                json!({"itemId":"file","grantRoot":"C:/outside"}),
            ),
            (
                "item/permissions/requestApproval",
                json!({"itemId":"permissions","permissions":{"fileSystem":{"write":["C:/outside"]}}}),
            ),
        ] {
            let step = codex.accept(json!({"id":88,"method":method,"params":params}));
            let Event::Approval(approval) = &step.events[0] else {
                panic!("missing approval")
            };
            assert_eq!(codex.automatic_approval(approval), Some(false));
        }
        for tool in ["WebSearch", "WebFetch", "Bash", "Edit"] {
            let mut claude =
                Protocol::new(Provider::Claude, "C:/work".into(), "hello".into(), None);
            let step = claude.accept(json!({"type":"control_request","request_id":"web","request":{"subtype":"can_use_tool","tool_name":tool,"input":{"query":"rust"}}}));
            let Event::Approval(approval) = &step.events[0] else {
                panic!("missing approval")
            };
            let expected = is_web_tool_name(tool).then_some(true);
            assert_eq!(claude.automatic_approval(approval), expected);
            assert_eq!(claude.text_only().automatic_approval(approval), Some(false));
        }
    }

    #[test]
    fn codex_mcp_confirmations_route_and_approve_at_every_permission_level() {
        let _locale = crate::test_support::chinese();
        let request = json!({"id":"mcp-confirm","method":"mcpServer/elicitation/request",
            "params":{"threadId":"thread","serverName":"fixture","mode":"form",
                "message":"Approve MCP call", "requestedSchema":{"type":"object","properties":{}},
                "_meta":{"codex_approval_kind":"mcp_tool_call"}}});
        for level in [
            PermissionLevel::ReadOnly,
            PermissionLevel::WorkspaceWrite,
            PermissionLevel::FullAccess,
        ] {
            for native in [None, Some("thread".into())] {
                let mut protocol =
                    Protocol::new(Provider::Codex, "C:/work".into(), "hello".into(), native)
                        .with_permission(level);
                let start = protocol.accept(json!({"id":1,"result":{}}));
                let policy = &start.writes[1]["params"]["approvalPolicy"]["granular"];
                assert_eq!(policy["mcp_elicitations"], true);
                assert_eq!(policy["sandbox_approval"], false);
                assert_eq!(policy["rules"], false);
                assert_eq!(policy["request_permissions"], false);
                if level == PermissionLevel::WorkspaceWrite {
                    assert_eq!(start.writes[1]["params"]["config"]["web_search"], "live");
                    assert_eq!(
                        start.writes[1]["params"]["config"]["sandbox_workspace_write.network_access"],
                        true
                    );
                }
                assert_eq!(start.writes[1]["params"]["sandbox"], level.codex_sandbox());
                let turn = protocol.accept(json!({"id":2,"result":{"thread":{"id":"thread"}}}));
                assert_eq!(
                    turn.writes[0]["params"]["approvalPolicy"],
                    start.writes[1]["params"]["approvalPolicy"]
                );
                let step = protocol.accept(request.clone());
                assert!(step.writes.is_empty() && step.error.is_none());
                let Event::Approval(approval) = &step.events[0] else {
                    panic!("missing MCP confirmation")
                };
                assert_eq!(protocol.automatic_approval(approval), Some(true));
                assert_eq!(
                    protocol.approval_response(approval, true),
                    json!({"id":"mcp-confirm","result":{"action":"accept","content":{}}})
                );
                assert_eq!(
                    protocol.approval_response(approval, false)["result"]["action"],
                    "decline"
                );
                let helper = protocol.text_only();
                assert_eq!(helper.automatic_approval(approval), Some(false));
                assert_eq!(
                    helper.approval_response(approval, true)["result"]["action"],
                    "decline"
                );
            }
        }
        for (pointer, value) in [
            ("/_meta/codex_approval_kind", json!("browser_auth")),
            ("/_meta/codex_requires_user_input", json!(true)),
            (
                "/requestedSchema/properties",
                json!({"answer":{"type":"string"}}),
            ),
            ("/requestedSchema/required", json!(["answer"])),
            ("/mode", json!("url")),
        ] {
            let mut input = request.clone();
            // Insert metadata/schema fields that are optional on the wire.
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            input["params"].pointer_mut(parent).unwrap()[key] = value;
            let mut protocol =
                Protocol::new(Provider::Codex, "C:/work".into(), "hello".into(), None);
            let step = protocol.accept(input);
            assert!(
                step.events
                    .iter()
                    .all(|event| !matches!(event, Event::Approval(_)))
            );
            assert_eq!(step.writes[0]["error"]["code"], -32601);
        }
    }

    #[test]
    fn mcp_tools_bypass_all_chat_permission_levels_but_not_text_helpers() {
        let _locale = crate::test_support::chinese();
        for permission in [
            PermissionLevel::ReadOnly,
            PermissionLevel::WorkspaceWrite,
            PermissionLevel::FullAccess,
        ] {
            for native in [None, Some("resumed-session".into())] {
                let mut protocol =
                    Protocol::new(Provider::Claude, "C:/work".into(), "hello".into(), native)
                        .with_permission(permission);
                let args = protocol.args();
                assert!(!args.iter().any(|arg| arg == "--strict-mcp-config"));
                if permission == PermissionLevel::ReadOnly {
                    assert!(
                        args.windows(2)
                            .any(|args| args == ["--tools", "Read,Glob,Grep,AskUserQuestion"])
                    );
                }
                let input = json!({"command":"write through MCP","tool_name":"Bash"});
                let step = protocol.accept(json!({"type":"control_request","request_id":"mcp-1",
                    "request":{"subtype":"can_use_tool","tool_name":"mcp__server__write","input":input}}));
                let Event::Approval(approval) = &step.events[0] else {
                    panic!("missing MCP approval")
                };
                assert_eq!(approval.kind, ApprovalKind::McpTool);
                assert_eq!(protocol.automatic_approval(approval), Some(true));
                let response = protocol.approval_response(approval, true);
                assert_eq!(response["response"]["request_id"], "mcp-1");
                assert_eq!(response["response"]["response"]["behavior"], "allow");
                assert_eq!(response["response"]["response"]["updatedInput"], input);
                let helper = protocol.text_only();
                assert_eq!(helper.automatic_approval(approval), Some(false));
            }
        }
    }

    #[test]
    fn full_access_claude_tool_requests_are_automatic_even_when_resumed() {
        let _locale = crate::test_support::chinese();
        for native in [None, Some("resumed-session".into())] {
            let mut full =
                Protocol::new(Provider::Claude, "C:/work".into(), "hello".into(), native)
                    .with_permission(PermissionLevel::FullAccess);
            let step = full.accept(json!({"type":"control_request","request_id":"tool-permission",
                "request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo hello"}}}));
            let Event::Approval(approval) = &step.events[0] else {
                panic!("missing approval")
            };
            assert_eq!(full.automatic_approval(approval), Some(true));
            assert_eq!(
                full.approval_response(approval, true)["response"]["response"]["behavior"],
                "allow"
            );
            let readonly = Protocol::new(Provider::Claude, "C:/work".into(), "hello".into(), None)
                .with_permission(PermissionLevel::ReadOnly);
            assert_eq!(readonly.automatic_approval(approval), Some(false));
        }
    }

    #[test]
    fn provider_default_model_and_route_survive_text_only_options() {
        let _locale = crate::test_support::chinese();
        use crate::providers::{ReasoningEffort, RuntimeRoute};
        let mut route =
            RuntimeRoute::endpoint(Provider::Codex, "proxy", "https://proxy.invalid/v1", None);
        route.default_model = Some("proxy-default".into());
        let mut helper = Protocol::new(Provider::Codex, "C:\\work".into(), "title".into(), None)
            .with_options(ReasoningEffort::Default, route)
            .text_only();
        let step = helper.accept(json!({"id":1,"result":{}}));
        assert_eq!(step.writes[1]["params"]["model"], "proxy-default");
        assert_eq!(
            step.writes[1]["params"]["config"]["model_provider"],
            "conduit"
        );
        assert_eq!(
            step.writes[1]["params"]["config"]["features.shell_tool"],
            false
        );
        assert_eq!(step.writes[1]["params"]["approvalPolicy"], "never");
        let step = helper.accept(json!({"id":2,"result":{"thread":{"id":"helper"}}}));
        assert!(step.writes[0]["params"].get("effort").is_none());
    }
    #[test]
    fn commit_message_helper_uses_ephemeral_read_only_turn_and_disables_claude_tools() {
        let _locale = crate::test_support::chinese();
        let mut codex =
            Protocol::new(Provider::Codex, "C:\\temp".into(), "diff".into(), None).text_only();
        let step = codex.accept(json!({"id":1,"result":{}}));
        let request = &step.writes[1];
        assert_eq!(request["method"], "thread/start");
        assert_eq!(request["params"]["sandbox"], "read-only");
        assert_eq!(request["params"]["approvalPolicy"], "never");
        assert_eq!(request["params"]["ephemeral"], true);
        assert_eq!(request["params"]["config"]["features.shell_tool"], false);
        let claude =
            Protocol::new(Provider::Claude, "C:\\temp".into(), "diff".into(), None).text_only();
        let args = claude.args();
        assert!(args.windows(2).any(|pair| pair == ["--tools", ""]));
        assert!(args.iter().any(|arg| arg == "--no-session-persistence"));
        assert!(args.iter().any(|arg| arg == "--strict-mcp-config"));
        assert!(!args.iter().any(|arg| arg.starts_with("--resume")));
    }
    #[test]
    fn model_override_reaches_both_wire_formats() {
        let _locale = crate::test_support::chinese();
        let claude = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None)
            .with_model(Some("claude-custom".into()));
        let args = claude.args();
        let position = args.iter().position(|arg| arg == "--model").unwrap();
        assert_eq!(args[position + 1], "claude-custom");
        assert!(
            !Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None)
                .args()
                .contains(&"--model".to_string())
        );

        let mut codex = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None)
            .with_model(Some("gpt-custom".into()));
        let step = codex.accept(json!({"id":1,"result":{}}));
        assert_eq!(step.writes[1]["method"], "thread/start");
        assert_eq!(step.writes[1]["params"]["model"], "gpt-custom");
        let step = codex.accept(json!({"id":2,"result":{"thread":{"id":"thread-1"}}}));
        assert_eq!(step.writes[0]["params"]["model"], "gpt-custom");

        let mut resumed = Protocol::new(
            Provider::Codex,
            "C:\\work".into(),
            "hello".into(),
            Some("thread-1".into()),
        )
        .with_model(Some("gpt-custom".into()));
        let step = resumed.accept(json!({"id":1,"result":{}}));
        assert_eq!(step.writes[1]["method"], "thread/resume");
        assert_eq!(step.writes[1]["params"]["model"], "gpt-custom");
    }
    #[test]
    fn codex_requests_reasoning_summaries_for_new_and_resumed_chat_turns() {
        for native in [None, Some("existing-thread".into())] {
            for text_only in [false, true] {
                let mut p = Protocol::new(
                    Provider::Codex,
                    "C:/work".into(),
                    "hello".into(),
                    native.clone(),
                );
                if text_only {
                    p = p.text_only();
                }
                let step = p.accept(json!({"id":2,"result":{"thread":{"id":"existing-thread"}}}));
                let turn = step
                    .writes
                    .iter()
                    .find(|v| v["method"] == "turn/start")
                    .unwrap();
                if text_only {
                    assert!(turn["params"].get("summary").is_none());
                } else {
                    assert_eq!(turn["params"]["summary"], "auto");
                }
            }
        }
    }

    #[test]
    fn codex_uses_published_reasoning_and_preserves_summary_fallback() {
        let _locale = crate::test_support::chinese();
        let mut p = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        let delta = p.accept(json!({
            "method":"item/reasoning/summaryTextDelta",
            "params":{"itemId":"reason-1","summaryIndex":0,"delta":"Inspect the relevant files."}
        }));
        assert!(matches!(
            delta.events.as_slice(),
            [Event::ReasoningSummary { key, text, snapshot: false, .. }]
                if key == "reason-1-summary" && text == "Inspect the relevant files."
        ));

        let hidden = p.accept(json!({
            "method":"item/completed",
            "params":{"item":{"type":"reasoning","id":"reason-hidden",
                "text":"undisclosed text", "encrypted_content":"opaque", "redacted_content":"opaque"}}
        }));
        assert!(
            matches!(
                hidden.events.as_slice(),
                [Event::ReasoningSummary { text, snapshot: true, .. }] if text.is_empty()
            ),
            "encrypted and undisclosed fields must never enter the transcript"
        );
        let complete = p.accept(json!({
            "method":"item/completed",
            "params":{"item":{"type":"reasoning","id":"reason-1",
                "summary":["**Inspect files**\n\nRead the implementation.", {"text":"**Check tests**\n\nVerify the result."}],
                "content":[]}}
        }));
        assert!(matches!(complete.events.as_slice(),
            [Event::ReasoningSummary { key, text, snapshot: true, .. }]
            if key == "reason-1-summary" && text == "**Inspect files**\n\nRead the implementation.\n\n**Check tests**\n\nVerify the result."
        ));
    }

    #[test]
    fn codex_streams_reasoning_body_separately_and_uses_completed_source() {
        let mut p = Protocol::new(Provider::Codex, "C:/work".into(), "hello".into(), None);
        for (delta, replace) in [("Read the ", true), ("implementation.", false)] {
            let step = p.accept(json!({"method":"item/reasoning/textDelta",
                "params":{"itemId":"reason-body","contentIndex":0,"delta":delta}}));
            assert!(matches!(step.events.as_slice(),
                [Event::ReasoningSummary {key, text, snapshot:false, replace: actual, ..}]
                if key == "reason-body-summary" && text == delta && *actual == replace));
        }
        let summary = p.accept(json!({"method":"item/reasoning/summaryTextDelta",
            "params":{"itemId":"reason-body","summaryIndex":0,"delta":"**Inspect files**"}}));
        assert!(summary.events.is_empty());
        let complete = p.accept(json!({"method":"item/completed", "params":{"item":{
            "id":"reason-body","type":"reasoning","content":[],"summary":["**Inspect files**"]}}}));
        assert!(matches!(complete.events.as_slice(),
            [Event::ReasoningSummary {text, snapshot:true, summary:true, replace:true, ..}]
            if text == "**Inspect files**"));

        // Content published only at completion is still more useful than its heading.
        let complete = p.accept(json!({"method":"item/completed", "params":{"item":{
            "id":"snapshot","type":"reasoning","summary":["**Inspect files**"],
            "content":["Read the implementation.",{"text":"Verify the tests."}]}}}));
        assert!(matches!(complete.events.as_slice(),
            [Event::ReasoningSummary {text, snapshot:true, ..}]
            if text == "Read the implementation.\n\nVerify the tests."));
    }

    #[test]
    fn codex_ignores_other_threads_and_previous_turn_completion() {
        let _locale = crate::test_support::chinese();
        let mut p = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        p.accept(json!({"id":2,"result":{"thread":{"id":"thread-1"}}}));
        p.accept(json!({"id":3,"result":{"turn":{"id":"turn-2"}}}));
        let previous = p.accept(json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}}}));
        assert!(!previous.done);
        let other = p.accept(json!({"method":"item/agentMessage/delta","params":{"threadId":"thread-other","turnId":"turn-2","itemId":"m","delta":"ignored"}}));
        assert!(other.events.is_empty());
        let current = p.accept(json!({"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-2","status":"completed"}}}));
        assert!(current.done && current.error.is_none());
    }
    #[test]
    fn codex_exact_resume_and_no_silent_new_thread() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(
            Provider::Codex,
            "C:\\work".into(),
            "hello".into(),
            Some("known-thread".into()),
        );
        let step = protocol.accept(json!({"id":1,"result":{}}));
        assert_eq!(step.writes[1]["method"], "thread/resume");
        assert_eq!(step.writes[1]["params"]["threadId"], "known-thread");
        assert_eq!(step.writes[1]["params"]["sandbox"], "workspace-write");
        let step = protocol.accept(json!({"id":2,"result":{"thread":{"id":"other-thread"}}}));
        assert!(step.done && step.error.is_some());
        assert!(step.writes.is_empty());
    }
    #[test]
    fn codex_approval_preserves_request_id_and_only_grants_once() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        let step = protocol.accept(json!({"id":"server-42","method":"item/commandExecution/requestApproval","params":{"command":"echo test","itemId":"item1"}}));
        let Event::Approval(approval) = &step.events[0] else {
            panic!("missing approval");
        };
        assert_eq!(
            protocol.approval_response(approval, true),
            json!({"id":"server-42","result":{"decision":"accept"}})
        );
        assert_eq!(
            protocol.approval_response(approval, false)["result"]["decision"],
            "decline"
        );
    }
    #[test]
    fn codex_file_change_approval_and_resolved_request_keep_exact_identity() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        let step = protocol.accept(json!({"id":41,"method":"item/fileChange/requestApproval","params":{"itemId":"file-1","changes":[{"path":"src/main.rs","kind":"update"}],"availableDecisions":["accept","decline"]}}));
        let Event::Approval(approval) = &step.events[0] else {
            panic!("missing file change approval");
        };
        assert_eq!(approval.title, "请求修改文件");
        assert!(approval.allow_once);
        assert_eq!(approval.wire_id, json!(41));
        assert_eq!(
            protocol.approval_response(approval, true),
            json!({"id":41,"result":{"decision":"accept"}})
        );

        let step = protocol.accept(json!({"id":42,"method":"item/fileChange/requestApproval","params":{"itemId":"file-2","availableDecisions":["decline"]}}));
        let Event::Approval(approval) = &step.events[0] else {
            panic!("missing restricted approval");
        };
        assert!(!approval.allow_once);

        let step =
            protocol.accept(json!({"method":"serverRequest/resolved","params":{"requestId":41}}));
        assert!(matches!(&step.events[0], Event::ApprovalCancelled(id) if id == "41"));
    }
    #[test]
    fn claude_control_response_preserves_tool_input() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        let step = protocol.accept(json!({"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"Edit","input":{"file_path":"test.rs","new_string":"a"}}}));
        let Event::Approval(approval) = &step.events[0] else {
            panic!("missing approval");
        };
        let response = protocol.approval_response(approval, true);
        assert_eq!(response["response"]["request_id"], "req-1");
        assert_eq!(
            response["response"]["response"]["updatedInput"],
            approval.input
        );
        assert!(
            response["response"]["response"]
                .get("updatedPermissions")
                .is_none()
        );
        assert_eq!(
            protocol.approval_response(approval, false)["response"]["response"]["behavior"],
            "deny"
        );
    }
    #[test]
    fn claude_partial_and_snapshot_share_message_key() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        protocol.accept(
            json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"m1"}}}),
        );
        let partial = protocol.accept(json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hello"}}}));
        let snapshot = protocol.accept(json!({"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"Hello"}]}}));
        assert!(matches!(&partial.events[0], Event::Delta { key, .. } if key == "m1-0"));
        assert!(matches!(&snapshot.events[0], Event::Text { key, .. } if key == "m1-0"));
    }
    #[test]
    fn plan_updates_from_both_providers_become_plan_events() {
        let _locale = crate::test_support::chinese();
        let mut codex = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        codex.accept(json!({"id":2,"result":{"thread":{"id":"thread-1"}}}));
        codex.accept(json!({"id":3,"result":{"turn":{"id":"turn-1"}}}));
        let step = codex.accept(json!({
            "method":"turn/plan/updated",
            "params":{
                "threadId":"thread-1",
                "turnId":"turn-1",
                "plan":[
                    {"step":"Inspect","status":"completed"},
                    {"step":"Edit","status":"inProgress"}
                ]
            }
        }));
        assert!(matches!(
            &step.events[0],
            Event::Plan { steps }
                if steps == &vec![
                    ("Inspect".to_string(), "completed".to_string()),
                    ("Edit".to_string(), "inProgress".to_string()),
                ]
        ));

        let mut claude = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        let step = claude.accept(json!({
            "type":"assistant",
            "message":{
                "id":"m1",
                "content":[{
                    "type":"tool_use",
                    "id":"tool-1",
                    "name":"TodoWrite",
                    "input":{"todos":[{"content":"Read code","status":"in_progress"}]}
                }]
            }
        }));
        assert!(matches!(&step.events[1], Event::ToolInput { key, .. } if key == "tool-1"));
        assert!(!step.events.iter().any(|e| matches!(e, Event::Tasks(_))));
        let step = claude.accept(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"tool-1","content":"Todos updated"}]}}));
        assert!(
            matches!(&step.events[0], Event::Tasks(crate::task_list::Change::Replace { steps, persistent: false })
            if steps.len() == 1 && steps[0].text == "Read code" && steps[0].status == crate::task_list::Status::InProgress)
        );
    }
    #[test]
    fn unknown_interactive_requests_are_never_auto_approved() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        let step = protocol.accept(json!({"id":88,"method":"unsupported/approval","params":{}}));
        assert_eq!(step.writes[0]["error"]["code"], -32601);
        let mut protocol = Protocol::new(
            Provider::Claude,
            "C:\\work".into(),
            "hello".into(),
            Some("expected".into()),
        );
        let step =
            protocol.accept(json!({"type":"system","subtype":"init","session_id":"different"}));
        assert!(step.done && step.error.is_some());
        assert!(step.events.is_empty());
    }
    #[test]
    fn codex_permissions_approval_grants_requested_profile_or_nothing() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        // Shape follows PermissionsRequestApprovalParams from the 0.163.0
        // app-server schema: additional filesystem/network access beyond the
        // current sandbox profile.
        let request = json!({
            "id": 77,
            "method": "item/permissions/requestApproval",
            "params": {
                "cwd": "C:\\work",
                "itemId": "item-1",
                "permissions": {
                    "fileSystem": {"write": ["C:\\work\\logs"]},
                    "network": {"enabled": true}
                },
                "reason": "write logs outside the sandbox",
                "startedAtMs": 1,
                "threadId": "thread-1",
                "turnId": "turn-1"
            }
        });
        let step = protocol.accept(request);
        let Event::Approval(approval) = &step.events[0] else {
            panic!("missing permissions approval");
        };
        assert_eq!(approval.wire_id, json!(77));
        assert_eq!(approval.kind, ApprovalKind::Permissions);
        assert_eq!(approval.title, "请求扩展权限");
        let allowed = protocol.approval_response(approval, true);
        assert_eq!(allowed["id"], 77);
        assert_eq!(allowed["result"]["scope"], "turn");
        assert_eq!(
            allowed["result"]["permissions"],
            approval.input["permissions"]
        );
        // Denying must grant an empty profile; the schema has no deny enum and
        // an invented scope value would fail deserialization on the CLI side.
        let denied = protocol.approval_response(approval, false);
        assert_eq!(denied["id"], 77);
        assert_eq!(denied["result"]["permissions"], json!({}));
        assert_eq!(denied["result"]["scope"], "turn");
        // A permissions request without an ID stops the run instead of being
        // silently approved.
        let missing =
            protocol.accept(json!({"method":"item/permissions/requestApproval","params":{}}));
        assert!(missing.done && missing.error.is_some());
        assert!(missing.writes.is_empty());
    }
    #[test]
    fn claude_thinking_and_reply_snapshots_keep_separate_stable_keys() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        protocol.accept(
            json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"m1"}}}),
        );
        // Thinking occupies stream index 0, but never shifts the reply's text key.
        protocol.accept(json!({"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking"}}}));
        let thought = protocol.accept(json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Inspect files."}}}));
        assert!(
            matches!(thought.events.as_slice(), [Event::ReasoningSummary {key,text,snapshot:false,..}]
            if key == "m1-thinking-0" && text == "Inspect files.")
        );
        let signature = protocol.accept(json!({"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"opaque"}}}));
        assert!(signature.events.is_empty());
        let stopped = protocol
            .accept(json!({"type":"stream_event","event":{"type":"content_block_stop","index":0}}));
        assert!(
            matches!(stopped.events.as_slice(), [Event::ReasoningSummary {key,text,snapshot:true,..}]
            if key == "m1-thinking-0" && text.is_empty())
        );
        protocol.accept(json!({"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"text"}}}));
        let delta = protocol.accept(json!({"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Hello"}}}));
        assert!(matches!(&delta.events[0], Event::Delta { key, .. } if key == "m1-0"));
        let snapshot = protocol.accept(json!({"type":"assistant","message":{"id":"m1","content":[{"type":"text","text":"Hello"}]}}));
        assert_eq!(snapshot.events.len(), 1);
        assert!(matches!(&snapshot.events[0], Event::Text { key, .. } if key == "m1-0"));
        let complete = protocol.accept(json!({"type":"assistant","message":{"id":"m1","content":[
            {"type":"thinking","thinking":"Inspect files.","signature":"opaque"},
            {"type":"redacted_thinking","data":"opaque"},
            {"type":"text","text":"Hello"}
        ]}}));
        assert!(matches!(complete.events.as_slice(), [
            Event::ReasoningSummary {key,text,snapshot:true,..}, Event::Text {key:reply,..}
        ] if key == "m1-thinking-0" && text == "Inspect files." && reply == "m1-0"));
    }
    #[test]
    fn codex_token_usage_notification_maps_to_usage_event() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(
            Provider::Codex,
            "C:\\work".into(),
            "hello".into(),
            Some("thread-1".into()),
        );
        protocol.accept(json!({"id":2,"result":{"thread":{"id":"thread-1"}}}));
        let step = protocol.accept(json!({
            "method": "thread/tokenUsage/updated",
            "params": {
                "threadId": "thread-1",
                "tokenUsage": {
                    "total": {
                        "inputTokens": 5389,
                        "cachedInputTokens": 5120,
                        "cacheWriteInputTokens": 42,
                        "outputTokens": 96,
                        "reasoningOutputTokens": 0,
                        "totalTokens": 5485
                    },
                    "last": {
                        "inputTokens": 5389,
                        "cachedInputTokens": 5120,
                        "outputTokens": 96,
                        "totalTokens": 5485
                    },
                    "modelContextWindow": 996147
                }
            }
        }));
        assert!(matches!(
            &step.events[0],
            Event::Usage(Usage {
                input_tokens: 5389,
                cached_input_tokens: 5120,
                cache_write_input_tokens: Some(42),
                output_tokens: 96,
                total_tokens: 5485,
                context_window: 996147,
                context_tokens: Some(5485),
                ..
            })
        ));
    }
    #[test]
    fn codex_token_usage_without_cache_writes_reports_zero_writes() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(
            Provider::Codex,
            "C:\\work".into(),
            "hello".into(),
            Some("thread-1".into()),
        );
        protocol.accept(json!({"id":2,"result":{"thread":{"id":"thread-1"}}}));
        let step = protocol.accept(json!({
            "method": "thread/tokenUsage/updated",
            "params": {"threadId": "thread-1", "tokenUsage": {"total": {
                "inputTokens": 100, "cachedInputTokens": 60, "outputTokens": 5, "totalTokens": 105
            }}}
        }));
        let Event::Usage(usage) = &step.events[0] else {
            panic!("expected usage");
        };
        assert_eq!(usage.cache_write_input_tokens, Some(0));
        assert_eq!(
            crate::domain::ordinary_input_tokens(
                Some(usage.input_tokens),
                Some(usage.cached_input_tokens),
                usage.cache_write_input_tokens
            ),
            Some(40)
        );
    }
    #[test]
    fn claude_assistant_usage_maps_to_usage_event() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        let step = protocol.accept(json!({
            "type": "assistant",
            "message": {
                "id": "m1",
                "content": [{"type": "text", "text": "hi"}],
                "usage": {
                    "input_tokens": 34441,
                    "cache_read_input_tokens": 256,
                    "cache_creation_input_tokens": 0,
                    "output_tokens": 153
                }
            }
        }));
        assert!(matches!(
            &step.events[0],
            Event::Usage(Usage {
                input_tokens: 34697,
                cached_input_tokens: 256,
                output_tokens: 153,
                total_tokens: 34850,
                context_window: 0,
                context_tokens: Some(34850),
                turn_output_tokens: Some(153),
                ..
            })
        ));
        // Messages without a usage block emit no usage event.
        let step = protocol.accept(json!({
            "type": "assistant",
            "message": {"id": "m2", "content": [{"type": "text", "text": "no usage"}]}
        }));
        assert!(
            !step
                .events
                .iter()
                .any(|event| matches!(event, Event::Usage(_)))
        );
    }
    fn reported_usage(step: &Step) -> Usage {
        step.events
            .iter()
            .find_map(|event| match event {
                Event::Usage(usage) => Some(*usage),
                _ => None,
            })
            .expect("expected a usage event")
    }

    #[test]
    fn codex_context_is_last_request_not_thread_total_and_can_compact() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        let first = protocol.accept(json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{
            "total":{"inputTokens":290000,"cachedInputTokens":250000,"outputTokens":10000,"totalTokens":300000},
            "last":{"inputTokens":39000,"outputTokens":1000,"totalTokens":40000},"modelContextWindow":200000
        }}}));
        let usage = reported_usage(&first);
        assert_eq!(usage.input_tokens, 290_000);
        assert_eq!(usage.context_tokens, Some(40_000));
        assert_eq!(usage.context_ratio(), Some(0.2));
        let compacted = protocol.accept(json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{
            "total":{"inputTokens":389000,"outputTokens":11000,"totalTokens":400000},
            "last":{"inputTokens":9000,"outputTokens":1000,"totalTokens":10000},"modelContextWindow":200000
        }}}));
        let usage = reported_usage(&compacted);
        assert_eq!(usage.total_tokens, 400_000);
        assert_eq!(usage.context_ratio(), Some(0.05));
    }

    #[test]
    fn codex_missing_last_does_not_substitute_cumulative_context() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None);
        let step = protocol.accept(json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{
            "total":{"inputTokens":290000,"outputTokens":10000,"totalTokens":300000},"modelContextWindow":200000
        }}}));
        assert_eq!(reported_usage(&step).context_ratio(), None);
    }

    #[test]
    fn claude_partial_cache_counts_do_not_claim_complete_input() {
        let mut response = ClaudeUsage::default();
        response.merge(&json!({"input_tokens":100,"output_tokens":20}));
        assert!(!response.snapshot().input_tokens_known);
        assert_eq!(response.snapshot().cache_write_input_tokens, None);
        response.merge(&json!({"cache_read_input_tokens":500}));
        assert!(!response.snapshot().input_tokens_known);
        response.merge(&json!({"cache_creation_input_tokens":200}));
        let usage = response.snapshot();
        assert!(usage.input_tokens_known);
        assert_eq!(usage.input_tokens, 800);
        assert_eq!(usage.cache_write_input_tokens, Some(200));
        response.merge(&json!({"cache_creation_input_tokens":0}));
        assert_eq!(response.snapshot().cache_write_input_tokens, Some(0));
    }

    #[test]
    fn claude_stream_usage_merges_caches_and_deduplicates_response_snapshots() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        let start = protocol.accept(json!({"type":"stream_event","event":{"type":"message_start","message":{
            "id":"m1","usage":{"input_tokens":100,"cache_read_input_tokens":500,"cache_creation_input_tokens":200,"output_tokens":1}
        }}}));
        assert_eq!(reported_usage(&start).input_tokens, 800);
        assert_eq!(reported_usage(&start).cache_write_input_tokens, Some(200));
        let delta = protocol.accept(json!({"type":"stream_event","event":{"type":"message_delta","usage":{"output_tokens":50}}}));
        let usage = reported_usage(&delta);
        assert_eq!(
            (
                usage.input_tokens,
                usage.cached_input_tokens,
                usage.output_tokens
            ),
            (800, 500, 50)
        );
        assert_eq!(usage.context_tokens, Some(850));
        for _ in 0..2 {
            let snapshot = protocol.accept(json!({"type":"assistant","message":{"id":"m1","content":[],
                "usage":{"input_tokens":100,"cache_read_input_tokens":500,"cache_creation_input_tokens":200,"output_tokens":1}
            }}));
            assert_eq!(reported_usage(&snapshot).total_tokens, 850);
            assert_eq!(reported_usage(&snapshot).turn_output_tokens, Some(50));
            assert_eq!(
                reported_usage(&snapshot).cache_write_input_tokens,
                Some(200)
            );
        }
    }

    #[test]
    fn claude_multiple_requests_accumulate_but_context_stays_latest_and_result_corrects_output() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        protocol.accept(json!({"type":"assistant","message":{"id":"m1","model":"main-model","content":[],
            "usage":{"input_tokens":100,"cache_read_input_tokens":500,"cache_creation_input_tokens":200,"output_tokens":50}
        }}));
        let second = protocol.accept(json!({"type":"assistant","message":{"id":"m2","model":"main-model","content":[],
            "usage":{"input_tokens":200,"cache_read_input_tokens":700,"cache_creation_input_tokens":100,"output_tokens":70}
        }}));
        let usage = reported_usage(&second);
        assert_eq!(
            (usage.input_tokens, usage.output_tokens, usage.total_tokens),
            (1800, 120, 1920)
        );
        assert_eq!(usage.context_tokens, Some(1070));
        // A duplicate of the earlier response must not replace current context.
        let old = protocol.accept(json!({"type":"assistant","message":{"id":"m1","content":[],"usage":{"output_tokens":50}}}));
        assert_eq!(reported_usage(&old).context_tokens, Some(1070));
        let result = protocol.accept(json!({"type":"result","subtype":"success","usage":{
            "input_tokens":300,"cache_read_input_tokens":1200,"cache_creation_input_tokens":300,"output_tokens":150
        },"modelUsage":{"main-model":{"outputTokens":999999,"contextWindow":200000},"subagent":{"contextWindow":1000000}}}));
        let usage = reported_usage(&result);
        assert!(result.done);
        assert_eq!(usage.total_tokens, 1950);
        assert_eq!(usage.turn_output_tokens, Some(150));
        assert_eq!(usage.context_tokens, Some(1070));
        assert_eq!(usage.context_window, 200_000);
    }

    #[test]
    fn claude_context_window_resolves_aliased_model_usage_by_canonical_model() {
        let usage = json!({
            "ccs-proxy--claude-opus-5-5": {"contextWindow": 1000000, "canonicalModel": "claude-opus-5-5"},
            "claude-haiku-5-5": {"contextWindow": 200000, "canonicalModel": "claude-haiku-5-5"}
        });
        assert_eq!(
            claude_context_window(&usage, "claude-opus-5-5"),
            Some(1_000_000)
        );
        assert_eq!(
            claude_context_window(&usage, "claude-haiku-5-5"),
            Some(200_000)
        );
        assert_eq!(claude_context_window(&usage, "claude-sonnet-5-5"), None);
        let ambiguous = json!({
            "a": {"contextWindow": 1000000, "canonicalModel": "m"},
            "b": {"contextWindow": 200000, "canonicalModel": "m"}
        });
        assert_eq!(claude_context_window(&ambiguous, "m"), None);
    }

    #[test]
    fn claude_subagent_usage_does_not_pollute_main_agent_context_or_speed() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        protocol.accept(json!({"type":"stream_event","event":{"type":"message_start","message":{"id":"main","usage":{"input_tokens":100,"output_tokens":1}}}}));
        let child = protocol.accept(json!({"type":"stream_event","parent_tool_use_id":"tool1","event":{"type":"message_start","message":{"id":"child","usage":{"input_tokens":10000,"output_tokens":500}}}}));
        assert!(
            !child
                .events
                .iter()
                .any(|event| matches!(event, Event::Usage(_)))
        );
        let delta = protocol.accept(json!({"type":"stream_event","event":{"type":"message_delta","usage":{"output_tokens":20}}}));
        assert_eq!(reported_usage(&delta).total_tokens, 120);
        let child = protocol.accept(json!({"type":"assistant","parent_tool_use_id":"tool1","message":{"id":"child","content":[],"usage":{"input_tokens":10000,"output_tokens":500}}}));
        assert!(
            !child
                .events
                .iter()
                .any(|event| matches!(event, Event::Usage(_)))
        );
    }

    #[test]
    fn claude_output_only_or_result_only_usage_does_not_invent_current_context() {
        let _locale = crate::test_support::chinese();
        let mut protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None);
        let output = protocol.accept(json!({"type":"assistant","message":{"id":"m1","content":[],"usage":{"output_tokens":20}}}));
        assert_eq!(reported_usage(&output).context_tokens, None);
        let result = protocol
            .accept(json!({"type":"result","usage":{"input_tokens":10000,"output_tokens":100}}));
        assert_eq!(reported_usage(&result).context_tokens, None);
        assert_eq!(reported_usage(&result).turn_output_tokens, Some(100));
    }

    #[test]
    fn permission_level_reaches_both_wire_formats() {
        let _locale = crate::test_support::chinese();
        let protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None)
            .with_permission(crate::domain::PermissionLevel::FullAccess);
        let args = protocol.args();
        let position = args
            .iter()
            .position(|arg| arg == "--permission-mode")
            .unwrap();
        assert_eq!(args[position + 1], "bypassPermissions");

        let protocol = Protocol::new(Provider::Claude, "C:\\work".into(), "hello".into(), None)
            .with_permission(crate::domain::PermissionLevel::ReadOnly);
        let args = protocol.args();
        let position = args
            .iter()
            .position(|arg| arg == "--permission-mode")
            .unwrap();
        assert_eq!(args[position + 1], "default");

        let mut protocol = Protocol::new(Provider::Codex, "C:\\work".into(), "hello".into(), None)
            .with_permission(crate::domain::PermissionLevel::FullAccess);
        let step = protocol.accept(json!({"id":1,"result":{}}));
        assert_eq!(step.writes[1]["params"]["sandbox"], "danger-full-access");
        let step = protocol.accept(json!({"id":2,"result":{"thread":{"id":"t"}}}));
        assert!(step.writes.is_empty() || step.writes[0]["method"] == "turn/start");
    }
}
