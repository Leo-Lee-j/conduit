use super::ConduitApp;
use crate::{
    ccs::{CcsCatalog, CcsProvider},
    domain::{Provider, Workspace},
    models::{ModelCatalog, ModelOption},
    providers::{ModelChannel, ModelProvider, RuntimeRoute, credentials},
    store::Store,
};
use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

fn cached_store() -> Store {
    let mut store = Store {
        ccs_catalog: Some(CcsCatalog::default()),
        ..Default::default()
    };
    for engine in [Provider::Claude, Provider::Codex] {
        store.cache_model_catalog(
            engine,
            ModelCatalog {
                current: Some("cached-default".into()),
                models: vec![
                    ModelOption {
                        id: "cached-default".into(),
                        label: "Cached default".into(),
                        note: "Imported model".into(),
                        context_window: Some(256_000),
                    },
                    ModelOption {
                        id: "cached-secondary".into(),
                        label: "Cached secondary".into(),
                        note: String::new(),
                        context_window: Some(1_000_000),
                    },
                ],
                ..Default::default()
            },
        );
    }
    store
}

fn restart(cx: &mut TestAppContext, store: Store) -> (Entity<ConduitApp>, &mut VisualTestContext) {
    let path = Store::path();
    store.save_to(&path).unwrap();
    let restored = Store::load_from(&path).unwrap();
    cx.update(gpui_kit::init);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let output = slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let mut app = ConduitApp::coding_fixture(window, cx, Ok(restored), false, false);
            app.startup = None;
            app.writable = false;
            // Opening settings also discovers OpenCode models; keep this fixture
            // independent of installed CLIs while exercising the real settings path.
            app.opencode_catalogs.insert(
                app.selected_workspace_path()
                    .unwrap_or_else(std::env::temp_dir),
                ModelCatalog {
                    fetched_at: Some(std::time::SystemTime::now()),
                    ..Default::default()
                },
            );
            app
        });
        *output.borrow_mut() = Some(app.clone());
        gpui_kit::component::Root::new(app, window, cx)
    });
    let app = slot.borrow().as_ref().unwrap().clone();
    (app, cx)
}

#[gpui_kit::test]
fn cached_cli_models_survive_app_start_settings_and_new_sessions(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let store = cached_store();
    let expected = store.cli_model_catalogs[&Provider::Codex].models.clone();
    let (app, cx) = restart(cx, store);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            for engine in [Provider::Claude, Provider::Codex] {
                assert_eq!(app.channel_models(engine, &ModelChannel::Cli).1, expected);
            }
            app.open_settings(window, cx);
            assert!(app.settings_ui.open);
            assert!(!app.connection_settings.syncing);
            for engine in [Provider::Claude, Provider::Codex] {
                assert_eq!(app.channel_models(engine, &ModelChannel::Cli).1, expected);
                let session = app.prepare_session_with_defaults(engine, false);
                assert_eq!(session.model.as_deref(), Some("cached-default"));
                assert_eq!(app.channel_models(engine, &ModelChannel::Cli).1, expected);
            }
            assert!(app.store.providers.is_empty());
        });
    });
}

#[gpui_kit::test]
fn cached_ccs_routes_survive_app_start_and_opening_settings(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let mut store = cached_store();
    let mut catalog = CcsCatalog {
        database_path: Store::path().with_extension("missing-ccs.db"),
        ..Default::default()
    };
    let mut expected_routes = Vec::new();
    for (index, engine) in [Provider::Claude, Provider::Codex].into_iter().enumerate() {
        let id = ModelProvider::ccs_id(engine, "cached-service");
        let mut route = RuntimeRoute::endpoint(
            engine,
            "Cached service",
            "https://cached.invalid/v1",
            Some("cached-secret".into()),
        );
        route.default_model = Some("cached-default".into());
        catalog.protected_routes.insert(
            id.clone(),
            credentials::protect(&serde_json::to_string(&route).unwrap()).unwrap(),
        );
        catalog.providers.push(CcsProvider {
            provider: engine,
            name: "Cached service".into(),
            id: "cached-service".into(),
            current: true,
            models: store.cli_model_catalogs[&engine].models.clone(),
            base_url: "https://cached.invalid/v1".into(),
        });
        let mut session = super::tests::session();
        session.id = index as u64 + 1;
        session.provider = engine;
        session.channel = ModelChannel::Provider(id);
        session.model = route.default_model.clone();
        session.native_id = Some(format!("cached-thread-{index}"));
        expected_routes.push((session.id, serde_json::to_value(route).unwrap()));
        store.workspaces.push(Workspace {
            path: Store::path().with_file_name(format!("workspace-{index}")),
            sessions: vec![session],
        });
    }
    assert!(!catalog.database_path.exists());
    store.sync_ccs_providers(&catalog);
    let expected_catalog = serde_json::to_value(&catalog).unwrap();
    let expected_providers = serde_json::to_value(&store.providers).unwrap();
    let (app, cx) = restart(cx, store);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            for open_settings in [false, true] {
                if open_settings {
                    app.open_settings(window, cx);
                    assert!(app.settings_ui.open);
                }
                assert!(!app.connection_settings.syncing);
                assert!(
                    serde_json::to_value(&app.ccs).unwrap() == expected_catalog,
                    "startup and opening settings must reuse the saved CCS catalog"
                );
                assert!(
                    serde_json::to_value(&app.store.providers).unwrap() == expected_providers,
                    "startup and opening settings must preserve imported services"
                );
                for (id, expected) in &expected_routes {
                    assert!(
                        serde_json::to_value(app.session_route(*id).unwrap()).unwrap() == *expected,
                        "existing sessions must retain their saved route and credentials"
                    );
                }
            }
        });
    });
}
