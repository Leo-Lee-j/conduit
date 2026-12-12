use super::*;
use crate::app::queue::tests::{fixture, running};
use crate::providers::ReasoningEffort;
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

fn prepare(app: &mut ConduitApp) {
    let session = app.session_mut(2).unwrap();
    session.provider = Provider::Codex;
    session.native_id = None; // Synthetic idle session, no external process to observe.
    session.channel = ModelChannel::Cli;
    session.model = Some("gpt-5".into());
    session.reasoning_effort = ReasoningEffort::Default;
    app.catalogs.insert(
        Provider::Codex,
        models::ModelCatalog {
            current: Some("gpt-5".into()),
            reasoning: std::collections::BTreeMap::from([(
                "gpt-5".into(),
                models::reasoning::Capabilities {
                    levels: vec![
                        ReasoningEffort::None,
                        ReasoningEffort::Low,
                        ReasoningEffort::Ultra,
                    ],
                    default: Some(ReasoningEffort::Low),
                },
            )]),
            ..Default::default()
        },
    );
}

fn change(app: &ConduitApp, host: &Host, effort: Option<ReasoningEffort>) -> Write {
    let session = app.session(2).unwrap();
    Write::Model {
        session: 2,
        version: model_version(host, session),
        channel: session.channel.clone(),
        model: session.model.clone(),
        reasoning_effort: effort,
    }
}

#[gpui_kit::test]
fn reasoning_uses_host_capabilities_and_saves_only_the_target_session(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-reasoning");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            prepare(app);
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.input
                .update(cx, |input, cx| input.set_value("desktop draft", window, cx));
            let catalog = app.remote_models(&host, 2).unwrap();
            let catalog = remote::client::models::Catalog::parse(catalog, "2").unwrap();
            assert_eq!(catalog.reasoning_effort, Some(ReasoningEffort::Default));
            assert_eq!(
                catalog
                    .reasoning_for(&ModelChannel::Cli, None)
                    .unwrap()
                    .choices(),
                [
                    ReasoningEffort::Default,
                    ReasoningEffort::None,
                    ReasoningEffort::Low,
                    ReasoningEffort::Ultra
                ]
            );
            // Published metadata overrides the model registry. A forged but known enum
            // must be rejected without changing the model or starting a save.
            let invalid = change(app, &host, Some(ReasoningEffort::High));
            assert_eq!(
                app.remote_write(&host, "invalid", invalid, cx)
                    .unwrap_err()
                    .code,
                "unsupported_reasoning"
            );
            assert_eq!(
                app.session(2).unwrap().reasoning_effort,
                ReasoningEffort::Default
            );
            assert!(app.remote.pending.is_empty());
            let _events = running(app, 2);
            let busy = change(app, &host, Some(ReasoningEffort::Ultra));
            assert_eq!(
                app.remote_write(&host, "busy", busy, cx)
                    .unwrap_err()
                    .http_status,
                409
            );
            app.session_control.runs.remove(&2);
            let stale = change(app, &host, Some(ReasoningEffort::Low));
            for effort in [
                ReasoningEffort::Ultra,
                ReasoningEffort::None,
                ReasoningEffort::Default,
            ] {
                let command = change(app, &host, Some(effort));
                assert!(
                    app.remote_write(&host, "effort", command, cx)
                        .unwrap()
                        .is_none()
                );
                assert_eq!(app.remote.pending.len(), 1);
                assert_eq!(app.remote_models(&host, 2).unwrap()["can_change"], false);
                assert_eq!(app.session(2).unwrap().reasoning_effort, effort);
                app.persistence.flush();
                app.poll_remote(window, cx);
                assert!(app.remote.pending.is_empty());
                if effort == ReasoningEffort::Ultra {
                    // A later desktop edit to effort alone invalidates an old form.
                    assert_ne!(
                        model_version(&host, app.session(2).unwrap()),
                        catalog.version
                    );
                }
            }
            // Leave a different saved value so an old selection version cannot match.
            app.session_mut(2).unwrap().reasoning_effort = ReasoningEffort::Ultra;
            assert_eq!(
                app.remote_write(&host, "stale", stale, cx)
                    .unwrap_err()
                    .http_status,
                412
            );
            let legacy = change(app, &host, None);
            app.remote_write(&host, "legacy", legacy, cx).unwrap();
            app.persistence.flush();
            app.poll_remote(window, cx);
            assert_eq!(
                app.session(2).unwrap().reasoning_effort,
                ReasoningEffort::Ultra
            );
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "desktop draft");
            assert_eq!(
                app.session(1).unwrap().reasoning_effort,
                ReasoningEffort::Default
            );
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn reasoning_failure_rolls_back_and_preserves_later_desktop_effort(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-reasoning-rollback");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            for later in [false, true] {
                prepare(app);
                app.persistence =
                    crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
                let command = change(app, &host, Some(ReasoningEffort::Ultra));
                app.remote_write(&host, "failed", command, cx).unwrap();
                if later {
                    app.session_mut(2).unwrap().reasoning_effort = ReasoningEffort::Low;
                }
                app.persistence.flush();
                app.poll_remote(window, cx);
                assert_eq!(
                    app.session(2).unwrap().reasoning_effort,
                    if later {
                        ReasoningEffort::Low
                    } else {
                        ReasoningEffort::Default
                    }
                );
                assert_eq!(app.session(2).unwrap().model.as_deref(), Some("gpt-5"));
            }
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn reasoning_resolves_service_defaults_aliases_and_unknown_models(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-reasoning-services");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|_, cx| app.update(cx, |app, _| {
        app.store.providers.push(serde_json::from_value(json!({
            "id":"effort-service", "name":"Service", "engine":"Claude", "base_url":"https://example.invalid", "api_key_env":"PRIVATE_CREDENTIAL",
            "models":["unknown-model"], "claude_models":{"default_model":"claude-sonnet-4-6","roles":{"opus":{"model":"claude-opus-4-7"}}}
        })).unwrap());
        let channel = ModelChannel::Provider("effort-service".into());
        let session = app.session(2).unwrap();
        assert!(app.remote_reasoning(session, &channel, None).levels.contains(&ReasoningEffort::Max));
        assert!(app.remote_reasoning(session, &channel, Some("opus[1M]")).levels.contains(&ReasoningEffort::Xhigh));
        assert!(app.remote_reasoning(session, &channel, Some("unknown-model")).levels.is_empty());
        let session = app.session_mut(2).unwrap();
        session.channel = channel.clone(); session.model = Some("unknown-model".into());
        session.reasoning_effort = ReasoningEffort::High;
        let projection = app.remote_models(&host, 2).unwrap();
        assert_eq!(projection["reasoning_effort"], "default");
        assert!(!projection.to_string().contains("PRIVATE_CREDENTIAL"));
        assert!(!projection.to_string().contains("example.invalid"));
        let parsed = remote::client::models::Catalog::parse(projection, "2").unwrap();
        assert_eq!(parsed.reasoning_for(&channel, Some("unknown-model")).unwrap().choices(), [ReasoningEffort::Default]);
        app.session_mut(2).unwrap().provider = Provider::OpenCode;
        assert!(app.remote_reasoning(app.session(2).unwrap(), &ModelChannel::Cli, Some("gpt-5")).levels.is_empty());
    }));
    host.stop();
}

