use super::*;

const OLD: &str = "removed-provider/model-a";
const NEW: &str = "available-provider/model-b";
const PROMPT: &str = "Continue the task with its original attachment: C:/fixture/image.png";

fn frame(method: &str, mut params: Value) -> Value {
    params["threadId"] = json!("original-thread");
    json!({"method":method,"params":params})
}

fn error(model: &str) -> Value {
    json!({"message":format!("The provider of aggregated model {model} was deleted"),
        "codexErrorInfo":"modelNotFound"})
}

fn completed(id: &str, error: Option<Value>) -> Value {
    frame(
        "turn/completed",
        json!({"turn":{
            "id":id,"status":if error.is_some() {"failed"} else {"completed"},"error":error
        }}),
    )
}

fn ready() -> Protocol {
    let mut protocol = Protocol::new(
        Provider::Codex,
        "C:/work".into(),
        PROMPT.into(),
        Some("original-thread".into()),
    )
    .with_model(Some(NEW.into()))
    .with_permission(PermissionLevel::ReadOnly)
    .with_options(crate::providers::ReasoningEffort::High, Default::default());
    protocol.accept(json!({"id":1,"result":{}}));
    protocol.accept(frame("warning", json!({"message":format!(
        "This session was recorded with model `{OLD}` but is resuming with `{NEW}`. Consider switching back to `{OLD}` as it may affect Codex performance."
    )})));
    protocol.accept(json!({"id":2,"result":{"thread":{"id":"original-thread"},"model":NEW}}));
    protocol.accept(json!({"id":3,"result":{"turn":{"id":"failed-turn"}}}));
    protocol.accept(frame(
        "item/started",
        json!({"turnId":"failed-turn","item":{
            "id":"auto-compact","type":"contextCompaction"
        }}),
    ));
    protocol.accept(frame(
        "item/completed",
        json!({"turnId":"failed-turn","item":{
            "id":"saved-input","type":"userMessage","content":[{
                "type":"text","text":PROMPT,"text_elements":[]
            }]
        }}),
    ));
    protocol
}

fn start_recovery(protocol: &mut Protocol) {
    let notice = protocol.accept(frame(
        "error",
        json!({
            "turnId":"failed-turn","willRetry":false,"error":error(OLD)
        }),
    ));
    assert!(notice.events.is_empty() && notice.writes.is_empty() && !notice.done);
    let failure = protocol.accept(completed("failed-turn", Some(error(OLD))));
    assert!(!failure.done && failure.error.is_none());
    assert_eq!(
        failure.writes,
        vec![json!({"id":COMPACT,"method":"thread/compact/start",
        "params":{"threadId":"original-thread"}})]
    );
    protocol.accept(json!({"id":COMPACT,"result":{}}));
    protocol.accept(frame("turn/started", json!({"turn":{"id":"repair-turn"}})));
}

#[test]
fn missing_historical_model_compacts_then_cold_resumes_without_resending_input() {
    let mut protocol = ready();
    start_recovery(&mut protocol);
    assert!(!protocol.restart_after_model_switch());
    let stale = protocol.accept(completed("failed-turn", Some(error(OLD))));
    assert!(!stale.done && stale.events.is_empty() && stale.writes.is_empty());
    protocol.accept(frame(
        "item/completed",
        json!({"turnId":"repair-turn","item":{
            "type":"contextCompaction","id":"repair-compact"
        }}),
    ));
    let compacted = protocol.accept(completed("repair-turn", None));
    assert!(compacted.done && compacted.error.is_none());
    assert!(
        !compacted
            .events
            .iter()
            .any(|event| matches!(event, Event::NativeTurnCompleted { .. }))
    );
    assert!(protocol.restart_after_model_switch());
    assert!(!protocol.restart_after_model_switch());
    assert!(protocol.startup_pending());
    let resumed = protocol.accept(json!({"id":1,"result":{}}));
    let resume = &resumed.writes[1];
    assert_eq!(resume["method"], "thread/resume");
    assert_eq!(resume["params"]["threadId"], "original-thread");
    assert_eq!(resume["params"]["model"], NEW);
    let continued = protocol.accept(json!({"id":2,"result":{"thread":{"id":"original-thread"}}}));
    let turn = &continued.writes[0];
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["input"], json!([]));
    assert_eq!(turn["params"]["model"], NEW);
    assert_eq!(turn["params"]["effort"], "high");
    assert_eq!(turn["params"]["sandboxPolicy"]["type"], "readOnly");
    protocol.accept(json!({"id":3,"result":{"turn":{"id":"continued-turn"}}}));
    let done = protocol.accept(completed("continued-turn", None));
    assert!(done.done && done.error.is_none());
    assert!(done.events.iter().any(
        |event| matches!(event,Event::NativeTurnCompleted{turn_id,..} if turn_id=="continued-turn")
    ));
}

#[test]
fn model_switch_recovery_requires_pre_execution_failure_and_saved_input() {
    for scenario in [
        "selected model missing",
        "unrelated model",
        "no warning",
        "no compaction",
        "input not saved",
        "execution started",
        "already retried",
        "wrong error",
    ] {
        let mut protocol = ready();
        let mut failure = error(OLD);
        match scenario {
            "selected model missing" => failure = error(NEW),
            "unrelated model" => failure = error("another-provider/model"),
            "no warning" => protocol.codex_model_switch.previous_model = None,
            "no compaction" => protocol.codex_model_switch.compaction_started = false,
            "input not saved" => protocol.codex_model_switch.prompt_saved = false,
            "execution started" => {
                protocol.accept(frame(
                    "item/started",
                    json!({"turnId":"failed-turn","item":{
                        "id":"tool","type":"commandExecution","command":"write files"
                    }}),
                ));
            }
            "already retried" => protocol.codex_model_switch.phase = Phase::Retried,
            "wrong error" => failure["codexErrorInfo"] = json!("unauthorized"),
            _ => unreachable!(),
        }
        let done = protocol.accept(completed("failed-turn", Some(failure)));
        assert!(
            done.done && done.error.is_some() && done.writes.is_empty(),
            "{scenario}"
        );
        assert!(!protocol.restart_after_model_switch(), "{scenario}");
    }
}

#[test]
fn failed_or_unconfirmed_repair_does_not_restart_or_hide_the_error() {
    for scenario in ["rpc rejected", "compaction failed", "missing checkpoint"] {
        let mut protocol = ready();
        start_recovery(&mut protocol);
        let done = protocol.accept(match scenario {
            "rpc rejected" => json!({"id":COMPACT,"error":{"code":-32601,"message":"unsupported"}}),
            "compaction failed" => completed("repair-turn", Some(error(NEW))),
            "missing checkpoint" => completed("repair-turn", None),
            _ => unreachable!(),
        });
        assert!(
            done.done && done.error.is_some() && done.writes.is_empty(),
            "{scenario}"
        );
        assert!(!protocol.restart_after_model_switch(), "{scenario}");
    }
}

#[test]
fn other_threads_cannot_supply_model_switch_evidence_or_trigger_repair() {
    let mut protocol = ready();
    let mut message = completed("failed-turn", Some(error(OLD)));
    message["params"]["threadId"] = json!("other-thread");
    let step = protocol.accept(message);
    assert!(!step.done && step.writes.is_empty());
    protocol.codex_model_switch.previous_model = None;
    protocol.thread_id = None;
    let step=protocol.accept(json!({"method":"warning","params":{"threadId":"other-thread",
        "message":format!("This session was recorded with model `{OLD}` but is resuming with `{NEW}`.")}}));
    assert!(step.writes.is_empty());
    assert!(protocol.codex_model_switch.previous_model.is_none());
}
