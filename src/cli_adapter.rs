//! Engine-independent contract between CLI integrations and the process runtime.
mod builtin;
mod gemini;
mod opencode;
mod qoder;
pub use builtin::{claude, codex};
pub use gemini::COMMAND_SOURCE as GEMINI_COMMANDS;
pub use gemini::gemini;
pub use opencode::COMMAND_SOURCE as OPENCODE_COMMANDS;
pub use opencode::opencode;
pub use qoder::COMMAND_SOURCE as QODER_COMMANDS;
pub use qoder::qoder;

fn validate_native_command(
    request: &AdapterRequest,
    source: crate::commands::Source,
) -> anyhow::Result<()> {
    use crate::commands::RequestIntent;
    anyhow::ensure!(
        !request.text_only || matches!(request.intent, RequestIntent::Message),
        conduit::i18n::text("commands.unsupported")
    );
    match &request.intent {
        RequestIntent::Message | RequestIntent::Discover => Ok(()),
        RequestIntent::Command(call)
            if request.native_id.is_some()
                && call.text() == request.prompt
                && call.verify(
                    source,
                    request.native_id.as_deref(),
                    &(source.builtins)()
                        .into_iter()
                        .filter(|command| command.unavailable.is_none())
                        .collect::<Vec<_>>(),
                ) =>
        {
            Ok(())
        }
        _ => anyhow::bail!(conduit::i18n::text("commands.stale")),
    }
}

use crate::{
    domain::PermissionLevel,
    protocol::{Approval, Step},
    providers::{ReasoningEffort, RuntimeRoute},
};
use serde_json::Value;
use std::{collections::BTreeMap, path::PathBuf};

/// Automation restrictions belong to the run, independently of chat permissions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolPolicy {
    #[default]
    Chat,
    Automation,
}

impl ToolPolicy {
    pub fn permission(self, requested: PermissionLevel) -> PermissionLevel {
        if self == Self::Automation {
            PermissionLevel::ReadOnly
        } else {
            requested
        }
    }
}

pub struct AdapterRequest {
    pub intent: crate::commands::RequestIntent,
    pub cwd: PathBuf,
    /// Working copies explicitly selected in this session, never paths from model output.
    pub additional_directories: Vec<PathBuf>,
    /// Design conversation: write only inside `cwd`, never escalate to full access.
    pub design_confined: bool,
    pub prompt: String,
    pub native_id: Option<String>,
    pub model: Option<String>,
    pub permission: PermissionLevel,
    pub tool_policy: ToolPolicy,
    pub effort: ReasoningEffort,
    pub route: RuntimeRoute,
    pub text_only: bool,
}

/// Secrets and prompts must not be formatted into logs.
pub struct LaunchSpec {
    pub args: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub input: InitialInput,
    pub completion: Completion,
}

pub enum InitialInput {
    Json(Value),
    /// Write the supplied bytes, then close stdin before reading the response.
    TextToEof(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    ProtocolEvent,
    SuccessfulExit,
}

/// One instance per turn. Factories only construct state; launch runs after the
/// save gate. The runtime retains this object until its process tree is empty.
/// JSON-lines over stdio is the base transport; poll/route_response provide
/// bounded native side channels without exposing them to the runtime.
pub(crate) mod child_history;

pub trait CliAdapter: Send {
    fn launch(&mut self) -> anyhow::Result<LaunchSpec>;
    fn accept(&mut self, value: Value) -> Step;
    fn startup_pending(&self) -> bool;
    /// Continue the same logical request in a fresh process after a successful
    /// terminal boundary. The runtime verifies cleanup before launching again.
    fn restart_after_completion(&mut self) -> bool {
        false
    }
    fn cancel_message(&self) -> Option<Value> {
        None
    }
    fn poll(&mut self) -> anyhow::Result<Vec<Value>> {
        Ok(vec![])
    }
    /// Return Some for a stdio response, None after handling it on a side channel.
    fn route_response(
        &mut self,
        _approval: &Approval,
        response: Value,
    ) -> anyhow::Result<Option<Value>> {
        Ok(Some(response))
    }
    fn automatic_approval(&self, approval: &Approval) -> Option<bool>;
    fn approval_response(&self, approval: &Approval, allow: bool) -> Value;
    fn user_input_response(
        &self,
        approval: &Approval,
        answers: &BTreeMap<String, Vec<String>>,
    ) -> Option<Value>;
    fn enable_full_access(&mut self);
    fn child_command(
        &mut self,
        _command: &crate::subagents::ChildCommand,
    ) -> Result<Value, String> {
        Err(conduit::i18n::text("subagents.control_unavailable"))
    }
}

pub type AdapterFactory = fn(AdapterRequest) -> Box<dyn CliAdapter>;

#[cfg(test)]
pub(crate) fn from_protocol(
    protocol: crate::protocol::Protocol,
    cwd: PathBuf,
) -> Box<dyn CliAdapter> {
    if protocol.provider() == crate::domain::Provider::OpenCode {
        Box::new(opencode::OpenCodeAdapter::new(protocol, cwd))
    } else {
        Box::new(builtin::StdioAdapter::new(protocol))
    }
}

#[cfg(test)]
mod tests;
