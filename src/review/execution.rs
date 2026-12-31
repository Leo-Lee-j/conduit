//! Process results observed in a transcript, associated with a later review capture.
//! They do not attest to the workspace contents when the process ran.
use super::fingerprint;
use crate::{
    domain::{ChatItem, ItemKind, Provider, SessionRecord},
    message_status::{ApprovalStatus, ToolStatus},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

pub mod observation;

const MAX_MESSAGES: usize = 256;
const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
const MAX_SCAN_BYTES: usize = 256 * 1024;
const MAX_RECORDS: usize = 8;
const MAX_RECORD_BYTES: usize = 8 * 1024;
const MAX_COMMAND_BYTES: usize = 2048;
const MAX_OUTPUT_BYTES: usize = 768;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Execution {
    pub message: String,
    /// First appearance of the tool item, not the process completion time.
    pub observed_at: Option<u64>,
    pub command: String,
    /// Recorded launch directory only. Never substitute the review workspace.
    pub cwd: Option<String>,
    pub exit_code: i64,
    pub status: ToolStatus,
    pub output: Option<String>,
    pub output_bytes: usize,
    pub output_truncated: bool,
    /// Hashes cover the complete stored input/result, before preview truncation.
    pub input_fingerprint: String,
    pub result_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<observation::Observation>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Commands {
    /// None means the loaded transcript did not establish a source user turn.
    pub user_message: Option<String>,
    pub skipped_messages: usize,
    pub unavailable: usize,
    pub omitted: usize,
    pub records: Vec<Execution>,
}

impl Commands {
    pub fn capture(source: &SessionRecord) -> Self {
        let mut capture = Self::default();
        if !source.transcript.loaded {
            return capture;
        }
        let Some(start) = source
            .messages
            .iter()
            .rposition(|m| m.kind == ItemKind::User)
        else {
            return capture;
        };
        let user = &source.messages[start].key;
        if user.is_empty() || user.len() > 512 {
            return capture;
        }
        capture.user_message = Some(user.clone());
        let messages = &source.messages[start + 1..];
        capture.skipped_messages = messages.len().saturating_sub(MAX_MESSAGES);
        let messages = &messages[capture.skipped_messages..];
        let mut bytes = 0usize;
        // An ambiguous message key cannot be used for provenance or navigation.
        let mut seen = HashSet::new();
        let mut duplicate = HashSet::new();
        for item in messages {
            if !seen.insert(&item.key) {
                duplicate.insert(&item.key);
            }
        }
        for item in messages.iter().rev().filter(|m| m.kind == ItemKind::Tool) {
            let size = item.input.len().saturating_add(item.detail.len());
            if size > MAX_PAYLOAD_BYTES || bytes.saturating_add(size) > MAX_SCAN_BYTES {
                capture.omitted += 1;
                continue;
            }
            bytes += size;
            let Some(input) = command_input(item, source.provider) else {
                continue;
            };
            if duplicate.contains(&item.key) {
                capture.omitted += 1;
                continue;
            }
            let Some(record) =
                Execution::capture(item, &input, source.provider).map(|r| r.observed(source))
            else {
                capture.unavailable += 1;
                continue;
            };
            if capture.records.len() == MAX_RECORDS {
                capture.omitted += 1;
                continue;
            }
            capture.records.push(record);
            if serde_json::to_vec(&capture).map_or(true, |v| v.len() > MAX_RECORD_BYTES) {
                capture.records.pop();
                capture.omitted += 1;
            }
        }
        capture.records.reverse();
        // Final omission counts can grow after the last accepted record.
        while serde_json::to_vec(&capture).map_or(true, |v| v.len() > MAX_RECORD_BYTES)
            && !capture.records.is_empty()
        {
            capture.records.remove(0);
            capture.omitted += 1;
        }
        capture
    }
}

fn command_input(item: &ChatItem, provider: Provider) -> Option<Value> {
    let input: Value = serde_json::from_str(&item.input).ok()?;
    if input.get("server").is_some() || input.get("tool").is_some() {
        return None;
    }
    let command = input
        .get("command")
        .or_else(|| input.get("cmd"))?
        .as_str()?;
    // Native Codex commandExecution uses the command itself as its title.
    // Other tools must use an explicitly recognized shell tool name.
    if !(provider == Provider::Codex && item.text == command)
        && !matches!(
            item.text.as_str(),
            "Bash" | "exec_command" | "shell" | "shell_command" | "run_shell_command"
        )
    {
        return None;
    }
    Some(input)
}

// Local diagnosis has no transport budget. Use the same validated envelope
// as review evidence, without hashing, copying output or looking up observations.
pub(crate) fn local_exit(item: &ChatItem, provider: Provider) -> Option<i64> {
    if provider != Provider::Codex
        || item.kind != ItemKind::Tool
        || item.input.len().saturating_add(item.detail.len()) > MAX_PAYLOAD_BYTES
    {
        return None;
    }
    let input = command_input(item, provider)?;
    native_result(item, &input, provider).map(|(_, _, _, code)| code)
}

fn native_result<'a>(
    item: &ChatItem,
    input: &'a Value,
    provider: Provider,
) -> Option<(ToolStatus, &'a str, Value, i64)> {
    let status = if item.status == "完成" {
        ToolStatus::Completed
    } else {
        ToolStatus::from_wire(item.status.as_str())
    };
    if !matches!(status, ToolStatus::Completed | ToolStatus::Failed)
        || item.status.eq_ignore_ascii_case("aborted")
        || item
            .approval
            .as_ref()
            .is_some_and(|a| a.status != ApprovalStatus::Allowed)
        || item.key.is_empty()
        || item.key.len() > 512
    {
        return None;
    }
    let command = input
        .get("command")
        .or_else(|| input.get("cmd"))?
        .as_str()?;
    // Only the Codex native adapter/importer constructs this process-result
    // envelope. Claude/shell detail is stdout, which may itself contain JSON
    // resembling an exit-code envelope and must not become process evidence.
    if provider != Provider::Codex || item.text != command {
        return None;
    }
    if command.trim().is_empty() || command.len() > MAX_COMMAND_BYTES {
        return None;
    }
    let result: Value = serde_json::from_str(&item.detail).ok()?;
    // A successful tool envelope or prose saying "tests passed" is insufficient.
    let exit_code = result.get("exitCode")?.as_i64()?;
    if result
        .get("exitCode")
        .is_some_and(|v| v.as_i64() != Some(exit_code))
        || result
            .get("exit_code")
            .is_some_and(|v| v.as_i64() != Some(exit_code))
        || result.get("session_id").is_some_and(|v| !v.is_null())
    {
        return None;
    }
    Some((status, command, result, exit_code))
}

impl Execution {
    fn capture(item: &ChatItem, input: &Value, provider: Provider) -> Option<Self> {
        let (status, command, result, exit_code) = native_result(item, input, provider)?;
        let cwd = input.get("cwd").or_else(|| input.get("workdir"));
        let cwd = match cwd {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) if value.is_empty() => None,
            Some(Value::String(value)) if value.len() <= 1024 => Some(value.clone()),
            _ => return None,
        };
        let output = result.get("output").and_then(Value::as_str);
        let output_bytes = output.map_or(0, str::len);
        Some(Self {
            message: item.key.clone(),
            observed_at: (item.created_at > 0).then_some(item.created_at),
            command: command.into(),
            cwd,
            exit_code,
            status,
            output: output.map(|text| {
                text[..text.floor_char_boundary(MAX_OUTPUT_BYTES.min(text.len()))].into()
            }),
            output_bytes,
            output_truncated: output_bytes > MAX_OUTPUT_BYTES,
            input_fingerprint: fingerprint(&item.input),
            result_fingerprint: fingerprint(&item.detail),
            observation: None,
        })
    }

    fn observed(mut self, source: &SessionRecord) -> Self {
        self.observation = source.command_observations.for_execution(&self).cloned();
        self
    }

    pub fn matches(&self, source: &SessionRecord) -> bool {
        // Observations are retained historical annotations. Evicting the live
        // ledger must not prevent opening an otherwise unchanged command.
        let expected = Self {
            observation: None,
            ..self.clone()
        };
        let mut items = source
            .messages
            .iter()
            .filter(|item| item.key == self.message);
        let Some(item) = items.next() else {
            return false;
        };
        items.next().is_none()
            && item.kind == ItemKind::Tool
            && item.input.len().saturating_add(item.detail.len()) <= MAX_PAYLOAD_BYTES
            && command_input(item, source.provider)
                .and_then(|input| Self::capture(item, &input, source.provider))
                .as_ref()
                == Some(&expected)
    }

    pub fn matches_turn(&self, source: &SessionRecord, user: &str) -> bool {
        if !self.matches(source) {
            return false;
        }
        let mut users = source
            .messages
            .iter()
            .enumerate()
            .filter(|(_, m)| m.key == user);
        let Some((start, item)) = users.next() else {
            return false;
        };
        item.kind == ItemKind::User
            && users.next().is_none()
            && source.messages[start + 1..]
                .iter()
                .take_while(|m| m.kind != ItemKind::User)
                .any(|m| m.key == self.message)
    }
}

#[cfg(test)]
pub(crate) mod tests;
