//! Claude's print/stream-json mode handles the native /compact command.
use super::*;
use crate::commands::{RequestIntent, Source};

pub const SOURCE: Source = Source {
    id: "claude",
    registration: 1,
    builtins: catalog,
};

fn catalog() -> Vec<crate::commands::Descriptor> {
    vec![crate::commands::compact_command(SOURCE)]
}

impl Protocol {
    pub(super) fn validate_claude_command(&self) -> anyhow::Result<()> {
        if let RequestIntent::Command(call) = &self.intent {
            anyhow::ensure!(
                self.native_id.is_some()
                    && call.verify(SOURCE, self.native_id.as_deref(), &catalog())
                    && call.text() == self.prompt,
                conduit::i18n::text("commands.stale")
            );
        }
        Ok(())
    }

    pub(super) fn claude_command_ready(&self, step: &mut Step) -> bool {
        step.events.push(Event::CommandCatalog(Ok(catalog())));
        if matches!(self.intent, RequestIntent::Discover) {
            step.done = true;
            return true;
        }
        if let Err(error) = self.validate_claude_command() {
            step.done = true;
            step.error = Some(error.to_string());
            return true;
        }
        if matches!(self.intent, RequestIntent::Command(_)) {
            step.writes.push(json!({
                "type":"user","message":{"role":"user","content":"/compact"}
            }));
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{Catalog, CommandContext};

    #[test]
    fn compact_resumes_native_session_and_discovery_never_prompts() {
        let _locale = crate::test_support::chinese();
        let context = CommandContext {
            workspace: "C:/repo".into(),
            session: Some(1),
            native_id: Some("native".into()),
            source: SOURCE.id.into(),
            registration: SOURCE.registration,
            configuration: 1,
        };
        let call = Catalog::default()
            .prepare(&context, &catalog()[0], " /compact ".into())
            .unwrap();
        let mut protocol = Protocol::new(
            Provider::Claude,
            context.workspace.to_string_lossy().into_owned(),
            call.text().into(),
            context.native_id.clone(),
        )
        .with_intent(RequestIntent::Command(Box::new(call.clone())))
        .with_permission(PermissionLevel::ReadOnly);
        protocol.prepare().unwrap();
        assert!(protocol.args().contains(&"--resume=native".into()));
        assert!(!protocol.args().contains(&"--disable-slash-commands".into()));
        assert!(
            protocol
                .args()
                .contains(&"Read,Glob,Grep,AskUserQuestion".into())
        );
        assert!(
            protocol
                .args()
                .contains(&"{\"disableAllHooks\":true}".into())
        );
        let initialized = json!({"type":"control_response","response":{"request_id":"conduit-init","subtype":"success"}});
        let step = protocol.accept(initialized.clone());
        assert!(!step.done && step.error.is_none());
        assert_eq!(step.writes[0]["message"]["content"], "/compact");
        assert!(
            !protocol
                .accept(json!({"type":"system","subtype":"compact_boundary","session_id":"native"}))
                .done
        );
        assert!(
            protocol
                .accept(json!({"type":"result","subtype":"success","session_id":"native"}))
                .done
        );
        let mut discover = Protocol::new(
            Provider::Claude,
            context.workspace.to_string_lossy().into_owned(),
            "never send".into(),
            None,
        )
        .with_intent(RequestIntent::Discover);
        let step = discover.accept(initialized.clone());
        assert!(step.done && step.error.is_none() && step.writes.is_empty());
        let mut stale = Protocol::new(
            Provider::Claude,
            context.workspace.to_string_lossy().into_owned(),
            call.text().into(),
            Some("different".into()),
        )
        .with_intent(RequestIntent::Command(Box::new(call)));
        assert!(stale.prepare().is_err());
        let step = stale.accept(initialized);
        assert!(step.done && step.error.is_some() && step.writes.is_empty());
        let mut unsupported = Protocol::new(
            Provider::Claude,
            "C:/repo".into(),
            "/compact".into(),
            Some("native".into()),
        )
        .with_intent(protocol.intent.clone());
        let step = unsupported.accept(json!({"type":"result","subtype":"success","result":"/compact isn't available in this environment."}));
        assert!(step.done && step.error.is_some());
    }
}
