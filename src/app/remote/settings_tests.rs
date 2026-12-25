use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

fn remote_model_service() -> crate::providers::ModelProvider {
    crate::providers::ModelProvider {
        id: "remote-default-test".into(),
        name: "Test proxy".into(),
        engine: crate::domain::Provider::Codex,
        base_url: "https://proxy.invalid/v1".into(),
        api_key_env: "PROXY_KEY".into(),
        protected_api_key: Some("protected-test-secret".into()),
        models: vec!["model-a".into()],
        source: crate::providers::ProviderSource::Local,
        model_metadata: vec![],
        claude_models: None,
    }
}

fn settings(app: &ConduitApp) -> remote::settings::Settings {
    remote::settings::Settings {
        language: app.store.ui.language.as_str().to_owned(),
        auto_rename: app.store.ui.auto_rename,
        default_session_permission: app.store.ui.default_session_permission,
    }
}

fn changed_patch(before: &remote::settings::Settings) -> remote::settings::SettingsPatch {
    remote::settings::SettingsPatch {
        language: Some(
            if before.language == "en" {
                "zh-CN"
            } else {
                "en"
            }
            .into(),
        ),
        auto_rename: Some(!before.auto_rename),
        default_session_permission: Some(
            if before.default_session_permission == PermissionLevel::FullAccess {
                PermissionLevel::ReadOnly
            } else {
                PermissionLevel::FullAccess
            },
        ),
    }
}

#[gpui_kit::test]
fn remote_settings_wait_for_the_desktop_save_receipt(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-settings-save");
    let (host, _) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let before = settings(app);
            let patch = changed_patch(&before);
            let expected = (
                patch.language.as_ref().unwrap().clone(),
                patch.auto_rename.unwrap(),
                patch.default_session_permission.unwrap(),
            );
            let (saved, persisted) = std::sync::mpsc::channel();
            app.persistence = crate::persistence::Persistence::with_writer(move |store| {
                saved
                    .send((
                        store.ui.language.as_str().to_owned(),
                        store.ui.auto_rename,
                        store.ui.default_session_permission,
                    ))
                    .map_err(|_| "test receiver exited".to_owned())
            });
            assert!(
                app.remote_set_settings(
                    &host,
                    "settings-save",
                    &settings_version(&host, &before),
                    patch,
                    window,
                    cx,
                )
                .unwrap()
                .is_none()
            );
            assert_eq!(app.remote.pending.len(), 1);
            assert_ne!(settings(app), before);
            app.persistence.flush();
            assert_eq!(persisted.recv().unwrap(), expected);
            app.poll_remote(window, cx);
            assert!(app.remote.pending.is_empty());
        });
    });
    host.stop();
}

#[gpui_kit::test]
fn failed_remote_settings_save_rolls_back_without_overwriting_a_later_choice(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-settings-rollback");
    let (host, _) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.store.ui.language = "zh-CN".to_owned().into();
            app.store.ui.auto_rename = true;
            app.store.ui.default_session_permission = PermissionLevel::WorkspaceWrite;
            app.pending_permission = PermissionLevel::WorkspaceWrite;
            app.persistence =
                crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
            let before = settings(app);
            let patch = remote::settings::SettingsPatch {
                language: Some("en".into()),
                auto_rename: Some(false),
                default_session_permission: Some(PermissionLevel::FullAccess),
            };
            app.remote_set_settings(
                &host,
                "settings-failure",
                &settings_version(&host, &before),
                patch,
                window,
                cx,
            )
            .unwrap();
            app.store.ui.default_session_permission = PermissionLevel::ReadOnly;
            app.pending_permission = PermissionLevel::ReadOnly;
            app.persistence.flush();
            app.poll_remote(window, cx);
            assert_eq!(app.store.ui.language.as_str(), before.language);
            assert_eq!(app.store.ui.auto_rename, before.auto_rename);
            assert_eq!(
                app.store.ui.default_session_permission,
                PermissionLevel::ReadOnly
            );
            assert_eq!(app.pending_permission, PermissionLevel::ReadOnly);
            assert!(app.remote.pending.is_empty());
        });
    });
    host.stop();
}

#[gpui_kit::test]
fn remote_session_defaults_validate_choices_and_wait_for_the_save_receipt(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-session-defaults");
    let (host, _) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.store.providers.clear();
            app.store.providers.push(remote_model_service());
            let before = app.remote_session_defaults(&host, Provider::Codex).unwrap();
            let json = serde_json::to_string(&before).unwrap();
            assert!(json.contains("model-a"));
            assert!(json.contains("Test proxy"));
            assert!(!json.contains("proxy.invalid"));
            assert!(!json.contains("protected-test-secret"));

            let unknown = remote::settings::DefaultsPatch {
                channel: remote::settings::DefaultChannelId::Provider {
                    provider_id: "remote-default-test".into(),
                },
                model: Some("not-configured".into()),
            };
            assert_eq!(
                app.remote_set_session_defaults(
                    &host,
                    "invalid-default-model",
                    Provider::Codex,
                    &before.version,
                    unknown,
                    cx,
                )
                .unwrap_err()
                .http_status,
                422
            );

            let defaults = app.remote_session_defaults(&host, Provider::Codex).unwrap();
            let patch = remote::settings::DefaultsPatch {
                channel: remote::settings::DefaultChannelId::Provider {
                    provider_id: "remote-default-test".into(),
                },
                model: Some("model-a".into()),
            };
            let (saved, persisted) = std::sync::mpsc::channel();
            app.persistence = crate::persistence::Persistence::with_writer(move |store| {
                let defaults = store.session_defaults.get(&Provider::Codex).unwrap();
                saved
                    .send((defaults.channel.clone(), defaults.model.clone()))
                    .map_err(|_| "test receiver exited".to_owned())
            });
            assert!(
                app.remote_set_session_defaults(
                    &host,
                    "save-default-model",
                    Provider::Codex,
                    &defaults.version,
                    patch,
                    cx,
                )
                .unwrap()
                .is_none()
            );
            assert_eq!(app.remote.pending.len(), 1);
            app.persistence.flush();
            assert_eq!(
                persisted.recv().unwrap(),
                (
                    ModelChannel::Provider("remote-default-test".into()),
                    Some("model-a".into())
                )
            );
            app.poll_remote(window, cx);
            assert!(app.remote.pending.is_empty());
            let after = app.remote_session_defaults(&host, Provider::Codex).unwrap();
            assert_ne!(after.version, defaults.version);
            assert_eq!(after.model.as_deref(), Some("model-a"));
            assert_eq!(
                app.remote_set_session_defaults(
                    &host,
                    "stale-default-model",
                    Provider::Codex,
                    &defaults.version,
                    remote::settings::DefaultsPatch {
                        channel: remote::settings::DefaultChannelId::Cli {},
                        model: None,
                    },
                    cx,
                )
                .unwrap_err()
                .http_status,
                412
            );
        });
    });
    host.stop();
}