#[gpui_kit::test]
fn remote_catalog_reports_registered_questions_and_model_efforts(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-catalog-capabilities");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|_, cx| {
        app.update(cx, |app, _| {
            prepare(app);
            app.catalogs
                .get_mut(&Provider::Codex)
                .unwrap()
                .models
                .push(models::ModelOption {
                    id: "gpt-5".into(),
                    label: "GPT-5".into(),
                    note: String::new(),
                    context_window: None,
                });
            let catalog = app
                .remote_catalog(&host, &WorkspaceScope::All {}, true)
                .unwrap();
            let engines = catalog["engines"].as_array().unwrap();
            let codex = engines
                .iter()
                .find(|engine| engine["id"] == "codex")
                .unwrap();
            let gpt5 = codex["models"]
                .as_array()
                .unwrap()
                .iter()
                .find(|model| model["id"] == "gpt-5")
                .unwrap();
            assert_eq!(gpt5["efforts"], json!(["none", "low", "ultra"]));
            assert_eq!(codex["question_kinds"], json!(["user_input"]));
            assert_eq!(
                engines
                    .iter()
                    .find(|engine| engine["id"] == "gemini")
                    .unwrap()["question_kinds"],
                json!([])
            );
            for provider in Provider::ALL {
                let engine = engines
                    .iter()
                    .find(|engine| engine["id"] == engine_id(provider))
                    .unwrap();
                let capabilities = &provider.descriptor().capabilities;
                assert_eq!(engine["enabled"], true);
                assert_eq!(engine["model_services"], capabilities.model_services);
                assert_eq!(engine["question_kinds"], json!(capabilities.question_kinds));
            }
        });
    });
    host.stop();
}
