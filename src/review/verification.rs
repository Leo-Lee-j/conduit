//! Explicit local verification against an owned copy, never an event observation.
use crate::{child::Child, git::observation, run_configs::RunConfig};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub mod candidates;
mod copy;
pub mod evidence;
mod process;
pub mod requirements;
#[cfg(test)]
mod tests;

const MAX_RECORDS: usize = 32;
const MAX_OUTPUT: usize = 8 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Ledger {
    records: Vec<Record>,
    #[serde(skip)]
    running: HashSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Record {
    pub id: String,
    pub workspace: PathBuf,
    pub name: String,
    pub command: String,
    pub cwd: String,
    pub configuration: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_id: Option<u64>,
    pub requested_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirements: Option<requirements::Requirements>,
    pub result: Option<ResultRecord>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResultRecord {
    pub snapshot: Option<observation::Snapshot>,
    pub copy_root: Option<PathBuf>,
    pub inputs: Option<String>,
    pub executable: Option<PathBuf>,
    pub args: Vec<String>,
    pub launch_cwd: Option<PathBuf>,
    pub started_at_ms: Option<u64>,
    pub finished_at_ms: u64,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_stage: Option<FailureStage>,
    pub stdout: String,
    pub stderr: String,
    pub output_truncated: bool,
    /// Only the initially copied paths; generated files are not compared.
    pub inputs_unchanged: Option<bool>,
    pub cleanup_error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Outcome {
    Exited(u32),
    Descendants(u32),
    Cancelled,
    TimedOut,
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureStage {
    Configuration,
    SourceSnapshot,
    IsolatedCopy,
    CommandLaunch,
    ProcessExecution,
}

impl FailureStage {
    pub fn label(self) -> String {
        label(match self {
            Self::Configuration => "review.controlled_stage_configuration",
            Self::SourceSnapshot => "review.controlled_stage_snapshot",
            Self::IsolatedCopy => "review.controlled_stage_copy",
            Self::CommandLaunch => "review.controlled_stage_launch",
            Self::ProcessExecution => "review.controlled_stage_execution",
        })
    }
}

fn label(key: &'static str) -> String {
    conduit::i18n::text(key)
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Ledger {
    pub fn latest(&self, config: &RunConfig) -> Option<&Record> {
        if config.id == 0 {
            return None;
        }
        let hash = configuration(config)?;
        self.records.iter().rev().find(|r| {
            r.workspace == config.workspace
                && (r.config_id == Some(config.id)
                    || (r.config_id.is_none() && r.configuration == hash))
        })
    }

    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn active(&self, id: &str) -> bool {
        self.running.contains(id)
    }

    pub fn release(&mut self, id: &str) {
        self.running.remove(id);
    }

    pub fn reserve(
        &mut self,
        config: &RunConfig,
        requirements: Option<requirements::Requirements>,
    ) -> Result<Record, String> {
        config.validate().map_err(|e| e.to_string())?;
        if let Some(requirements) = &requirements {
            requirements.validate()?;
        }
        if self.records.len() >= MAX_RECORDS || !self.running.is_empty() {
            return Err(label("review.controlled_limit"));
        }
        let command = config.preview().map_err(|e| e.to_string())?;
        let encoded = serde_json::to_vec(config).map_err(|e| e.to_string())?;
        if command.len() > 4096 || encoded.len() > 16 * 1024 {
            return Err(label("review.evidence_limit"));
        }
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let requested_at_ms = now();
        let id = format!(
            "{}-{}-{}",
            std::process::id(),
            requested_at_ms,
            SERIAL.fetch_add(1, Ordering::Relaxed)
        );
        let record = Record {
            id: id.clone(),
            workspace: config.workspace.clone(),
            name: config.name.clone(),
            command,
            cwd: config.cwd.clone(),
            configuration: digest(&encoded),
            config_id: (config.id != 0).then_some(config.id),
            requested_at_ms,
            requirements,
            result: None,
        };
        self.running.insert(id);
        self.records.push(record.clone());
        Ok(record)
    }

    pub fn finish(&mut self, request: &Record, result: ResultRecord) -> bool {
        if !self.running.contains(&request.id) {
            return false;
        }
        let Some(record) = self.records.iter_mut().find(|r| {
            r.id == request.id
                && r.workspace == request.workspace
                && r.configuration == request.configuration
                && r.requested_at_ms == request.requested_at_ms
                && r.requirements == request.requirements
                && r.result.is_none()
        }) else {
            return false;
        };
        record.result = Some(result);
        self.running.remove(&request.id);
        true
    }

    pub fn remove(&mut self, workspace: &Path, id: &str) -> bool {
        if self.active(id) {
            return false;
        }
        let before = self.records.len();
        self.records
            .retain(|r| r.id != id || r.workspace != workspace);
        before != self.records.len()
    }
}

pub fn configuration(config: &RunConfig) -> Option<String> {
    Some(digest(&serde_json::to_vec(config).ok()?))
}

impl Record {
    pub fn mismatch(
        &self,
        config: &RunConfig,
        current: &requirements::Requirements,
    ) -> Option<&'static str> {
        if self.workspace != config.workspace
            || configuration(config).as_ref() != Some(&self.configuration)
        {
            return Some("workflow.check_config_changed");
        }
        let Some(previous) = &self.requirements else {
            return Some("review.controlled_requirements_unknown");
        };
        if previous.session != current.session {
            return Some("review.controlled_requirements_source");
        }
        if previous.turn.is_none() || previous.turn != current.turn {
            return Some("workflow.check_other_turn");
        }
        (previous != current).then_some("workflow.check_tasks_changed")
    }
}

impl ResultRecord {
    fn empty() -> Self {
        Self {
            snapshot: None,
            copy_root: None,
            inputs: None,
            executable: None,
            args: vec![],
            launch_cwd: None,
            started_at_ms: None,
            finished_at_ms: now(),
            outcome: Outcome::Failed(label("review.controlled_failed")),
            failure_stage: None,
            stdout: String::new(),
            stderr: String::new(),
            output_truncated: false,
            inputs_unchanged: None,
            cleanup_error: None,
        }
    }
}

impl Outcome {
    pub fn label(&self) -> String {
        match self {
            Self::Exited(code) => {
                conduit::i18n::format("review.controlled_exit", &[("code", code.to_string())])
            }
            Self::Descendants(code) => conduit::i18n::format(
                "review.controlled_descendants",
                &[("code", code.to_string())],
            ),
            Self::Cancelled => label("review.controlled_cancelled"),
            Self::TimedOut => label("review.controlled_timeout"),
            Self::Failed(error) => format!("{}: {error}", label("review.controlled_failed")),
        }
    }
}

pub fn execute(config: RunConfig, cancel: &AtomicBool) -> ResultRecord {
    execute_with_timeout(config, cancel, TIMEOUT)
}

fn execute_with_timeout(
    mut config: RunConfig,
    cancel: &AtomicBool,
    timeout: Duration,
) -> ResultRecord {
    let mut result = ResultRecord::empty();
    let mut owned = None;
    let mut failure_stage = FailureStage::Configuration;
    let run =
        (|| -> anyhow::Result<()> {
            config.validate()?;
            anyhow::ensure!(
                !cancel.load(Ordering::Acquire),
                label("review.controlled_cancelled")
            );
            failure_stage = FailureStage::SourceSnapshot;
            let original_root = config.workspace.canonicalize()?;
            let original_cwd = config.workspace.join(&config.cwd).canonicalize()?;
            let relative = original_cwd.strip_prefix(&original_root)?.to_owned();
            let frozen = observation::freeze(&original_root, &original_cwd)
                .map_err(|e| anyhow::anyhow!(e.label()))?;
            result.snapshot = Some(frozen.snapshot.clone());
            failure_stage = FailureStage::IsolatedCopy;
            owned = Some(copy::Copy::new(&frozen.snapshot.root)?);
            let copy = owned.as_mut().unwrap();
            result.copy_root = Some(copy.root.clone());
            copy.materialize(frozen, &relative, cancel)?;
            result.inputs = Some(copy.fingerprint());
            config.workspace = copy.root.clone();
            config.cwd = relative.to_string_lossy().into_owned();
            failure_stage = FailureStage::CommandLaunch;
            let command = config.command()?;
            // Child uses native argv quoting. Batch wrappers need cmd's separate
            // quoting contract, so never silently execute them with native quoting.
            anyhow::ensure!(command.exe.extension().is_some_and(|e|
            e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("com")),
            label("review.controlled_native"));
            result.executable = Some(command.exe.clone());
            result.args = command.args.clone();
            result.launch_cwd = Some(command.cwd.clone());
            anyhow::ensure!(copy.unchanged()?, label("review.snapshot_unstable"));
            if cancel.load(Ordering::Acquire) {
                result.outcome = Outcome::Cancelled;
                return Ok(());
            }
            process::run(command, cancel, timeout, &mut result)?;
            if result.cleanup_error.is_none() {
                result.inputs_unchanged = copy.unchanged().ok();
            }
            Ok(())
        })();
    if let Err(error) = run {
        result.outcome = if cancel.load(Ordering::Acquire) {
            Outcome::Cancelled
        } else {
            Outcome::Failed(short(&format!("{error:#}"), 2048))
        };
        if matches!(result.outcome, Outcome::Failed(_)) {
            result.failure_stage = Some(failure_stage);
        }
    }
    result.finished_at_ms = now();
    if let Some(copy) = owned {
        if result.cleanup_error.is_some() {
            copy.preserve();
        } else {
            result.cleanup_error = copy.cleanup().err().map(|e| short(&e.to_string(), 1024));
        }
    }
    result
}

fn short(value: &str, limit: usize) -> String {
    let mut end = value.len().min(limit);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    value[..end].to_owned()
}

#[cfg(test)]
mod failure_stage_tests {
    use super::*;

    #[test]
    fn legacy_result_records_default_to_no_failure_stage() {
        let mut result = ResultRecord::empty();
        result.failure_stage = Some(FailureStage::Configuration);
        let mut value = serde_json::to_value(result).unwrap();
        value.as_object_mut().unwrap().remove("failure_stage");

        let restored: ResultRecord = serde_json::from_value(value).unwrap();
        assert_eq!(restored.failure_stage, None);
    }
}
