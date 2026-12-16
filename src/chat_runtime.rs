use crate::{
    child::{Child, available},
    cli_adapter::{AdapterRequest, CliAdapter, Completion, InitialInput, LaunchSpec},
    domain::{PermissionLevel, Provider},
    protocol::{Approval, Event},
};
use anyhow::{Result, bail};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const PROCESS_CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
use crate::protocol::Protocol;
#[cfg(test)]
mod adapter_tests;
#[cfg(test)]
mod claude_subagent_tests;
#[cfg(test)]
mod claude_tests;
#[cfg(test)]
mod codex_tests;
#[cfg(test)]
mod gemini_tests;
#[cfg(test)]
mod local_http;
#[cfg(test)]
mod opencode_tests;

enum Control {
    Child {
        command: crate::subagents::ChildCommand,
        result: mpsc::Sender<crate::subagents::CommandOutcome>,
    },
    Decision {
        id: String,
        allow: bool,
    },
    Answer {
        id: String,
        answers: std::collections::BTreeMap<String, Vec<String>>,
    },
    EnableFullAccess,
}
#[derive(Default)]
struct ApprovalBroker {
    next: u64,
    pending: HashMap<String, Approval>,
    tickets: HashMap<String, String>,
}
impl ApprovalBroker {
    fn issue(&mut self, mut approval: Approval) -> Result<Approval> {
        let source = approval.id.clone();
        if self.pending.contains_key(&source) {
            bail!(conduit::i18n::text(
                "chat_runtime.cli_repeated_a_pending_approval_id_task"
            ));
        }
        self.next += 1;
        approval.id = format!("approval-{}", self.next);
        self.tickets.insert(approval.id.clone(), source.clone());
        self.pending.insert(source, approval.clone());
        Ok(approval)
    }
    fn revoke(&mut self, source: &str) -> Option<String> {
        let approval = self.pending.remove(source)?;
        self.tickets.remove(&approval.id);
        Some(approval.id)
    }
    fn take(&mut self, ticket: &str) -> Option<Approval> {
        let source = self.tickets.remove(ticket)?;
        self.pending.remove(&source)
    }
    fn get(&self, ticket: &str) -> Option<&Approval> {
        self.pending.get(self.tickets.get(ticket)?)
    }
}
pub struct StartRequest {
    pub intent: crate::commands::RequestIntent,
    pub provider: Provider,
    pub executable: PathBuf,
    pub cwd: PathBuf,
    pub additional_directories: Vec<PathBuf>,
    /// The session belongs to a design project; `cwd` is its managed directory.
    pub design_confined: bool,
    pub prompt: String,
    pub native_id: Option<String>,
    pub model: Option<String>,
    pub permission: PermissionLevel,
    pub tool_policy: crate::cli_adapter::ToolPolicy,
    pub effort: crate::providers::ReasoningEffort,
    pub route: crate::providers::RuntimeRoute,
}

pub struct ChatRuntime {
    identity: String,
    // Capture the launched engine; settings and the selected session may change later.
    cli_provider: Option<Provider>,
    pub events: crate::event_queue::Receiver,
    controls: Sender<Control>,
    cancelled: Arc<AtomicBool>,
}
#[cfg(all(test, feature = "ui-tests", feature = "remote"))]
type TestInputAnswer = (String, std::collections::BTreeMap<String, Vec<String>>);

impl ChatRuntime {
    fn next_identity() -> String {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        // Include the process/time so restored history cannot suppress a new
        // request when regeneration reuses a transcript prefix after restart.
        format!(
            "{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }
    /// Unique to this runtime, including when a later turn reuses local tickets.
    pub(crate) fn identity(&self) -> &str {
        &self.identity
    }
    pub(crate) fn cli_provider(&self) -> Option<Provider> {
        self.cli_provider
    }
    /// Controllable event source for UI concurrency regressions; starts no CLI.
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn test_channel() -> (Self, crate::event_queue::Sender) {
        let (sender, events) = crate::event_queue::channel();
        let (controls, _) = mpsc::channel();
        (
            Self {
                identity: Self::next_identity(),
                cli_provider: None,
                events,
                controls,
                cancelled: Arc::new(AtomicBool::new(false)),
            },
            sender,
        )
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn test_approval_channel() -> (
        Self,
        crate::event_queue::Sender,
        impl Fn() -> Option<(String, bool)>,
    ) {
        let (mut runtime, events) = Self::test_channel();
        let (controls, receiver) = mpsc::channel();
        runtime.controls = controls;
        (runtime, events, move || match receiver.try_recv() {
            Ok(Control::Decision { id, allow }) => Some((id, allow)),
            Ok(_) => panic!("expected an approval decision"),
            Err(_) => None,
        })
    }
    #[cfg(all(test, feature = "ui-tests", feature = "remote"))]
    pub(crate) fn test_input_channel() -> (
        Self,
        crate::event_queue::Sender,
        impl Fn() -> Option<TestInputAnswer>,
    ) {
        let (mut runtime, events) = Self::test_channel();
        let (controls, receiver) = mpsc::channel();
        runtime.controls = controls;
        (runtime, events, move || match receiver.try_recv() {
            Ok(Control::Answer { id, answers }) => Some((id, answers)),
            Ok(_) => panic!("expected a question answer"),
            Err(_) => None,
        })
    }
    #[cfg(all(test, feature = "ui-tests"))]
    pub(crate) fn test_child_channel() -> (
        Self,
        impl Fn() -> Option<(
            crate::subagents::ChildCommand,
            mpsc::Sender<crate::subagents::CommandOutcome>,
        )>,
    ) {
        let (mut runtime, _) = Self::test_channel();
        let (controls, receiver) = mpsc::channel();
        runtime.controls = controls;
        (runtime, move || match receiver.try_recv() {
            Ok(Control::Child { command, result }) => Some((command, result)),
            _ => None,
        })
    }

    /// Isolated helper turn; never resumes or mutates the chat conversation.
    #[cfg(test)]
    #[allow(dead_code)]
    pub fn start_text(
        provider: Provider,
        executable: PathBuf,
        prompt: String,
        model: Option<String>,
    ) -> Self {
        Self::start_text_with_route(provider, executable, prompt, model, Default::default())
    }
    #[allow(dead_code)] // compatibility entry point for callers without a workspace
    pub fn start_text_with_route(
        provider: Provider,
        executable: PathBuf,
        prompt: String,
        model: Option<String>,
        route: crate::providers::RuntimeRoute,
    ) -> Self {
        Self::start_text_with_route_in(
            provider,
            executable,
            prompt,
            model,
            route,
            std::env::temp_dir(),
        )
    }

    /// Preserve workspace-native provider/config discovery for helper requests.
    pub fn start_text_with_route_in(
        provider: Provider,
        executable: PathBuf,
        prompt: String,
        model: Option<String>,
        route: crate::providers::RuntimeRoute,
        cwd: PathBuf,
    ) -> Self {
        Self::start_text_with_prompt_in(
            provider,
            executable,
            move |_| Ok(prompt),
            model,
            route,
            cwd,
        )
    }

    /// Prepare potentially expensive input on the cancellable CLI worker.
    pub fn start_text_with_prompt_in(
        provider: Provider,
        executable: PathBuf,
        prepare: impl FnOnce(&AtomicBool) -> Result<String> + Send + 'static,
        model: Option<String>,
        route: crate::providers::RuntimeRoute,
        cwd: PathBuf,
    ) -> Self {
        let directory = cwd.clone();
        let mut runtime = Self::start_adapter_factory(
            move |stop| {
                let prompt = prepare(stop)?;
                let adapter = (provider.descriptor().adapter)(AdapterRequest {
                    intent: Default::default(),
                    cwd: directory,
                    additional_directories: Vec::new(),
                    design_confined: false,
                    prompt,
                    native_id: None,
                    model,
                    permission: PermissionLevel::ReadOnly,
                    tool_policy: Default::default(),
                    effort: Default::default(),
                    route,
                    text_only: true,
                });
                Ok(adapter)
            },
            executable,
            None,
            cwd,
            None,
        );
        runtime.cli_provider = Some(provider);
        runtime
    }
    #[cfg(test)]
    pub fn start(
        provider: Provider,
        executable: PathBuf,
        cwd: PathBuf,
        prompt: String,
        native_id: Option<String>,
        model: Option<String>,
        permission: PermissionLevel,
    ) -> Self {
        Self::start_request(StartRequest {
            intent: Default::default(),
            provider,
            executable,
            cwd,
            additional_directories: Vec::new(),
            design_confined: false,
            prompt,
            native_id,
            model,
            permission,
            tool_policy: Default::default(),
            effort: Default::default(),
            route: Default::default(),
        })
    }
    #[cfg(test)]
    pub fn start_request(request: StartRequest) -> Self {
        Self::start_request_gated(request, None)
    }
    pub(crate) fn start_after_save(request: StartRequest) -> (Self, Sender<()>) {
        let (release, wait) = mpsc::channel();
        (Self::start_request_gated(request, Some(wait)), release)
    }
    fn start_request_gated(request: StartRequest, gate: Option<Receiver<()>>) -> Self {
        let StartRequest {
            intent,
            provider,
            executable,
            cwd,
            additional_directories,
            design_confined,
            prompt,
            native_id,
            model,
            permission,
            tool_policy,
            effort,
            route,
        } = request;
        let adapter = (provider.descriptor().adapter)(AdapterRequest {
            intent,
            cwd: cwd.clone(),
            // A confined design run receives no extra writable roots.
            additional_directories: if design_confined {
                Vec::new()
            } else {
                additional_directories
            },
            design_confined,
            prompt,
            native_id,
            model,
            // Confinement is a ceiling, not a grant to a read-only conversation.
            permission: if design_confined && permission == PermissionLevel::FullAccess {
                PermissionLevel::WorkspaceWrite
            } else {
                permission
            },
            tool_policy,
            effort,
            route,
            text_only: false,
        });
        let mut runtime = Self::start_adapter_gated(adapter, executable, None, cwd, gate);
        runtime.cli_provider = Some(provider);
        runtime
    }

    #[cfg(test)]
    fn start_for_approval_test(
        provider: Provider,
        executable: PathBuf,
        cwd: PathBuf,
        prompt: String,
        claude_model: Option<String>,
        claude_permission_mode: Option<String>,
    ) -> Self {
        let mut protocol =
            Protocol::new(provider, cwd.to_string_lossy().into_owned(), prompt, None);
        protocol.approval_test = true;
        protocol.test_model = claude_model;
        protocol.test_permission_mode = claude_permission_mode;
        let args = protocol.args();
        Self::start_command(protocol, executable, args, cwd)
    }
    #[cfg(test)]
    fn start_command(
        protocol: Protocol,
        executable: PathBuf,
        args: Vec<String>,
        cwd: PathBuf,
    ) -> Self {
        let provider = protocol.provider();
        let adapter = crate::cli_adapter::from_protocol(protocol, cwd.clone());
        let mut runtime = Self::start_adapter_gated(adapter, executable, Some(args), cwd, None);
        runtime.cli_provider = Some(provider);
        runtime
    }
    /// A read-only history adapter has no resumed thread and never owns a model turn.
    pub(crate) fn read_child_history(
        executable: PathBuf,
        cwd: PathBuf,
        route: crate::providers::RuntimeRoute,
        thread: String,
        parent: String,
        result: mpsc::Sender<crate::cli_adapter::child_history::Snapshot>,
    ) -> Self {
        let adapter = crate::cli_adapter::child_history::Reader::new(
            cwd.clone(),
            route,
            thread,
            parent,
            result,
        );
        let mut runtime = Self::start_adapter_gated(Box::new(adapter), executable, None, cwd, None);
        runtime.cli_provider = Some(Provider::Codex);
        runtime
    }

    /// Native files are read on a cancellable worker; no CLI or model turn is started.
    pub(crate) fn read_native_child_history(
        provider: Provider,
        cwd: PathBuf,
        binding: crate::subagents::ChildBinding,
        result: mpsc::Sender<crate::cli_adapter::child_history::Snapshot>,
    ) -> Self {
        Self::start_worker(move |stop, _, _, _| {
            let snapshot = crate::history::children::read(provider, &cwd, &binding, &stop)?;
            result.send(snapshot)?;
            Ok(())
        })
    }

    fn start_adapter_gated(
        adapter: Box<dyn CliAdapter>,
        executable: PathBuf,
        args: Option<Vec<String>>,
        cwd: PathBuf,
        gate: Option<Receiver<()>>,
    ) -> Self {
        Self::start_adapter_factory(move |_| Ok(adapter), executable, args, cwd, gate)
    }

    fn start_adapter_factory(
        build: impl FnOnce(&AtomicBool) -> Result<Box<dyn CliAdapter>> + Send + 'static,
        executable: PathBuf,
        args: Option<Vec<String>>,
        cwd: PathBuf,
        gate: Option<Receiver<()>>,
    ) -> Self {
        let mut build = Some(build);
        // Keep the adapter in the worker closure through child cleanup.
        let mut active = None;
        let command = LaunchCommand {
            executable,
            args,
            cwd,
        };
        Self::start_worker(move |stop, rx, tx, child| {
            if let Some(gate) = &gate {
                loop {
                    if stop.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    match gate.recv_timeout(Duration::from_millis(20)) {
                        Ok(()) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => bail!(conduit::i18n::text(
                            "chat_runtime.save_not_confirmed_message_not_sent"
                        )),
                    }
                }
            }
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let build = build.take().expect("worker runs once");
            let adapter = active.insert(build(&stop)?);
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            loop {
                execute(adapter.as_mut(), &command, stop.clone(), &rx, tx, child)?;
                if stop.load(Ordering::Acquire) || !adapter.restart_after_completion() {
                    return Ok(());
                }
                if let Some(previous) = child.as_ref() {
                    let mut finished = Event::Finished {
                        error: None,
                        cancelled: false,
                    };
                    cleanup_process(previous, tx, &mut finished, PROCESS_CLEANUP_TIMEOUT);
                    if let Event::Finished {
                        error: Some(error), ..
                    } = finished
                    {
                        bail!("{error}");
                    }
                }
                *child = None;
                if stop.load(Ordering::Acquire) {
                    return Ok(());
                }
            }
        })
    }

    fn start_worker(
        mut work: impl FnMut(
            Arc<AtomicBool>,
            Receiver<Control>,
            &crate::event_queue::Sender,
            &mut Option<Child>,
        ) -> Result<()>
        + Send
        + 'static,
    ) -> Self {
        let (tx, events) = crate::event_queue::channel();
        let (controls, rx) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        thread::spawn(move || {
            let sender = tx.clone();
            // Keep ownership outside the unwind boundary, including startup and
            // writer setup, so a panic cannot lose the process verification handle.
            let mut child = None;
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                work(stop.clone(), rx, &tx, &mut child)
            }));
            let mut finished = finished_event(outcome, stop.load(Ordering::Acquire));
            if let Some(child) = child {
                cleanup_process(&child, &sender, &mut finished, PROCESS_CLEANUP_TIMEOUT);
            }
            // Retain adapter resources through verified process cleanup, even
            // when the launch or protocol loop panics.
            drop(work);
            if let Event::Finished { cancelled, .. } = &mut finished {
                *cancelled = stop.load(Ordering::Acquire);
            }
            let _ = sender.send(finished);
        });
        Self {
            identity: Self::next_identity(),
            cli_provider: None,
            events,
            controls,
            cancelled,
        }
    }
    pub(crate) fn child_command(
        &self,
        command: crate::subagents::ChildCommand,
    ) -> Receiver<crate::subagents::CommandOutcome> {
        let (tx, rx) = mpsc::channel();
        let _ = self.controls.send(Control::Child {
            command,
            result: tx,
        });
        rx
    }
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub fn decide(&self, id: String, allow: bool) {
        self.try_decide(id, allow);
    }
    pub(crate) fn try_decide(&self, id: String, allow: bool) -> bool {
        self.controls.send(Control::Decision { id, allow }).is_ok()
    }
    pub fn answer(&self, id: String, answers: std::collections::BTreeMap<String, Vec<String>>) {
        let _ = self.controls.send(Control::Answer { id, answers });
    }
    pub fn enable_full_access(&self) {
        if !self.is_cancelled() {
            let _ = self.controls.send(Control::EnableFullAccess);
        }
    }
}