#[gpui_kit::test]
fn failed_remote_session_defaults_save_preserves_a_later_desktop_choice(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-session-defaults-rollback");
    let (host, _) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.store.providers.clear();
            app.store.providers.push(remote_model_service());
            app.persistence =
                crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
            let before = app.remote_session_defaults(&host, Provider::Codex).unwrap();
            app.remote_set_session_defaults(
                &host,
                "failed-default-model",
                Provider::Codex,
                &before.version,
                remote::settings::DefaultsPatch {
                    channel: remote::settings::DefaultChannelId::Provider {
                        provider_id: "remote-default-test".into(),
                    },
                    model: Some("model-a".into()),
                },
                cx,
            )
            .unwrap();
            app.store.session_defaults.insert(
                Provider::Codex,
                crate::store::SessionDefaults {
                    channel: ModelChannel::Cli,
                    model: None,
                },
            );
            app.persistence.flush();
            app.poll_remote(window, cx);
            assert!(app.remote.pending.is_empty());
            let current = app.store.session_defaults.get(&Provider::Codex).unwrap();
            assert_eq!(current.channel, ModelChannel::Cli);
            assert!(current.model.is_none());
        });
    });
    host.stop();
}

#[gpui_kit::test]
fn remote_model_service_projection_hides_credentials_and_waits_for_save(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-model-service-save");
    let (host, _) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.store.providers.clear();
            app.store.providers.push(remote_model_service());
            let projected = app
                .remote_scoped_read(
                    &host,
                    &WorkspaceScope::All {},
                    Read::Provider("remote-default-test".into()),
                    cx,
                )
                .unwrap();
            let projected = serde_json::to_string(&projected).unwrap();
            assert!(projected.contains("Test proxy"));
            assert!(projected.contains("proxy.invalid"));
            assert!(projected.contains("stored"));
            assert!(!projected.contains("protected-test-secret"));
            assert!(!projected.contains("protected_api_key"));

            let before = app.store.providers[0].clone();
            let expected_version = model_service_version(&host, &before);
            let (saved, persisted) = std::sync::mpsc::channel();
            app.persistence = crate::persistence::Persistence::with_writer(move |store| {
                saved
                    .send((
                        store.providers[0].name.clone(),
                        store.providers[0].protected_api_key.clone(),
                    ))
                    .map_err(|_| "test receiver exited".to_owned())
            });
            assert!(
                app.remote_patch_model_service(
                    &host,
                    "provider-update",
                    &before.id,
                    &expected_version,
                    remote::settings::ProviderPatch {
                        name: Some("Updated proxy".into()),
                        base_url: None,
                        models: None,
                        credential: Some(remote::settings::CredentialWrite::Keep {}),
                    },
                    cx,
                )
                .unwrap()
                .is_none()
            );
            assert_eq!(app.remote.pending.len(), 1);
            app.persistence.flush();
            assert_eq!(
                persisted.recv().unwrap(),
                ("Updated proxy".into(), before.protected_api_key.clone())
            );
            app.poll_remote(window, cx);
            assert!(app.remote.pending.is_empty());
            let after = app.store.providers[0].clone();
            assert_ne!(model_service_version(&host, &after), expected_version);
            assert_eq!(after.protected_api_key, before.protected_api_key);
            assert_eq!(
                app.remote_patch_model_service(
                    &host,
                    "provider-stale",
                    &before.id,
                    &expected_version,
                    remote::settings::ProviderPatch {
                        name: Some("Stale proxy".into()),
                        base_url: None,
                        models: None,
                        credential: None,
                    },
                    cx,
                )
                .unwrap_err()
                .http_status,
                412
            );
        });
    });
    host.stop();
}

#[gpui_kit::test]
fn failed_remote_model_service_save_preserves_a_later_desktop_edit(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-model-service-rollback");
    let (host, _) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.store.providers.clear();
            app.store.providers.push(remote_model_service());
            app.persistence =
                crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
            let before = app.store.providers[0].clone();
            let version = model_service_version(&host, &before);
            app.remote_patch_model_service(
                &host,
                "provider-failure",
                &before.id,
                &version,
                remote::settings::ProviderPatch {
                    name: Some("Remote edit".into()),
                    base_url: None,
                    models: None,
                    credential: None,
                },
                cx,
            )
            .unwrap();
            app.store.providers[0].name = "Later desktop edit".into();
            app.persistence.flush();
            app.poll_remote(window, cx);
            assert!(app.remote.pending.is_empty());
            assert_eq!(app.store.providers[0].name, "Later desktop edit");
        });
    });
    host.stop();
}
