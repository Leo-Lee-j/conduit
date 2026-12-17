//! Imported Codex threads keep their original provider identifier on resume.
use super::*;

impl Protocol {
    pub(super) fn retry_codex_resume_provider(&mut self, value: &Value, step: &mut Step) -> bool {
        // Only the failed resume acknowledgement is safe to retry: no user input
        // has been submitted yet. Never recover a turn failure or create a thread.
        if self.codex_provider_resume_retried
            || self.native_id.is_none()
            || self.thread_id.is_some()
            || self.text_only
            || value["id"] != 2
            || value["error"]["code"] != -32600
        {
            return false;
        }
        let Some((original, selected)) = value["error"]["message"]
            .as_str()
            .and_then(|message| {
                message.strip_prefix(
                    "failed to load configuration: Cannot change this thread's model provider from `",
                )
            })
            .and_then(|message| message.strip_suffix("` on resume."))
            .and_then(|message| message.split_once("` to `"))
        else {
            return false;
        };
        if original.is_empty()
            || original.len() > 256
            || original.chars().any(|c| c.is_control() || c == '`')
            || original == selected
            || self
                .route
                .config
                .get("model_provider")
                .and_then(Value::as_str)
                != Some(selected)
        {
            return false;
        }
        let Some(providers) = self
            .route
            .config
            .get_mut("model_providers")
            .and_then(Value::as_object_mut)
        else {
            return false;
        };
        let Some(provider) = providers
            .get(selected)
            .filter(|value| value.is_object())
            .cloned()
        else {
            return false;
        };
        // Keep the selected endpoint, credentials and transport options; only
        // its runtime map key changes. Literal keys may contain dots or quotes.
        // This route is private to this request; no native files are rewritten.
        providers.insert(original.into(), provider);
        self.route
            .config
            .insert("model_provider".into(), json!(original));
        self.codex_provider_resume_retried = true;
        step.writes.push(self.codex_start_thread());
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{ReasoningEffort, RuntimeRoute};

    fn protocol(native: Option<&str>) -> Protocol {
        let mut route = RuntimeRoute::endpoint(
            Provider::Codex,
            "Selected service",
            "http://127.0.0.1:1/v1",
            Some("fixture-key".into()),
        );
        route.config["model_providers"]["conduit"]["stream_idle_timeout_ms"] = json!(42_000);
        Protocol::new(
            Provider::Codex,
            "C:/work".into(),
            "send once".into(),
            native.map(str::to_owned),
        )
        .with_model(Some("selected-model".into()))
        .with_options(ReasoningEffort::High, route)
    }

    fn mismatch(original: &str, selected: &str) -> Value {
        json!({"id":2,"error":{"code":-32600,"message":format!(
            "failed to load configuration: Cannot change this thread's model provider from `{original}` to `{selected}` on resume."
        )}})
    }

    #[test]
    fn imported_provider_resume_keeps_identity_route_and_sends_prompt_once() {
        for original in ["custom", "openai", "proxy.with.dots", "proxy\"quoted"] {
            let mut protocol = protocol(Some("imported-thread"));
            let selected = protocol.route.config["model_providers"]["conduit"].clone();
            let first = protocol.accept(json!({"id":1,"result":{}}));
            assert_eq!(first.writes[1]["method"], "thread/resume");
            let mut expected = first.writes[1].clone();
            expected["params"]["modelProvider"] = json!(original);
            expected["params"]["config"]["model_provider"] = json!(original);
            expected["params"]["config"]["model_providers"][original] = selected.clone();

            let retry = protocol.accept(mismatch(original, "conduit"));
            assert!(!retry.done && retry.error.is_none(), "{original}");
            assert!(retry.events.is_empty());
            assert_eq!(retry.writes, vec![expected]);
            assert!(protocol.startup_pending());
            assert_eq!(
                protocol.environment()["CONDUIT_PROVIDER_API_KEY"],
                "fixture-key"
            );
            // Restarts must also use the rebound route at process startup.
            assert!(protocol.args().windows(2).any(|pair| {
                pair == [
                    "-c",
                    &format!("model_provider={}", toml::Value::String(original.into())),
                ]
            }));

            let ready =
                protocol.accept(json!({"id":2,"result":{"thread":{"id":"imported-thread"}}}));
            assert!(ready.error.is_none());
            assert_eq!(ready.writes.len(), 1);
            assert_eq!(ready.writes[0]["method"], "turn/start");
            assert_eq!(ready.writes[0]["params"]["threadId"], "imported-thread");
            assert_eq!(ready.writes[0]["params"]["input"][0]["text"], "send once");
            assert_eq!(ready.writes[0]["params"]["model"], "selected-model");
            assert_eq!(ready.writes[0]["params"]["effort"], "high");
        }
    }

    #[test]
    fn provider_resume_recovery_is_bounded_and_rejects_unrelated_errors() {
        let expected = mismatch("custom", "conduit");
        let mut failures = vec![
            mismatch("custom", "other"),
            mismatch("conduit", "conduit"),
            mismatch("", "conduit"),
            mismatch("bad\nprovider", "conduit"),
            mismatch("bad`provider", "conduit"),
            json!({"id":2,"error":{"code":-32600,"message":"thread not found"}}),
        ];
        let mut turn_error = expected.clone();
        turn_error["id"] = json!(3);
        failures.push(turn_error);
        let mut other_code = expected.clone();
        other_code["error"]["code"] = json!(-32603);
        failures.push(other_code);
        for error in failures {
            let step = protocol(Some("imported-thread")).accept(error);
            assert!(step.done && step.error.is_some());
            assert!(step.writes.is_empty());
        }
        let mut native_route = protocol(Some("imported-thread"));
        native_route.route = Default::default();
        let mut loaded = protocol(Some("imported-thread"));
        loaded.accept(json!({"id":2,"result":{"thread":{"id":"imported-thread"}}}));
        for mut protocol in [protocol(None), native_route, loaded] {
            let step = protocol.accept(expected.clone());
            assert!(step.done && step.error.is_some());
            assert!(step.writes.is_empty());
        }
        let mut protocol = protocol(Some("imported-thread"));
        assert_eq!(protocol.accept(expected.clone()).writes.len(), 1);
        let failed_again = protocol.accept(mismatch("other", "custom"));
        assert!(failed_again.done && failed_again.error.is_some());
        assert!(failed_again.writes.is_empty());

        // Provider recovery never relaxes the exact native-thread check.
        let wrong_thread =
            protocol.accept(json!({"id":2,"result":{"thread":{"id":"other-thread"}}}));
        assert!(wrong_thread.done && wrong_thread.error.is_some());
        assert!(wrong_thread.writes.is_empty());
    }

    #[test]
    fn provider_retry_preserves_automation_restrictions() {
        let mut protocol =
            protocol(Some("imported-thread")).with_tool_policy(ToolPolicy::Automation);
        let initial = protocol.accept(json!({"id":1,"result":{}}));
        assert_eq!(initial.writes[1]["method"], "config/read");
        protocol.accept(json!({"id":automation::CONFIG_REQUEST,"result":{"config":{"mcp_servers":{"fixture":{"command":"unused"}}}}}));
        let retry = protocol.accept(mismatch("custom", "conduit"));
        let params = &retry.writes[0]["params"];
        assert_eq!(params["approvalPolicy"], "never");
        assert_eq!(params["config"]["mcp_servers"]["fixture"]["enabled"], false);
        assert_eq!(params["config"]["features.hooks"], false);
        assert_eq!(params["config"]["features.multi_agent"], false);
    }
}
