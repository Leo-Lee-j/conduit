//! Claude CLI answers a finished background task's `<task-notification>` in a turn
//! of its own on the same process: after the current turn's `result` it emits a
//! fresh main-thread `system/init`, replies and reports another `result`. Ending the
//! run at the earlier `result` (or when the task completes) closes stdin and kills
//! the process tree while that turn starts, so its reply never reaches the session.
//! Frame order captured with `scripts/probe-claude-background-continuation.py`
//! (CLI 2.1.322): the task may finish after the turn's result or while it runs.
use super::*;
use std::time::{Duration, Instant};

/// Stop/SessionStart hooks run before the continuation turn; only a run whose
/// continuation never arrives pays this wait.
const CONTINUATION_TIMEOUT: Duration = Duration::from_secs(10);
const CONTINUATION_TICK: &str = "conduit/claudeContinuationTick";

#[derive(Default)]
pub(super) struct Continuation {
    /// A background task finished; the CLI will deliver its notification as a new turn.
    pub(super) queued: bool,
    /// The current main turn has reported its result.
    turn_ended: bool,
    waiting_since: Option<Instant>,
}

impl Continuation {
    #[cfg(test)]
    pub(super) fn expire(&mut self) {
        self.waiting_since = self
            .waiting_since
            .and_then(|at| at.checked_sub(CONTINUATION_TIMEOUT));
    }
}

pub(super) struct Frame {
    init: bool,
    result: bool,
    pub(super) tick: bool,
}

impl Frame {
    pub(super) fn of(value: &Value) -> Self {
        let main = value["parent_tool_use_id"].is_null();
        Self {
            init: main && value["type"] == "system" && value["subtype"] == "init",
            result: main && value["type"] == "result",
            tick: value["type"] == CONTINUATION_TICK,
        }
    }
}

impl Protocol {
    /// Synthetic poll frame that lets the runtime time out a continuation that never starts.
    pub(crate) fn claude_continuation_tick(&self) -> Option<Value> {
        self.claude_continuation
            .waiting_since
            .is_some()
            .then(|| json!({ "type": CONTINUATION_TICK }))
    }

    /// Runs after the frame's own handling and before the run-level completion check.
    pub(super) fn track_claude_continuation(&mut self, frame: &Frame) {
        let state = &mut self.claude_continuation;
        if frame.init && state.turn_ended {
            // The CLI started the queued turn; it drains every pending notification.
            *state = Continuation::default();
            self.agents.main_done = false;
        }
        if frame.result {
            state.turn_ended = true;
        }
        if frame.tick
            && state
                .waiting_since
                .is_some_and(|at| at.elapsed() >= CONTINUATION_TIMEOUT)
        {
            state.queued = false;
            state.waiting_since = None;
        }
        if state.turn_ended && state.queued {
            state.waiting_since.get_or_insert_with(Instant::now);
        }
    }

    /// Keep a successful run open while the CLI still owes a notification turn.
    pub(super) fn hold_for_claude_continuation(&mut self, step: &mut Step) {
        if step.done && step.error.is_none() && self.claude_continuation.queued {
            self.agents.main_done = true;
            step.done = false;
        }
    }
}
