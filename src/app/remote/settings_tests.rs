use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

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
