//! Codex may compact with the previous model before recording a new turn.
//! A removed provider makes that fail even when both resume and turn select the
//! new model. Repair only this proven, pre-execution failure, once per request.
use super::*;

const COMPACT: &str = "conduit/model-switch-compact";

#[derive(Default, PartialEq)]
enum Phase {
    #[default]
    Watching,
    Compacting,
    Restart,
    Resuming,
    Retried,
}

#[derive(Default)]
pub(super) struct Recovery {
    phase: Phase,
    previous_model: Option<String>,
    compaction_started: bool,
    prompt_saved: bool,
    execution_started: bool,
    failed_turn: Option<String>,
    compaction_completed: bool,
}

impl Recovery {
    pub(super) fn resume_saved_input(&mut self) -> bool {
        if self.phase != Phase::Resuming {
            return false;
        }
        self.phase = Phase::Retried;
        true
    }
}

impl Protocol {
    pub(crate) fn restart_after_model_switch(&mut self) -> bool {
        if self.codex_model_switch.phase != Phase::Restart {
            return false;
        }
        self.codex_model_switch.phase = Phase::Resuming;
        self.initialized = false;
        self.codex_ready = false;
        self.thread_id = None;
        self.turn_id = None;
        true
    }

    fn missing_previous_model(&self, error: &Value) -> bool {
        let recovery = &self.codex_model_switch;
        recovery.phase == Phase::Watching
            && recovery.compaction_started
            && recovery.prompt_saved
            && !recovery.execution_started
            && self.agents.records.is_empty()
            && error["codexErrorInfo"] == "modelNotFound"
            && recovery.previous_model.as_deref().is_some_and(|previous| {
                text(error, "message").contains(previous)
                    && self.model.as_deref().is_some_and(|selected| {
                        selected != previous && !text(error, "message").contains(selected)
                    })
            })
    }

    pub(super) fn recover_codex_model_switch(&mut self, value: &Value, step: &mut Step) -> bool {
        if self.text_only || !matches!(self.intent, crate::commands::RequestIntent::Message) {
            return false;
        }
        let params = &value["params"];
        // Resume warnings precede the response that binds thread_id. Require the
        // exact requested native identity even during that handshake.
        if self.native_id.as_deref() != params["threadId"].as_str() || self.native_id.is_none() {
            return false;
        }
        let method = text(value, "method");
        let turn = params["turnId"].as_str().or(params["turn"]["id"].as_str());
        if turn.is_some() && turn == self.codex_model_switch.failed_turn.as_deref() {
            return true; // Delayed frames from the failed turn cannot finish recovery.
        }
        if self.codex_model_switch.phase == Phase::Compacting {
            if method == "item/completed" && params["item"]["type"] == "contextCompaction" {
                self.codex_model_switch.compaction_completed = true;
            }
            if method == "turn/completed"
                && params["turn"]["status"] == "completed"
                && turn.is_some()
                && turn == self.turn_id.as_deref()
            {
                step.done = true;
                if self.codex_model_switch.compaction_completed {
                    // Merely resuming an already-loaded thread keeps its old
                    // previous-turn settings. A fresh process reads the checkpoint.
                    self.codex_model_switch.phase = Phase::Restart;
                } else {
                    step.error = Some(conduit::i18n::text("protocol.compaction_failed"));
                }
                return true;
            }
            return false;
        }
        if self.codex_model_switch.phase != Phase::Watching {
            return false;
        }
        match method {
            "warning" => {
                // This advisory is the only native notification identifying the
                // historical model. Unknown wording simply disables recovery.
                if let Some((previous, rest)) = text(params, "message")
                    .strip_prefix("This session was recorded with model `")
                    .and_then(|message| message.split_once("` but is resuming with `"))
                    && let Some((selected, _)) = rest.split_once('`')
                    && !previous.is_empty()
                    && self.model.as_deref() == Some(selected)
                    && previous != selected
                {
                    self.codex_model_switch.previous_model = Some(previous.into());
                }
            }
            "item/started" | "item/completed" => match text(&params["item"], "type") {
                "contextCompaction" => self.codex_model_switch.compaction_started = true,
                "userMessage" => {
                    if method == "item/completed"
                        && params["item"]["content"]
                            == json!([{
                                "type":"text", "text":self.prompt, "text_elements":[]
                            }])
                    {
                        self.codex_model_switch.prompt_saved = true;
                    }
                }
                _ => self.codex_model_switch.execution_started = true,
            },
            "error"
                if params["willRetry"] == false
                    && self.missing_previous_model(&params["error"]) =>
            {
                return true; // Wait for the matching terminal frame before repairing.
            }
            "turn/completed"
                if params["turn"]["status"] == "failed"
                    && self.missing_previous_model(&params["turn"]["error"])
                    && turn.is_some()
                    && turn == self.turn_id.as_deref() =>
            {
                self.codex_model_switch.failed_turn = turn.map(str::to_owned);
                self.codex_model_switch.phase = Phase::Compacting;
                self.turn_id = None;
                step.events.push(Event::Notice(conduit::i18n::text(
                    "protocol.recovering_model_switch",
                )));
                step.writes
                    .push(json!({"id":COMPACT,"method":"thread/compact/start",
                    "params":{"threadId":self.native_id}}));
                return true;
            }
            _ if value.get("id").is_some()
                || method.starts_with("item/")
                || method == "turn/plan/updated" =>
            {
                self.codex_model_switch.execution_started = true;
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests;