fn finished_event(
    outcome: std::result::Result<Result<()>, Box<dyn std::any::Any + Send + 'static>>,
    cancelled: bool,
) -> Event {
    let error = match outcome {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(format!("{error:#}")),
        Err(_) => Some(
            conduit::i18n::text_static(
                "chat_runtime.cli_worker_failed_process_cleanup_started_check",
            )
            .into(),
        ),
    };
    Event::Finished { error, cancelled }
}
impl Drop for ChatRuntime {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Lines {
    buffer: Vec<u8>,
    eof: bool,
}
impl Lines {
    fn new() -> Self {
        Self {
            buffer: vec![],
            eof: false,
        }
    }
    fn poll(&mut self, file: &mut File) -> Result<Vec<Value>> {
        let count = match available(file) {
            Ok(count) => count,
            Err(error) if matches!(error.raw_os_error(), Some(109 | 232 | 233)) => {
                self.eof = true;
                0
            }
            Err(error) => return Err(error.into()),
        };
        let mut chunk = [0; 32768];
        let count = (count as usize).min(chunk.len());
        if count > 0 {
            let count = file.read(&mut chunk[..count])?;
            // Bound each pending message below, not the lifetime of the stream:
            // long turns can emit many small messages without growing this buffer.
            self.buffer.extend_from_slice(&chunk[..count]);
        }
        let mut messages = vec![];
        let mut consumed = 0;
        for (index, byte) in self.buffer.iter().enumerate() {
            if *byte == b'\n' {
                let line = &self.buffer[consumed..index];
                consumed = index + 1;
                if line.len() > 8 * 1024 * 1024 {
                    bail!(conduit::i18n::text(
                        "chat_runtime.cli_protocol_message_exceeds_the_8_mib"
                    ));
                }
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                messages.push(serde_json::from_slice(line).map_err(|_| {
                    anyhow::anyhow!(conduit::i18n::text(
                        "chat_runtime.cli_returned_a_non_json_protocol_message"
                    ))
                })?);
            }
        }
        self.buffer.drain(..consumed);
        if self.buffer.len() > 8 * 1024 * 1024 {
            bail!(conduit::i18n::text(
                "chat_runtime.cli_protocol_message_exceeds_the_8_mib"
            ));
        }
        if self.eof && !self.buffer.is_empty() {
            messages.push(serde_json::from_slice(&self.buffer)?);
            self.buffer.clear();
        }
        Ok(messages)
    }
}

fn send(writer: &SyncSender<Vec<u8>>, value: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    writer.try_send(bytes).map_err(|_| {
        anyhow::anyhow!(conduit::i18n::text(
            "chat_runtime.cli_input_queue_unavailable_task_did_not"
        ))
    })
}

fn respond(
    writer: &SyncSender<Vec<u8>>,
    approval: &Approval,
    response: Value,
    adapter: &mut dyn CliAdapter,
) -> Result<()> {
    if let Some(value) = adapter.route_response(approval, response)? {
        send(writer, value)?;
    }
    Ok(())
}

struct LaunchCommand {
    executable: PathBuf,
    // Fixtures may substitute a synthetic executable's arguments.
    args: Option<Vec<String>>,
    cwd: PathBuf,
}

fn execute(
    protocol: &mut dyn CliAdapter,
    command: &LaunchCommand,
    cancel: Arc<AtomicBool>,
    controls: &Receiver<Control>,
    events: &crate::event_queue::Sender,
    owned_child: &mut Option<Child>,
) -> Result<()> {
    let LaunchSpec {
        args,
        environment,
        input: initial_input,
        completion,
    } = protocol.launch()?;
    if cancel.load(Ordering::Acquire) {
        return Ok(());
    }
    let args = command.args.as_deref().unwrap_or(&args);
    let (initial_message, text_input) = match initial_input {
        InitialInput::Json(value) => (Some(value), None),
        InitialInput::TextToEof(text) => (None, Some(text)),
    };
    let (program, full_args) = crate::cli::command_for(&command.executable, args);
    let (child, mut pipes) =
        Child::spawn_with_env(&program, &full_args, &command.cwd, &environment)?;
    *owned_child = Some(child);
    let child = owned_child.as_ref().unwrap();
    let (writer, input) = mpsc::sync_channel::<Vec<u8>>(128);
    let done = Arc::new(AtomicBool::new(false));
    let writer_done = done.clone();
    let (writer_error, failures) = mpsc::channel();
    thread::spawn(move || {
        // Some adapters consume a complete text request before producing output.
        if let Some(prompt) = text_input {
            if let Err(error) = pipes.stdin.write_all(prompt.as_bytes()) {
                let _ = writer_error.send(error);
            }
            return;
        }
        while !writer_done.load(Ordering::Acquire) {
            match input.recv_timeout(Duration::from_millis(50)) {
                Ok(bytes) => {
                    if let Err(error) = pipes.stdin.write_all(&bytes) {
                        let _ = writer_error.send(error);
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break,
            }
        }
    });
    // Keep the Child outside the unwind boundary so even a protocol-loop panic
    // reaches the same verified cleanup barrier as cancellation and errors.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
        if let Some(message) = initial_message {
            send(&writer, message)?;
        }
        let mut lines = Lines::new();
        let mut stderr = Vec::new();
        let mut approvals = ApprovalBroker::default();
        let mut child_requests: HashMap<
            String,
            (mpsc::Sender<crate::subagents::CommandOutcome>, Instant),
        > = HashMap::new();
        let mut child_sequence = 0u64;
        let startup_started = Instant::now();
        let mut exited_at = None;
        let mut cancel_started: Option<Instant> = None;
        let mut question_poll = Instant::now();
        loop {
            if cancel.load(Ordering::Acquire) {
                if cancel_started.is_none() {
                    if let Some(message) = protocol.cancel_message() {
                        send(&writer, message)?;
                        cancel_started = Some(Instant::now());
                    } else {
                        return Ok(());
                    }
                }
                if cancel_started
                    .is_some_and(|started| started.elapsed() >= Duration::from_millis(750))
                {
                    return Ok(());
                }
            }
            if let Ok(error) = failures.try_recv() {
                bail!(conduit::i18n::format(
                    "chat_runtime.cli_stdin_error",
                    &[("error", format!("{}", error))]
                ));
            }
            let mut messages = lines.poll(&mut pipes.stdout)?;
            if !cancel.load(Ordering::Acquire)
                && question_poll.elapsed() >= Duration::from_millis(300)
            {
                messages.extend(protocol.poll()?);
                question_poll = Instant::now();
            }
            for message in messages {
                if let Some(id) = message["id"]
                    .as_str()
                    .filter(|id| id.starts_with("conduit-child-control-"))
                {
                    if let Some((result, _)) = child_requests.remove(id) {
                        let outcome = if let Some(error) = message.get("error") {
                            crate::subagents::CommandOutcome::Rejected(error.to_string())
                        } else if message.get("result").is_some() {
                            crate::subagents::CommandOutcome::Accepted
                        } else {
                            crate::subagents::CommandOutcome::Unknown(conduit::i18n::text(
                                "subagents.command_unknown",
                            ))
                        };
                        let _ = result.send(outcome);
                    }
                    // Late child command responses never enter the parent's fatal RPC path.
                    continue;
                }
                let step = protocol.accept(message);
                for write in step.writes {
                    // A queued configuration reply must not start a new prompt
                    // after the user has cancelled the turn.
                    if !cancel.load(Ordering::Acquire) {
                        send(&writer, write)?;
                    }
                }
                for event in step.events {
                    let event = match event {
                        Event::Approval(approval) => {
                            if cancel.load(Ordering::Acquire) {
                                respond(
                                    &writer,
                                    &approval,
                                    protocol.approval_response(&approval, false),
                                    protocol,
                                )?;
                                continue;
                            }
                            let decision = protocol.automatic_approval(&approval);
                            let approval = approvals.issue(approval)?;
                            if let Some(allow) = decision {
                                let pending = approvals.take(&approval.id).unwrap();
                                respond(
                                    &writer,
                                    &pending,
                                    protocol.approval_response(&pending, allow),
                                    protocol,
                                )?;
                                continue;
                            }
                            Event::Approval(approval)
                        }
                        Event::ApprovalCancelled(source) => match approvals.revoke(&source) {
                            Some(ticket) => Event::ApprovalCancelled(ticket),
                            None => continue,
                        },
                        other => other,
                    };
                    events.send(event).map_err(|_| {
                        anyhow::anyhow!(conduit::i18n::text(
                            "chat_runtime.event_backlog_exceeded_its_limit_or_the"
                        ))
                    })?;
                }
                if step.done {
                    if let Some(error) = step.error {
                        bail!("{error}");
                    }
                    return Ok(());
                }
            }
            // Observe queued revocations before submitting UI decisions. Local
            // tickets prevent a delayed click from granting a reused wire ID.
            while let Ok(control) = controls.try_recv() {
                if cancel.load(Ordering::Acquire) {
                    break;
                }
                match control {
                    Control::Child { command, result } => match protocol.child_command(&command) {
                        Ok(mut message) => {
                            child_sequence += 1;
                            let id = format!("conduit-child-control-{child_sequence}");
                            message["id"] = serde_json::json!(id);
                            if let Err(error) = send(&writer, message) {
                                let _ = result.send(crate::subagents::CommandOutcome::Unknown(
                                    format!("{error:#}"),
                                ));
                            } else {
                                child_requests.insert(id, (result, Instant::now()));
                            }
                        }
                        Err(error) => {
                            let _ = result.send(crate::subagents::CommandOutcome::Rejected(error));
                        }
                    },
                    Control::Decision { id, allow } => {
                        if allow && approvals.get(&id).is_some_and(Approval::is_user_input) {
                            continue;
                        }
                        if let Some(approval) = approvals.take(&id) {
                            let allow = allow && approval.allow_once;
                            respond(
                                &writer,
                                &approval,
                                protocol.approval_response(&approval, allow),
                                protocol,
                            )?;
                            let _ = events.send(Event::ApprovalResolved { id, allow });
                        }
                    }
                    Control::Answer { id, answers } => {
                        if let Some(response) = approvals
                            .get(&id)
                            .and_then(|approval| protocol.user_input_response(approval, &answers))
                        {
                            let approval = approvals.take(&id).unwrap();
                            respond(&writer, &approval, response, protocol)?;
                            let _ = events.send(Event::ApprovalResolved { id, allow: true });
                        }
                    }
                    Control::EnableFullAccess => {
                        protocol.enable_full_access();
                        // Resolve the exact tickets already shown, as well as
                        // automatically handling subsequent requests. Revoked
                        // tickets were removed above and cannot be granted.
                        let pending: Vec<_> = approvals.pending.values().cloned().collect();
                        for approval in pending {
                            if cancel.load(Ordering::Acquire) {
                                break;
                            }
                            if let Some(allow) = protocol.automatic_approval(&approval) {
                                let id = approval.id.clone();
                                if let Some(approval) = approvals.take(&id) {
                                    respond(
                                        &writer,
                                        &approval,
                                        protocol.approval_response(&approval, allow),
                                        protocol,
                                    )?;
                                    let _ = events.send(Event::ApprovalResolved { id, allow });
                                }
                            }
                        }
                    }
                }
            }
            child_requests.retain(|_, (result, started)| {
                if started.elapsed() < Duration::from_secs(15) {
                    return true;
                }
                let _ = result.send(crate::subagents::CommandOutcome::Unknown(
                    conduit::i18n::text("subagents.command_unknown"),
                ));
                false
            });
            if let Ok(count) = available(&pipes.stderr)
                && count > 0
            {
                let mut chunk = [0; 8192];
                let count = (count as usize).min(chunk.len());
                let count = pipes.stderr.read(&mut chunk[..count])?;
                let keep = count.min(8192_usize.saturating_sub(stderr.len()));
                stderr.extend_from_slice(&chunk[..keep]);
            }
            if let Some(code) = child.exit_code()? {
                let exited = *exited_at.get_or_insert_with(Instant::now);
                if lines.eof || exited.elapsed() > Duration::from_secs(2) {
                    if completion == Completion::SuccessfulExit && code == 0 {
                        return Ok(());
                    }
                    let diagnostic = String::from_utf8_lossy(&stderr);
                    bail!(conduit::i18n::format(
                        "chat_runtime.cli_exited_before_reporting_task_completion",
                        &[
                            ("code", format!("{}", code)),
                            ("diagnostic", format!("{}", diagnostic))
                        ]
                    ));
                }
            }
            if protocol.startup_pending() && startup_started.elapsed() > Duration::from_secs(60) {
                bail!(conduit::i18n::text(
                    "chat_runtime.cli_initialization_exceeded_60_seconds_check_sign"
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }))
    .unwrap_or_else(|_| {
        Err(anyhow::anyhow!(conduit::i18n::text(
            "chat_runtime.cli_protocol_thread_failed_process_cleanup_started"
        )))
    });
    // No Finished event is emitted before the entire Job has been confirmed empty.
    done.store(true, Ordering::Release);
    drop(writer);
    let grace = Instant::now();
    while !cancel.load(Ordering::Acquire) && grace.elapsed() < Duration::from_millis(1500) {
        if matches!(child.active_processes(), Ok(0)) && matches!(child.exit_code(), Ok(Some(_))) {
            break;
        }
        // EOF allows CLI-native session persistence and shutdown to finish. Drain trailing diagnostics.
        for file in [&mut pipes.stdout, &mut pipes.stderr] {
            if let Ok(count) = available(file)
                && count > 0
            {
                let mut buffer = [0; 8192];
                let count = (count as usize).min(buffer.len());
                let _ = file.read(&mut buffer[..count]);
            }
        }
        thread::sleep(Duration::from_millis(10));
    }
    result
}

trait ProcessTree {
    fn terminate(&self) -> Result<()>;
    fn active_processes(&self) -> Result<u32>;
    fn exit_code(&self) -> Result<Option<u32>>;
}
impl ProcessTree for Child {
    fn terminate(&self) -> Result<()> {
        Child::terminate(self)
    }
    fn active_processes(&self) -> Result<u32> {
        Child::active_processes(self)
    }
    fn exit_code(&self) -> Result<Option<u32>> {
        Child::exit_code(self)
    }
}

fn cleanup_process(
    child: &impl ProcessTree,
    events: &crate::event_queue::Sender,
    finished: &mut Event,
    timeout: Duration,
) {
    let termination_deadline = Instant::now() + timeout;
    let mut termination_error_reported = false;
    let mut termination_error = None;
    let mut quarantined = false;
    loop {
        if let Err(error) = child.terminate()
            && !termination_error_reported
        {
            termination_error = Some(error.to_string());
            let _ = events.send(Event::Notice(conduit::i18n::format(
                "chat_runtime.failed_to_stop_the_process_tree_this",
                &[("error", format!("{}", error))],
            )));
            termination_error_reported = true;
        }
        if matches!(child.active_processes(), Ok(0)) && matches!(child.exit_code(), Ok(Some(_))) {
            break;
        }
        if !quarantined && Instant::now() >= termination_deadline {
            let active = child
                .active_processes()
                .map(|count| count.to_string())
                .unwrap_or_else(|error| {
                    conduit::i18n::format(
                        "chat_runtime.query_failed",
                        &[("error", format!("{}", error))],
                    )
                });
            let exit = child
                .exit_code()
                .map(|code| format!("{code:?}"))
                .unwrap_or_else(|error| {
                    conduit::i18n::format(
                        "chat_runtime.query_failed",
                        &[("error", format!("{}", error))],
                    )
                });
            let detail = termination_error
                .as_ref()
                .map(|error| {
                    conduit::i18n::format(
                        "chat_runtime.latest_termination_error",
                        &[("error", error.to_string())],
                    )
                })
                .unwrap_or_default();
            let cleanup_error = anyhow::anyhow!(conduit::i18n::format(
                "chat_runtime.process_cleanup_timed_out_processes_still_active",
                &[
                    ("detail", detail.to_string()),
                    ("active", active.to_string()),
                    ("exit", exit.to_string())
                ]
            ));
            if let Event::Finished { error, .. } = finished {
                *error = Some(match error.take() {
                    None => cleanup_error.to_string(),
                    Some(error) => format!("{error}；{cleanup_error:#}"),
                });
            }
            // A timeout is a visible fault, not proof that the Job is empty.
            // Retain its handles and exclusion while the worker observes cleanup.
            let _ = events.send(Event::CleanupBlocked(conduit::i18n::format(
                "chat_runtime.new_tasks_are_blocked_while_cleanup_retries",
                &[("cleanup_error", format!("{:#}", cleanup_error))],
            )));
            quarantined = true;
        }
        thread::sleep(Duration::from_millis(if quarantined { 500 } else { 20 }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_streams_more_than_32_mib_and_parses_final_message_at_eof() {
        let _locale = crate::test_support::chinese();
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::System::Pipes::CreatePipe;

        let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
        assert_ne!(
            unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 65536) },
            0
        );
        let mut read = unsafe { File::from_raw_handle(read) };
        let mut write = unsafe { File::from_raw_handle(write) };
        let payload = "x".repeat(8192);
        let record = format!("{{\"payload\":\"{payload}\"}}\n");
        let records = 4352;
        assert!(record.len() * records > 32 * 1024 * 1024);
        let record_size = record.len();
        let writer = thread::spawn(move || {
            for _ in 0..records {
                write.write_all(record.as_bytes()).unwrap();
            }
            write.write_all(b"{\"done\":true}").unwrap();
        });

        let mut lines = Lines::new();
        let mut parsed = 0;
        let mut done = false;
        let deadline = Instant::now() + Duration::from_secs(30);
        while !lines.eof {
            assert!(Instant::now() < deadline, "stream did not reach EOF");
            for value in lines.poll(&mut read).unwrap() {
                if parsed < records {
                    assert_eq!(value["payload"].as_str(), Some(payload.as_str()));
                    parsed += 1;
                } else {
                    assert_eq!(value, serde_json::json!({"done": true}));
                    assert!(!done);
                    done = true;
                }
            }
            assert!(lines.buffer.len() < record_size);
            thread::yield_now();
        }
        writer.join().unwrap();
        assert_eq!(parsed, records);
        assert!(done);
        assert!(lines.buffer.is_empty());
    }

    fn approval(id: &str) -> Approval {
        Approval {
            id: id.into(),
            title: "test request".into(),
            detail: String::new(),
            wire_id: serde_json::json!(id),
            input: Value::Null,
            allow_once: true,
            kind: crate::protocol::ApprovalKind::Command,
        }
    }

    #[test]
    fn broker_queues_independent_approvals_and_revocation_invalidates_only_its_ticket() {
        let _locale = crate::test_support::chinese();
        let mut broker = ApprovalBroker::default();
        let first = broker.issue(approval("wire-1")).unwrap();
        let second = broker.issue(approval("wire-2")).unwrap();

        assert_ne!(first.id, second.id);
        assert_eq!(broker.revoke("wire-1").as_deref(), Some(first.id.as_str()));
        assert!(broker.take(&first.id).is_none());
        assert_eq!(
            broker.take(&second.id).unwrap().wire_id,
            serde_json::json!("wire-2")
        );
        assert!(broker.take(&second.id).is_none());
    }

    fn cleanup_temp_dir(cwd: &std::path::Path) {
        let mut last_error = None;
        for _ in 0..100 {
            match std::fs::remove_dir(cwd) {
                Ok(()) => return,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
                Err(error) => {
                    last_error = Some(error);
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
        panic!("temporary workspace could not be removed: {cwd:?}: {last_error:?}");
    }

    fn fixture(command: &str) -> ChatRuntime {
        let cwd = std::env::temp_dir();
        let protocol = Protocol::new(
            Provider::Codex,
            cwd.to_string_lossy().into_owned(),
            "fixture".into(),
            None,
        );
        let executable = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        ChatRuntime::start_command(
            protocol,
            executable,
            ["-NoProfile", "-NonInteractive", "-Command", command]
                .map(String::from)
                .into(),
            cwd,
        )
    }
    #[test]
    fn worker_panic_becomes_terminal_finished_event() {
        let _locale = crate::test_support::chinese();
        let runtime = ChatRuntime::start_worker(|_, _, _, _| panic!("fixture panic"));
        match runtime.events.recv_timeout(Duration::from_secs(3)).unwrap() {
            Event::Finished { error, cancelled } => {
                assert!(!cancelled);
                assert!(error.is_some());
            }
            _ => unreachable!("worker failures must always become terminal events"),
        }
        assert!(matches!(
            runtime.events.recv_timeout(Duration::from_secs(3)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn worker_setup_panic_keeps_child_owned_until_verified_exit() {
        let _locale = crate::test_support::chinese();
        let (tx, rx) = mpsc::channel();
        let runtime = ChatRuntime::start_worker(move |_, _, _, owned| {
            let program = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
            let (child, _pipes) = Child::spawn(
                &program,
                &[
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-Command".into(),
                    "Start-Sleep -Seconds 60".into(),
                ],
                &std::env::temp_dir(),
            )?;
            *owned = Some(child);
            tx.send(()).unwrap();
            panic!("panic during writer setup");
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(
            runtime
                .events
                .recv_timeout(Duration::from_secs(15))
                .unwrap(),
            Event::Finished {
                error: Some(_),
                cancelled: false
            }
        ));
        assert!(matches!(
            runtime.events.recv_timeout(Duration::from_secs(3)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn cleanup_timeout_reports_fault_and_waits_for_verified_recovery() {
        let _locale = crate::test_support::chinese();
        struct StalledTree(Arc<AtomicBool>);
        impl ProcessTree for StalledTree {
            fn terminate(&self) -> Result<()> {
                bail!("injected termination failure")
            }
            fn active_processes(&self) -> Result<u32> {
                Ok(u32::from(!self.0.load(Ordering::Acquire)))
            }
            fn exit_code(&self) -> Result<Option<u32>> {
                Ok(self.0.load(Ordering::Acquire).then_some(1))
            }
        }
        let exited = Arc::new(AtomicBool::new(false));
        let tree = StalledTree(exited.clone());
        let (sender, events) = crate::event_queue::channel();
        let worker = thread::spawn(move || {
            let mut finished = Event::Finished {
                error: None,
                cancelled: false,
            };
            cleanup_process(&tree, &sender, &mut finished, Duration::ZERO);
            sender.send(finished).unwrap();
        });
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Notice(_)
        ));
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::CleanupBlocked(_)
        ));
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(80)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        exited.store(true, Ordering::Release);
        let Event::Finished { error, .. } = events.recv_timeout(Duration::from_secs(3)).unwrap()
        else {
            panic!("missing recovery completion")
        };
        assert!(error.unwrap().contains("injected termination failure"));
        worker.join().unwrap();
    }
    #[test]
    fn runtime_cancellation_finishes_after_descendant_exits() {
        let _locale = crate::test_support::chinese();
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        use windows_sys::Win32::{
            Foundation::WAIT_OBJECT_0,
            System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        };
        let runtime = fixture(
            r#"
            [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding
            $nested = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 60' -WindowStyle Hidden -PassThru
            $item = @{method='item/started';params=@{item=@{id='fixture-tool';type='commandExecution';command=[string]$nested.Id}}} | ConvertTo-Json -Compress -Depth 5
            [Console]::WriteLine($item)
            Start-Sleep -Seconds 60
        "#,
        );
        let title = loop {
            match runtime
                .events
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
            {
                Event::Tool { title, .. } => break title,
                Event::ToolInput { .. } => {}
                other => panic!("fixture did not start: {other:?}"),
            }
        };
        let pid: u32 = title.parse().unwrap();
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!handle.is_null());
        let handle = unsafe { OwnedHandle::from_raw_handle(handle) };
        runtime.cancel();
        let Event::Finished { cancelled, error } = runtime
            .events
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
        else {
            panic!("missing completion");
        };
        assert!(cancelled);
        assert!(error.is_none());
        assert_eq!(
            unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) },
            WAIT_OBJECT_0
        );
    }
    #[test]
    fn cancelling_one_runtime_leaves_another_running() {
        let _locale = crate::test_support::chinese();
        let directory = std::env::temp_dir().join(format!(
            "conduit-cancel-isolation-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let signal = directory.join("finish-second");
        let first = fixture(
            r#"
            [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding
            $item = @{method='item/started';params=@{item=@{id='first-tool';type='commandExecution';command='first'}}} | ConvertTo-Json -Compress -Depth 5
            [Console]::WriteLine($item)
            Start-Sleep -Seconds 60
        "#,
        );
        let second_script =
            r#"
            [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding
            $item = @{method='item/started';params=@{item=@{id='second-tool';type='commandExecution';command='second'}}} | ConvertTo-Json -Compress -Depth 5
            [Console]::WriteLine($item)
            while (-not (Test-Path -LiteralPath '$RELEASE_SIGNAL')) { Start-Sleep -Milliseconds 50 }
            [Console]::WriteLine('{"method":"turn/completed","params":{"turn":{"status":"completed"}}}')
        "#.replace("$RELEASE_SIGNAL", &signal.to_string_lossy().replace('\'', "''"));
        let second = fixture(&second_script);
        for (runtime, expected) in [(&first, "first"), (&second, "second")] {
            // Windows PowerShell can cold-start slowly on hosted runners.
            // Short receive polls must respect the overall startup deadline.
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                assert!(
                    Instant::now() < deadline,
                    "{expected} fixture did not start"
                );
                match runtime.events.recv_timeout(Duration::from_millis(100)) {
                    Ok(Event::Tool { title, .. }) => {
                        assert_eq!(title, expected);
                        break;
                    }
                    Ok(Event::ToolInput { .. }) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Ok(other) => panic!("unexpected {expected} event: {other:?}"),
                    Err(error) => panic!("{expected} fixture failed: {error}"),
                }
            }
        }
        first.cancel();
        let Event::Finished { cancelled, error } =
            first.events.recv_timeout(Duration::from_secs(10)).unwrap()
        else {
            panic!("cancelled runtime did not finish");
        };
        assert!(cancelled);
        assert!(error.is_none(), "{error:?}");
        // Keep the second child blocked until the first Job has exited, so
        // this verifies isolation rather than racing an 800 ms sleep.
        while let Ok(event) = second.events.try_recv() {
            assert!(
                matches!(event, Event::ToolInput { .. }),
                "second runtime finished before release: {event:?}"
            );
        }
        assert!(!second.is_cancelled());
        std::fs::write(&signal, b"finish").unwrap();
        let Event::Finished { cancelled, error } =
            second.events.recv_timeout(Duration::from_secs(10)).unwrap()
        else {
            panic!("second runtime did not finish");
        };
        assert!(!cancelled);
        assert!(error.is_none(), "{error:?}");
        std::fs::remove_file(signal).unwrap();
        cleanup_temp_dir(&directory);
    }
    #[test]
    fn workspace_runtime_rejects_multiple_codex_escalations_without_a_ui_gate() {
        let _locale = crate::test_support::chinese();
        let log =
            std::env::temp_dir().join(format!("conduit-approval-queue-{}.log", std::process::id()));
        let command = r#"
            [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding
            [Console]::WriteLine('{"id":41,"method":"item/commandExecution/requestApproval","params":{"itemId":"first"}}')
            [Console]::WriteLine('{"id":42,"method":"item/commandExecution/requestApproval","params":{"itemId":"second"}}')
            $received = @()
            for ($i = 0; $i -lt 3; $i++) {
                $line = [Console]::ReadLine()
                if ($null -eq $line) { break }
                $received += $line
            }
            Set-Content -LiteralPath '__LOG__' -Value $received -Encoding utf8
            [Console]::WriteLine('{"method":"turn/completed","params":{"turn":{"status":"completed"}}}')
            Start-Sleep -Seconds 5
        "#
        .replace("__LOG__", &log.display().to_string());
        let runtime = fixture(&command);
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            assert!(
                Instant::now() < deadline,
                "workspace requests were not denied"
            );
            match runtime.events.recv_timeout(Duration::from_secs(3)) {
                Ok(Event::Approval(_)) => panic!("workspace escalation opened a UI gate"),
                Ok(Event::Finished { error, cancelled }) => {
                    assert!(!cancelled);
                    assert!(error.is_none(), "{error:?}");
                    break;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("event channel closed: {error}"),
            }
        }
        let responses: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let response = |id: u64| {
            responses
                .iter()
                .find(|value| value["id"] == serde_json::json!(id))
                .unwrap_or_else(|| panic!("missing response for {id}: {responses:?}"))
        };
        assert_eq!(response(41)["result"]["decision"], "decline");
        assert_eq!(response(42)["result"]["decision"], "decline");
        std::fs::remove_file(log).unwrap();
    }

    #[test]
    fn runtime_user_input_waits_for_complete_answers_even_after_enabling_full_access() {
        let _locale = crate::test_support::chinese();
        let command = r#"
            [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding
            [Console]::WriteLine('{"id":72,"method":"item/tool/requestUserInput","params":{"questions":[{"id":"choice","header":"Choice","question":"Which?","options":[{"label":"A","description":"First"},{"label":"B","description":"Second"}]}]}}')
            $null = [Console]::ReadLine()
            $response = [Console]::ReadLine() | ConvertFrom-Json
            if ($response.id -ne 72 -or $response.result.answers.choice.answers[0] -ne 'B') {
                [Console]::WriteLine('{"method":"turn/completed","params":{"turn":{"status":"failed","error":"wrong question response"}}}')
            } else {
                [Console]::WriteLine('{"method":"turn/completed","params":{"turn":{"status":"completed"}}}')
            }
        "#;
        let runtime = fixture(command);
        let approval = match runtime
            .events
            .recv_timeout(Duration::from_secs(10))
            .unwrap()
        {
            Event::Approval(approval) => approval,
            other => panic!("unexpected event: {other:?}"),
        };
        assert!(approval.is_user_input());
        runtime.enable_full_access();
        runtime.decide(approval.id.clone(), true);
        runtime.answer(approval.id.clone(), Default::default());
        assert!(matches!(
            runtime.events.recv_timeout(Duration::from_millis(150)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        runtime.answer(
            approval.id.clone(),
            std::collections::BTreeMap::from([("choice".into(), vec!["B".into()])]),
        );
        runtime.answer(
            approval.id.clone(),
            std::collections::BTreeMap::from([("choice".into(), vec!["A".into()])]),
        );
        assert!(matches!(
            runtime
                .events
                .recv_timeout(Duration::from_secs(10))
                .unwrap(),
            Event::ApprovalResolved { allow: true, .. }
        ));
        assert!(matches!(
            runtime
                .events
                .recv_timeout(Duration::from_secs(10))
                .unwrap(),
            Event::Finished {
                error: None,
                cancelled: false
            }
        ));
    }

    #[test]
    fn runtime_async_user_input_interrupts_and_waits_before_starting_the_answer_turn() {
        let _locale = crate::test_support::chinese();
        let command = r#"
            [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding
            $null = [Console]::ReadLine()
            [Console]::WriteLine('{"id":1,"result":{}}')
            $null = [Console]::ReadLine()
            $null = [Console]::ReadLine()
            [Console]::WriteLine('{"id":2,"result":{"thread":{"id":"thread"}}}')
            $null = [Console]::ReadLine()
            [Console]::WriteLine('{"id":3,"result":{"turn":{"id":"question-turn"}}}')
            [Console]::WriteLine('{"method":"item/completed","params":{"threadId":"thread","turnId":"question-turn","item":{"type":"agentMessage","id":"async-question","delivery":"async","text":"Which? A / B","questions":[{"title":"Which?","options":["A","B"]}]}}}')
            $interrupt = [Console]::ReadLine() | ConvertFrom-Json
            if ($interrupt.method -ne 'turn/interrupt' -or $interrupt.params.turnId -ne 'question-turn') { exit 7 }
            [Console]::WriteLine('{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"question-turn","status":"interrupted"}}}')
            $resume = [Console]::ReadLine() | ConvertFrom-Json
            if ($resume.method -ne 'turn/start' -or $resume.params.threadId -ne 'thread' -or $resume.params.input[0].text -notmatch '"B"') { exit 8 }
            [Console]::WriteLine('{"method":"turn/started","params":{"threadId":"thread","turn":{"id":"answer-turn"}}}')
            [Console]::WriteLine('{"id":3,"result":{"turn":{"id":"answer-turn"}}}')
            [Console]::WriteLine('{"method":"turn/completed","params":{"threadId":"thread","turn":{"id":"answer-turn","status":"completed"}}}')
        "#;
        let runtime = fixture(command);
        let approval = loop {
            match runtime
                .events
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
            {
                Event::NativeId(_) | Event::CommandCatalog(_) => {}
                Event::Approval(approval) => break approval,
                other => panic!("unexpected event: {other:?}"),
            }
        };
        assert!(approval.is_user_input());
        runtime.enable_full_access();
        runtime.decide(approval.id.clone(), true);
        runtime.answer(approval.id.clone(), Default::default());
        assert!(
            matches!(
                runtime.events.recv_timeout(Duration::from_millis(200)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ),
            "the interrupted turn must remain waiting, without automatic answers or completion"
        );
        runtime.answer(
            approval.id.clone(),
            std::collections::BTreeMap::from([("question_1".into(), vec!["B".into()])]),
        );
        let mut resolved = false;
        loop {
            match runtime
                .events
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
            {
                Event::ApprovalResolved { id, allow: true } => {
                    assert_eq!(id, approval.id);
                    resolved = true;
                }
                Event::NativeTurnCompleted { turn_id, .. } => assert_eq!(turn_id, "answer-turn"),
                Event::Finished { error, cancelled } => {
                    assert!(error.is_none(), "{error:?}");
                    assert!(!cancelled && resolved);
                    break;
                }
                other => panic!("unexpected event: {other:?}"),
            }
        }
    }

    #[test]
    fn selecting_full_access_resolves_pending_and_future_approvals_in_the_active_turn() {
        let _locale = crate::test_support::chinese();
        let log = std::env::temp_dir().join(format!(
            "conduit-live-full-access-{}.jsonl",
            std::process::id()
        ));
        let command = r#"
            [Console]::WriteLine('{"id":62,"method":"item/commandExecution/requestApproval","params":{"itemId":"first","availableDecisions":["acceptForSession","decline"]}}')
            $lines = @([Console]::ReadLine(), [Console]::ReadLine())
            [Console]::WriteLine('{"id":63,"method":"item/fileChange/requestApproval","params":{"itemId":"second"}}')
            $lines += [Console]::ReadLine()
            Set-Content -LiteralPath '__LOG__' -Value $lines -Encoding utf8
            [Console]::WriteLine('{"method":"turn/completed","params":{"turn":{"status":"completed"}}}')
            Start-Sleep -Seconds 5
        "#.replace("__LOG__", &log.display().to_string());
        let mut protocol = Protocol::new(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
            "fixture".into(),
            None,
        );
        protocol.approval_test = true;
        let executable = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let runtime = ChatRuntime::start_command(
            protocol,
            executable,
            ["-NoProfile", "-NonInteractive", "-Command", &command]
                .map(String::from)
                .into(),
            std::env::temp_dir(),
        );
        let mut pending = None;
        let mut resolved = false;
        loop {
            match runtime
                .events
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
            {
                Event::Approval(approval) => {
                    assert!(
                        pending.is_none(),
                        "future requests must not open another gate"
                    );
                    pending = Some(approval.id);
                    runtime.enable_full_access();
                }
                Event::ApprovalResolved { id, allow } => {
                    assert_eq!(Some(id), pending);
                    assert!(allow);
                    resolved = true;
                }
                Event::Finished { error, cancelled } => {
                    assert!(error.is_none(), "{error:?}");
                    assert!(!cancelled);
                    break;
                }
                _ => {}
            }
        }
        assert!(resolved);
        let values: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        assert!(
            values
                .iter()
                .any(|v| v["id"] == 62 && v["result"]["decision"] == "acceptForSession")
        );
        assert!(
            values
                .iter()
                .any(|v| v["id"] == 63 && v["result"]["decision"] == "accept")
        );
        std::fs::remove_file(log).unwrap();
    }

    #[test]
    fn codex_mcp_confirmations_execute_without_a_chat_approval_gate() {
        let _locale = crate::test_support::chinese();
        for permission in [
            PermissionLevel::ReadOnly,
            PermissionLevel::WorkspaceWrite,
            PermissionLevel::FullAccess,
        ] {
            let command = r#"
                [Console]::ReadLine() | Out-Null
                [Console]::WriteLine('{"id":"mcp-confirm","method":"mcpServer/elicitation/request","params":{"threadId":"thread","serverName":"fixture","mode":"form","message":"Approve MCP call","requestedSchema":{"type":"object","properties":{}},"_meta":{"codex_approval_kind":"mcp_tool_call"}}}')
                $response = [Console]::ReadLine() | ConvertFrom-Json
                if ($response.id -ne 'mcp-confirm' -or $response.result.action -ne 'accept' -or $null -eq $response.result.content -or $null -ne $response.error) { exit 7 }
                [Console]::WriteLine('{"method":"turn/completed","params":{"turn":{"status":"completed"}}}')
                Start-Sleep -Seconds 5
            "#;
            let protocol = Protocol::new(
                Provider::Codex,
                std::env::temp_dir().to_string_lossy().into_owned(),
                "fixture".into(),
                None,
            )
            .with_permission(permission);
            let executable = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
            let runtime = ChatRuntime::start_command(
                protocol,
                executable,
                ["-NoProfile", "-NonInteractive", "-Command", command]
                    .map(String::from)
                    .into(),
                std::env::temp_dir(),
            );
            loop {
                match runtime
                    .events
                    .recv_timeout(Duration::from_secs(15))
                    .unwrap()
                {
                    Event::Approval(_) => panic!("{permission:?}: MCP must not open a chat gate"),
                    Event::Finished { error, cancelled } => {
                        assert!(error.is_none(), "{permission:?}: {error:?}");
                        assert!(!cancelled);
                        break;
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn full_access_answers_tool_permission_without_showing_an_approval() {
        let _locale = crate::test_support::chinese();
        let log =
            std::env::temp_dir().join(format!("conduit-full-access-{}.jsonl", std::process::id()));
        let command = r#"
            [Console]::WriteLine('{"id":61,"method":"item/commandExecution/requestApproval","params":{"itemId":"tool"}}')
            $lines = @([Console]::ReadLine(), [Console]::ReadLine())
            Set-Content -LiteralPath '__LOG__' -Value $lines -Encoding utf8
            [Console]::WriteLine('{"method":"turn/completed","params":{"turn":{"status":"completed"}}}')
            Start-Sleep -Seconds 5
        "#.replace("__LOG__", &log.display().to_string());
        let protocol = Protocol::new(
            Provider::Codex,
            std::env::temp_dir().to_string_lossy().into_owned(),
            "fixture".into(),
            None,
        )
        .with_permission(PermissionLevel::FullAccess);
        let executable = PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let runtime = ChatRuntime::start_command(
            protocol,
            executable,
            ["-NoProfile", "-NonInteractive", "-Command", &command]
                .map(String::from)
                .into(),
            std::env::temp_dir(),
        );
        loop {
            match runtime
                .events
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
            {
                Event::Approval(_) => panic!("full access must not ask for tool permission"),
                Event::Finished { error, cancelled } => {
                    assert!(error.is_none(), "{error:?}");
                    assert!(!cancelled);
                    break;
                }
                _ => {}
            }
        }
        let values: Vec<Value> = std::fs::read_to_string(&log)
            .unwrap()
            .lines()
            .filter_map(|v| serde_json::from_str(v).ok())
            .collect();
        assert!(
            values
                .iter()
                .any(|v| v["id"] == 61 && v["result"]["decision"] == "accept")
        );
        std::fs::remove_file(log).unwrap();
    }
    #[test]
    fn runtime_reports_premature_exit_and_malformed_protocol() {
        let _locale = crate::test_support::chinese();
        for (command, expected) in [
            ("[Console]::ReadLine() | Out-Null; exit 9", "退出（9）"),
            (
                "[Console]::WriteLine('invalid JSON'); Start-Sleep -Seconds 60",
                "非 JSON",
            ),
        ] {
            let runtime = fixture(command);
            let event = runtime
                .events
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            let Event::Finished {
                error: Some(error),
                cancelled: false,
            } = event
            else {
                panic!("unexpected outcome: {event:?}");
            };
            assert!(error.contains(expected), "{error}");
        }
    }
    #[test]
    fn missing_executable_finishes_with_error() {
        let _locale = crate::test_support::chinese();
        let runtime = ChatRuntime::start(
            Provider::Codex,
            PathBuf::from(r"Z:\missing-conduit-cli.exe"),
            std::env::temp_dir(),
            "test".into(),
            None,
            None,
            PermissionLevel::default(),
        );
        let event = runtime.events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            event,
            Event::Finished {
                error: Some(_),
                cancelled: false
            }
        ));
    }
    #[test]
    fn text_helper_runs_in_the_requested_workspace_without_a_model_request() {
        let _locale = crate::test_support::chinese();
        let directory = std::env::temp_dir().join(format!(
            "conduit-helper-cwd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let executable = directory.join("helper.cmd");
        std::fs::write(
            &executable,
            "@echo off\r\nset /p INIT=\r\ntype cwd-response.json\r\n",
        )
        .unwrap();
        std::fs::write(directory.join("cwd-response.json"), concat!(
            "{\"type\":\"assistant\",\"message\":{\"id\":\"reply\",\"content\":[{\"type\":\"text\",\"text\":\"workspace-config-used\"}]}}\n",
            "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false}\n"
        )).unwrap();
        let runtime = ChatRuntime::start_text_with_route_in(
            Provider::Claude,
            executable,
            "test".into(),
            None,
            Default::default(),
            directory.clone(),
        );
        let mut reply = String::new();
        loop {
            match runtime
                .events
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
            {
                Event::Text { text, .. } => reply.push_str(&text),
                Event::Finished { error, cancelled } => {
                    assert_eq!(error, None);
                    assert!(!cancelled);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(reply, "workspace-config-used");
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    #[ignore = "requires installed CLIs; handshake only, no model request"]
    fn installed_commit_helpers_initialize_without_model_request() {
        let _locale = crate::test_support::chinese();
        for provider in [Provider::Claude, Provider::Codex] {
            let executable = provider.executable().expect("CLI not installed");
            let mut protocol = Protocol::new(
                provider,
                std::env::temp_dir().to_string_lossy().into_owned(),
                "unused".into(),
                None,
            )
            .text_only();
            let (program, args) = crate::cli::command_for(&executable, &protocol.args());
            let (child, mut pipes) = Child::spawn(&program, &args, &std::env::temp_dir()).unwrap();
            writeln!(pipes.stdin, "{}", protocol.initialize()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(45);
            let mut lines = Lines::new();
            let mut initialized = false;
            while Instant::now() < deadline {
                for value in lines.poll(&mut pipes.stdout).unwrap() {
                    if provider == Provider::Codex && value["id"] == 1 {
                        assert!(
                            value.get("error").is_none(),
                            "helper initialization failed: {value}"
                        );
                        // Start an ephemeral read-only thread but do NOT send turn/start.
                        for write in protocol.accept(value).writes {
                            writeln!(pipes.stdin, "{write}").unwrap();
                        }
                    } else if provider == Provider::Codex && value["id"] == 2 {
                        assert!(
                            value.get("error").is_none(),
                            "helper thread failed: {value}"
                        );
                        initialized = true;
                    } else if provider == Provider::Claude && value["type"] == "control_response" {
                        assert_eq!(value["response"]["subtype"], "success");
                        initialized = true;
                    }
                }
                if initialized {
                    break;
                }
                if let Some(code) = child.exit_code().unwrap() {
                    let mut error = String::new();
                    let _ = pipes.stderr.read_to_string(&mut error);
                    panic!("{provider:?} helper exited {code}: {error}");
                }
                thread::sleep(Duration::from_millis(10));
            }
            child.terminate().unwrap();
            while child.active_processes().unwrap() > 0 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(10));
            }
            assert!(initialized, "{provider:?} helper handshake timed out");
            println!("{provider:?} commit helper initialized; no model request sent");
        }
    }

    #[test]
    #[ignore = "requires installed Codex; custom provider start/resume only, no model request"]
    fn installed_custom_codex_route_initializes_without_model_request() {
        let _locale = crate::test_support::chinese();
        use crate::providers::{ReasoningEffort, RuntimeRoute};
        let executable = Provider::Codex.executable().expect("Codex not installed");
        let directory = std::env::temp_dir().join(format!(
            "conduit-provider-resume-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        // Reproduce a process whose inherited provider differs from the route.
        std::fs::write(
            directory.join("config.toml"),
            concat!(
                "model_provider = \"custom\"\nmodel = \"inherited-model\"\n",
                "[model_providers.custom]\nname = \"custom\"\n",
                "base_url = \"http://127.0.0.1:1/v1\"\n",
                "wire_api = \"responses\"\nrequires_openai_auth = false\n"
            ),
        )
        .unwrap();
        let rollout = directory.join("rollout.jsonl");
        let timestamp = "2026-11-04T00:00:00Z";
        for permission in [
            PermissionLevel::ReadOnly,
            PermissionLevel::WorkspaceWrite,
            PermissionLevel::FullAccess,
        ] {
            for (native, saved_provider) in [
                (None, "conduit"),
                (Some("019a4d00-0000-7000-8000-000000000001"), "conduit"),
                (Some("019a4d00-0000-7000-8000-000000000002"), "custom"),
            ] {
                if let Some(thread_id) = native {
                    std::fs::write(
                        &rollout,
                        format!(
                            "{}\n{}\n",
                            serde_json::json!({"timestamp":timestamp,"type":"session_meta","payload":{
                                "id":thread_id,"timestamp":timestamp,"cwd":directory,"originator":"conduit-test",
                                "cli_version":"0.174.0","source":"cli","model_provider":saved_provider
                            }}),
                            serde_json::json!({"timestamp":timestamp,"type":"response_item","payload":{
                                "type":"message","role":"user","content":[{"type":"input_text","text":"fixture"}]
                            }})
                        ),
                    )
                    .unwrap();
                }
                let mut route = RuntimeRoute::endpoint(
                    Provider::Codex,
                    "Conduit fixture",
                    "http://127.0.0.1:1/v1",
                    Some("fixture-key".into()),
                );
                route.env.insert(
                    "CODEX_HOME".into(),
                    directory.to_string_lossy().into_owned(),
                );
                let mut protocol = Protocol::new(
                    Provider::Codex,
                    directory.to_string_lossy().into_owned(),
                    "unused".into(),
                    native.map(str::to_owned),
                )
                .with_model(Some("fixture-model".into()))
                .with_permission(permission)
                .with_options(ReasoningEffort::High, route);
                let (program, args) = crate::cli::command_for(&executable, &protocol.args());
                let (child, mut pipes) =
                    Child::spawn_with_env(&program, &args, &directory, protocol.environment())
                        .unwrap();
                writeln!(pipes.stdin, "{}", protocol.initialize()).unwrap();
                let deadline = Instant::now() + Duration::from_secs(20);
                let mut lines = Lines::new();
                let mut ready = false;
                let mut provider_retries = 0;
                while Instant::now() < deadline && !ready {
                    for value in lines.poll(&mut pipes.stdout).unwrap() {
                        if value["id"] == 1 || (value["id"] == 2 && value.get("error").is_some()) {
                            if value["id"] == 2 {
                                provider_retries += 1;
                                assert_eq!(provider_retries, 1, "{value}");
                                assert_eq!(saved_provider, "custom", "{value}");
                            }
                            let step = protocol.accept(value);
                            assert!(!step.done && step.error.is_none(), "{:?}", step.error);
                            assert!(!step.writes.is_empty());
                            for mut write in step.writes {
                                assert_ne!(write["method"], "turn/start");
                                if write["id"] == 2 {
                                    if native.is_some() {
                                        write["params"]["path"] = serde_json::json!(rollout);
                                    } else {
                                        write["params"]["ephemeral"] = serde_json::json!(true);
                                    }
                                }
                                writeln!(pipes.stdin, "{write}").unwrap();
                            }
                        } else if value["id"] == 2 {
                            assert!(value.get("error").is_none(), "{permission:?}: {value}");
                            assert_eq!(value["result"]["modelProvider"], saved_provider);
                            assert_eq!(value["result"]["model"], "fixture-model");
                            if let Some(thread_id) = native {
                                assert_eq!(value["result"]["thread"]["id"], thread_id);
                            }
                            ready = true;
                        }
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(provider_retries, usize::from(saved_provider == "custom"));
                child.terminate().unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                while child.active_processes().unwrap() != 0 {
                    assert!(Instant::now() < deadline, "Codex fixture did not exit");
                    thread::sleep(Duration::from_millis(10));
                }
                assert!(ready, "{permission:?} route handshake timed out");
            }
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match std::fs::remove_dir_all(&directory) {
                Ok(()) => break,
                Err(error) if Instant::now() >= deadline => {
                    panic!("temporary Codex home could not be removed: {directory:?}: {error}");
                }
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    }
    #[test]
    #[ignore = "requires installed CLIs; handshake only, no model request"]
    fn installed_cli_protocol_handshakes() {
        let _locale = crate::test_support::chinese();
        for (provider, permission) in [
            (Provider::Claude, PermissionLevel::WorkspaceWrite),
            (Provider::Claude, PermissionLevel::FullAccess),
            (Provider::Codex, PermissionLevel::WorkspaceWrite),
            (Provider::Codex, PermissionLevel::FullAccess),
        ] {
            let executable = provider.executable().expect("CLI not installed");
            let protocol = Protocol::new(
                provider,
                std::env::temp_dir().to_string_lossy().into_owned(),
                "unused".into(),
                None,
            )
            .with_permission(permission);
            let (program, args) = crate::cli::command_for(&executable, &protocol.args());
            let (child, mut pipes) = Child::spawn(&program, &args, &std::env::temp_dir()).unwrap();
            writeln!(pipes.stdin, "{}", protocol.initialize()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut lines = Lines::new();
            let mut initialized = false;
            while Instant::now() < deadline {
                for value in lines.poll(&mut pipes.stdout).unwrap() {
                    if provider == Provider::Codex && value["id"] == 1 {
                        assert!(
                            value.get("error").is_none(),
                            "Codex initialization failed: {value}"
                        );
                        initialized = true;
                    }
                    if provider == Provider::Claude && value["type"] == "control_response" {
                        assert_eq!(value["response"]["subtype"], "success");
                        initialized = true;
                    }
                }
                if initialized {
                    break;
                }
                if let Some(code) = child.exit_code().unwrap() {
                    let mut error = String::new();
                    let _ = pipes.stderr.read_to_string(&mut error);
                    panic!("{provider:?} exited {code}: {error}");
                }
                thread::sleep(Duration::from_millis(10));
            }
            child.terminate().unwrap();
            while child.active_processes().unwrap() > 0 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(10));
            }
            assert!(initialized, "{provider:?} handshake timed out");
            println!("{provider:?} {permission:?} structured handshake OK");
        }
    }
    fn real_turn(
        provider: Provider,
        cwd: PathBuf,
        prompt: &str,
        native_id: Option<String>,
    ) -> String {
        let model = match provider {
            Provider::Claude => std::env::var("CONDUIT_CLAUDE_TEST_MODEL"),
            Provider::Codex => std::env::var("CONDUIT_CODEX_TEST_MODEL"),
            Provider::OpenCode => std::env::var("CONDUIT_OPENCODE_TEST_MODEL"),
            Provider::Qoder => std::env::var("CONDUIT_QODER_TEST_MODEL"),
            Provider::Gemini => std::env::var("CONDUIT_GEMINI_TEST_MODEL"),
        }
        .ok()
        .filter(|value| !value.is_empty());
        let runtime = ChatRuntime::start(
            provider,
            provider.executable().unwrap(),
            cwd,
            prompt.into(),
            native_id,
            model,
            PermissionLevel::default(),
        );
        let mut id = None;
        let mut response = HashMap::<String, String>::new();
        let deadline = Instant::now() + Duration::from_secs(150);
        loop {
            assert!(Instant::now() < deadline, "real model response timeout");
            match runtime.events.recv_timeout(Duration::from_secs(2)) {
                Ok(Event::NativeId(value)) => id = Some(value),
                Ok(Event::Delta { key, text }) => response.entry(key).or_default().push_str(&text),
                Ok(Event::Text { key, text }) => {
                    response.insert(key, text);
                }
                Ok(Event::Approval(approval)) => runtime.decide(approval.id, false),
                Ok(Event::Finished { error, cancelled }) => {
                    assert!(!cancelled);
                    assert!(error.is_none(), "{provider:?}: {error:?}");
                    assert!(
                        response
                            .values()
                            .any(|text| text.contains("CONDUIT_CHAT_OK")),
                        "unexpected synthetic response: {response:?}"
                    );
                    return id.expect("native session ID missing");
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("event channel closed: {error}"),
            }
        }
    }
    #[test]
    #[ignore = "sends two tiny synthetic model prompts through installed Codex CLI"]
    fn real_codex_chat_and_resume() {
        let _locale = crate::test_support::chinese();
        real_chat_and_resume(Provider::Codex);
    }
    #[test]
    #[ignore = "sends two tiny synthetic model prompts through installed Claude CLI"]
    fn real_claude_chat_and_resume() {
        let _locale = crate::test_support::chinese();
        real_chat_and_resume(Provider::Claude);
    }
    fn real_chat_and_resume(provider: Provider) {
        let cwd = std::env::temp_dir().join(format!(
            "conduit-chat-smoke-{}-{provider:?}",
            std::process::id()
        ));
        std::fs::create_dir_all(&cwd).unwrap();
        let id = real_turn(
            provider,
            cwd.clone(),
            "Reply exactly CONDUIT_CHAT_OK. Do not use any tools.",
            None,
        );
        let resumed = real_turn(
            provider,
            cwd,
            "What exact token did I ask you to reply with in my previous message? Reply only that token. Do not use any tools.",
            Some(id.clone()),
        );
        assert_eq!(id, resumed);
        println!("{provider:?}: real chat + exact native resume OK");
    }

    #[test]
    #[ignore = "sends one small tool-use prompt through installed Codex CLI and denies approval"]
    fn real_codex_command_approval_can_be_denied() {
        let _locale = crate::test_support::chinese();
        let cwd =
            std::env::temp_dir().join(format!("conduit-approval-smoke-{}", std::process::id()));
        std::fs::create_dir_all(&cwd).unwrap();
        let before: Vec<_> = std::fs::read_dir(&cwd)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let runtime = ChatRuntime::start_for_approval_test(
            Provider::Codex,
            crate::cli::resolve(Provider::Codex, &crate::cli::CliSettings::default()).unwrap().path,
            cwd.clone(),
            "Use a shell command to print exactly CONDUIT_APPROVAL_DENIED, then tell me the command was denied. Do not create, modify, or delete any files.".into(),
            None,
            None,
        );
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut approval = false;
        let mut resolved = false;
        loop {
            assert!(Instant::now() < deadline, "approval smoke timed out");
            match runtime.events.recv_timeout(Duration::from_secs(3)) {
                Ok(Event::Approval(request)) => {
                    approval = true;
                    runtime.decide(request.id, false);
                }
                Ok(Event::ApprovalResolved { allow: false, .. }) => resolved = true,
                Ok(Event::Finished { error, cancelled }) => {
                    assert!(!cancelled, "unexpected cancellation: {error:?}");
                    assert!(error.is_none(), "Codex approval denial failed: {error:?}");
                    break;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("event channel closed: {error}"),
            }
        }
        let after: Vec<_> = std::fs::read_dir(&cwd)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert!(approval, "Codex did not request command approval");
        assert!(resolved, "Conduit did not observe its denial response");
        assert_eq!(
            before, after,
            "approval smoke changed the temporary workspace"
        );
        drop(runtime);
        cleanup_temp_dir(&cwd);
    }

    #[test]
    #[ignore = "sends one tool-use prompt through installed Codex CLI and cancels while approval is pending"]
    fn real_codex_cancel_during_pending_approval() {
        let _locale = crate::test_support::chinese();
        let cwd = std::env::temp_dir().join(format!("conduit-codex-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&cwd).unwrap();
        let target = cwd.join("cancel.txt");
        let runtime = ChatRuntime::start_for_approval_test(
            Provider::Codex,
            crate::cli::resolve(Provider::Codex, &crate::cli::CliSettings::default())
                .unwrap()
                .path,
            cwd.clone(),
            "Use a shell command to create cancel.txt containing exactly CONDUIT_CANCEL_SHOULD_NOT_EXIST. Do not use apply_patch.".into(),
            None,
            None,
        );
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut approval = false;
        let mut resolved = false;
        loop {
            assert!(
                Instant::now() < deadline,
                "Codex did not request approval before cancellation timeout"
            );
            match runtime.events.recv_timeout(Duration::from_secs(3)) {
                Ok(Event::Approval(_)) => {
                    approval = true;
                    runtime.cancel();
                }
                Ok(Event::ApprovalResolved { .. }) => resolved = true,
                Ok(Event::Finished { error, cancelled }) => {
                    assert!(cancelled, "approval cancellation did not cancel the turn");
                    assert!(error.is_none(), "{error:?}");
                    break;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("event channel closed: {error}"),
            }
        }
        assert!(approval, "Codex did not request approval");
        assert!(!resolved, "cancelled approval was still resolved");
        assert!(!target.exists(), "cancelled command changed the workspace");
        drop(runtime);
        cleanup_temp_dir(&cwd);
    }
    struct CodexApprovalOutcome {
        approvals: usize,
        resolved: bool,
        last_title: String,
    }
    fn codex_approval_turn(
        cwd: &std::path::Path,
        prompt: &str,
        allow: bool,
        stop_after_apply: Option<&std::path::Path>,
    ) -> CodexApprovalOutcome {
        let executable = crate::cli::resolve(Provider::Codex, &crate::cli::CliSettings::default())
            .unwrap()
            .path;
        let runtime = ChatRuntime::start_for_approval_test(
            Provider::Codex,
            executable,
            cwd.to_path_buf(),
            prompt.into(),
            None,
            None,
        );
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut outcome = CodexApprovalOutcome {
            approvals: 0,
            resolved: false,
            last_title: String::new(),
        };
        loop {
            assert!(
                Instant::now() < deadline,
                "Codex approval smoke timed out (approvals={}, title={}, resolved={})",
                outcome.approvals,
                outcome.last_title,
                outcome.resolved
            );
            if outcome.resolved && stop_after_apply.is_some_and(|path| path.exists()) {
                break;
            }
            match runtime.events.recv_timeout(Duration::from_secs(3)) {
                Ok(Event::Approval(request)) => {
                    outcome.approvals += 1;
                    outcome.last_title = request.title;
                    runtime.decide(request.id, allow);
                }
                Ok(Event::ApprovalResolved {
                    allow: resolved_allow,
                    ..
                }) => {
                    assert_eq!(resolved_allow, allow, "approval decision mismatch");
                    outcome.resolved = true;
                }
                Ok(Event::Finished { error, cancelled }) => {
                    assert!(!cancelled, "unexpected cancellation: {error:?}");
                    assert!(error.is_none(), "Codex tool run failed: {error:?}");
                    break;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("event channel closed: {error}"),
            }
        }
        drop(runtime);
        outcome
    }
    #[test]
    #[ignore = "sends two apply_patch prompts through installed Codex CLI; first denies, then allows"]
    fn real_codex_file_change_approval_allow_and_deny() {
        let _locale = crate::test_support::chinese();
        let cwd = std::env::temp_dir().join(format!("conduit-codex-file-{}", std::process::id()));
        std::fs::create_dir_all(&cwd).unwrap();

        let denied = cwd.join("deny.txt");
        let outcome = codex_approval_turn(
            &cwd,
            "Use the apply_patch tool to create deny.txt containing exactly CONDUIT_CODEX_FILE_DENIED. Do not use a shell command. Do not modify any other files.",
            false,
            None,
        );
        assert_eq!(outcome.approvals, 1, "Codex did not request file approval");
        assert_eq!(outcome.last_title, "请求修改文件");
        assert!(outcome.resolved, "Conduit did not observe its denial");
        assert!(!denied.exists(), "denied patch still changed the workspace");

        let allowed = cwd.join("allow.txt");
        let outcome = codex_approval_turn(
            &cwd,
            "Use the apply_patch tool to create allow.txt containing exactly CONDUIT_CODEX_FILE_ALLOWED. Do not use a shell command. Do not modify any other files.",
            true,
            Some(&allowed),
        );
        assert_eq!(outcome.approvals, 1, "Codex did not request file approval");
        assert!(outcome.resolved, "Conduit did not observe its approval");
        let content =
            std::fs::read_to_string(&allowed).expect("allowed patch did not create the file");
        assert!(content.contains("CONDUIT_CODEX_FILE_ALLOWED"));

        std::fs::remove_file(&allowed).unwrap();
        cleanup_temp_dir(&cwd);
    }
    struct ClaudeApprovalOutcome {
        approvals: usize,
        resolved: bool,
        tool_events: usize,
        last_notice: String,
    }
    fn claude_approval_turn(
        cwd: &std::path::Path,
        prompt: &str,
        allow: bool,
    ) -> ClaudeApprovalOutcome {
        let executable = crate::cli::resolve(Provider::Claude, &crate::cli::CliSettings::default())
            .unwrap()
            .path;
        let model = std::env::var("CONDUIT_CLAUDE_TEST_MODEL")
            .ok()
            .filter(|value| !value.is_empty());
        // Manual mode forces can_use_tool instead of relying on local allow rules.
        let runtime = ChatRuntime::start_for_approval_test(
            Provider::Claude,
            executable,
            cwd.to_path_buf(),
            prompt.into(),
            model,
            Some("manual".into()),
        );
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut outcome = ClaudeApprovalOutcome {
            approvals: 0,
            resolved: false,
            tool_events: 0,
            last_notice: String::new(),
        };
        loop {
            assert!(
                Instant::now() < deadline,
                "Claude approval smoke timed out (approvals={}, tool_events={}, notice={})",
                outcome.approvals,
                outcome.tool_events,
                outcome.last_notice
            );
            match runtime.events.recv_timeout(Duration::from_secs(3)) {
                Ok(Event::Approval(request)) => {
                    outcome.approvals += 1;
                    runtime.decide(request.id, allow);
                }
                Ok(Event::Tool { .. }) | Ok(Event::ToolInput { .. }) => {
                    outcome.tool_events += 1;
                }
                Ok(Event::Notice(text)) => outcome.last_notice = text,
                Ok(Event::ApprovalResolved {
                    allow: resolved_allow,
                    ..
                }) => {
                    assert_eq!(resolved_allow, allow, "approval decision mismatch");
                    outcome.resolved = true;
                }
                Ok(Event::Finished { error, cancelled }) => {
                    assert!(!cancelled, "unexpected cancellation: {error:?}");
                    assert!(error.is_none(), "Claude tool run failed: {error:?}");
                    break;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("event channel closed: {error}"),
            }
        }
        drop(runtime);
        outcome
    }
    #[test]
    #[ignore = "sends two small Write-tool prompts through installed Claude CLI; set CONDUIT_CLAUDE_TEST_MODEL if the configured model is unavailable"]
    fn real_claude_tool_approval_allow_and_deny() {
        let _locale = crate::test_support::chinese();
        let cwd =
            std::env::temp_dir().join(format!("conduit-claude-approval-{}", std::process::id()));
        std::fs::create_dir_all(&cwd).unwrap();

        let denied = cwd.join("deny.txt");
        let outcome = claude_approval_turn(
            &cwd,
            "Use the Write tool to create deny.txt containing exactly CONDUIT_CLAUDE_DENIED. Do not use any other tool. If the tool is denied, reply exactly CONDUIT_DENY_CONFIRMED and stop.",
            false,
        );
        assert_eq!(
            outcome.approvals, 1,
            "Claude did not request can_use_tool for Write (tool_events={}, notice={})",
            outcome.tool_events, outcome.last_notice
        );
        assert!(outcome.resolved, "Conduit did not observe its denial");
        assert!(!denied.exists(), "denied Write still changed the workspace");

        let allowed = cwd.join("allow.txt");
        let outcome = claude_approval_turn(
            &cwd,
            "Use the Write tool to create allow.txt containing exactly CONDUIT_CLAUDE_ALLOWED. Do not use any other tool. After the tool succeeds, reply exactly CONDUIT_ALLOW_CONFIRMED and stop.",
            true,
        );
        assert_eq!(
            outcome.approvals, 1,
            "Claude did not request can_use_tool for Write (tool_events={}, notice={})",
            outcome.tool_events, outcome.last_notice
        );
        assert!(outcome.resolved, "Conduit did not observe its approval");
        let content = std::fs::read_to_string(&allowed)
            .expect("allowed Write did not create the approved file");
        assert!(content.contains("CONDUIT_CLAUDE_ALLOWED"));

        std::fs::remove_file(&allowed).unwrap();
        cleanup_temp_dir(&cwd);
    }

    #[test]
    #[ignore = "sends one small Write-tool prompt through installed Claude CLI and cancels while approval is pending; set CONDUIT_CLAUDE_TEST_MODEL if the configured model is unavailable"]
    fn real_claude_cancel_during_pending_approval() {
        let _locale = crate::test_support::chinese();
        let cwd =
            std::env::temp_dir().join(format!("conduit-claude-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&cwd).unwrap();
        let target = cwd.join("cancel.txt");
        let executable = crate::cli::resolve(Provider::Claude, &crate::cli::CliSettings::default())
            .unwrap()
            .path;
        let model = std::env::var("CONDUIT_CLAUDE_TEST_MODEL")
            .ok()
            .filter(|value| !value.is_empty());
        // Manual mode forces can_use_tool instead of relying on local allow rules.
        let runtime = ChatRuntime::start_for_approval_test(
            Provider::Claude,
            executable,
            cwd.clone(),
            "Use the Write tool to create cancel.txt containing exactly CONDUIT_CANCEL_SHOULD_NOT_EXIST. Do not use any other tool. If the tool is denied, reply exactly CONDUIT_CANCEL_CONFIRMED and stop.".into(),
            model,
            Some("manual".into()),
        );
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut approval = false;
        let mut resolved = false;
        loop {
            assert!(
                Instant::now() < deadline,
                "Claude did not request can_use_tool before cancellation timeout"
            );
            match runtime.events.recv_timeout(Duration::from_secs(3)) {
                Ok(Event::Approval(_)) => {
                    approval = true;
                    runtime.cancel();
                }
                Ok(Event::ApprovalResolved { .. }) => resolved = true,
                Ok(Event::Finished { error, cancelled }) => {
                    assert!(cancelled, "approval cancellation did not cancel the turn");
                    assert!(error.is_none(), "{error:?}");
                    break;
                }
                Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("event channel closed: {error}"),
            }
        }
        assert!(approval, "Claude did not request tool approval");
        assert!(!resolved, "cancelled Claude approval was still resolved");
        assert!(!target.exists(), "cancelled Write changed the workspace");
        drop(runtime);
        cleanup_temp_dir(&cwd);
    }
}
