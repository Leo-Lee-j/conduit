//! Transfer a CCS snapshot into the local editor without losing route options.
use super::{ModelProvider, Provider, ProviderSource, RuntimeRoute, claude, credentials};
use anyhow::Result;
use std::path::Path;

impl ModelProvider {
    /// Prepare a draft only; the caller persists the transfer after an explicit save.
    pub fn into_local(mut self, database: &Path) -> Result<Self> {
        if self.source.is_local() {
            return Ok(self);
        }
        let mut options = self.runtime_route(database)?;
        // Legacy imports resolve the live route once; its endpoint may be newer
        // than the catalog metadata saved by an older application version.
        let endpoint = match self.engine {
            Provider::Claude => options.env.get("ANTHROPIC_BASE_URL").map(String::as_str),
            Provider::Gemini => options
                .env
                .get("GOOGLE_GEMINI_BASE_URL")
                .map(String::as_str),
            Provider::Codex => options
                .config
                .get("model_providers")
                .and_then(|providers| providers.pointer("/conduit/base_url"))
                .and_then(serde_json::Value::as_str),
            _ => None,
        };
        if let Some(endpoint) = endpoint {
            self.base_url = endpoint.to_owned();
        }
        let key = match self.engine {
            Provider::Claude => options.env.remove("ANTHROPIC_AUTH_TOKEN"),
            Provider::Codex => options.env.remove("CONDUIT_PROVIDER_API_KEY"),
            Provider::Gemini => options.env.remove("GEMINI_API_KEY"),
            _ => None,
        };
        self.protected_api_key = key
            .filter(|key| !key.is_empty())
            .map(|key| credentials::protect(&key))
            .transpose()?;
        self.api_key_env.clear();

        let default_model = options.default_model.take().unwrap_or_default();
        if !default_model.is_empty() {
            self.models.retain(|model| model != &default_model);
            self.models.insert(0, default_model.clone());
        }
        match self.engine {
            Provider::Gemini => {
                options.config.remove("gemini_service");
                // All Gemini route fields are reconstructed from the editable service.
                options.env.clear();
            }
            Provider::Claude => {
                let mut mapping = claude::ClaudeModels {
                    default_model,
                    ..Default::default()
                };
                for role in claude::Role::ALL {
                    let model = options.env.remove(role.env()).unwrap_or_default();
                    let display_name = options
                        .env
                        .remove(&format!("{}_NAME", role.env()))
                        .unwrap_or_default();
                    if !model.is_empty() {
                        mapping.roles.insert(
                            role,
                            claude::Mapping {
                                model,
                                display_name,
                            },
                        );
                    }
                }
                self.claude_models = Some(mapping);
                for name in [
                    "ANTHROPIC_BASE_URL",
                    "ANTHROPIC_API_KEY",
                    "CLAUDE_CODE_OAUTH_TOKEN",
                    "ANTHROPIC_MODEL",
                    "ANTHROPIC_SMALL_FAST_MODEL",
                    "CLAUDE_CODE_USE_BEDROCK",
                    "CLAUDE_CODE_USE_VERTEX",
                    "CLAUDE_CODE_USE_FOUNDRY",
                ] {
                    options.env.remove(name);
                }
            }
            Provider::Codex => {
                options.config.remove("model_provider");
                if let Some(provider) = options
                    .config
                    .get_mut("model_providers")
                    .and_then(|providers| providers.get_mut("conduit"))
                    .and_then(serde_json::Value::as_object_mut)
                {
                    for field in ["name", "base_url", "env_key", "requires_openai_auth"] {
                        provider.remove(field);
                    }
                }
            }
            _ => {}
        }
        self.source = ProviderSource::LocalImport {
            protected_options: credentials::protect(&serde_json::to_string(&options)?)?,
        };
        Ok(self)
    }

    pub(super) fn apply_imported_options(&self, route: &mut RuntimeRoute) -> Result<()> {
        let ProviderSource::LocalImport { protected_options } = &self.source else {
            return Ok(());
        };
        let mut options: RuntimeRoute =
            serde_json::from_str(&credentials::unprotect(protected_options)?)?;
        // Managed endpoint, credentials and model fields were removed at transfer time.
        // Keep the remaining headers, query parameters, retries and Claude extras.
        if let Some(providers) = options.config.remove("model_providers")
            && let Some(extra) = providers
                .get("conduit")
                .and_then(serde_json::Value::as_object)
            && let Some(provider) = route
                .config
                .get_mut("model_providers")
                .and_then(|providers| providers.get_mut("conduit"))
                .and_then(serde_json::Value::as_object_mut)
        {
            provider.extend(extra.clone());
        }
        route.config.extend(options.config);
        route.env.extend(options.env);
        route.acp_variant = options.acp_variant;
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{
        ccs::{CcsCatalog, CcsProvider},
        store::Store,
    };
    use serde_json::json;

    fn imported(engine: Provider, route: &RuntimeRoute) -> ModelProvider {
        ModelProvider {
            id: ModelProvider::ccs_id(engine, "external"),
            name: "Imported service".into(),
            engine,
            base_url: "https://old.invalid/v1".into(),
            api_key_env: String::new(),
            protected_api_key: None,
            models: vec!["secondary".into(), "original".into()],
            source: ProviderSource::Ccs {
                id: "external".into(),
                protected_route: Some(
                    credentials::protect(&serde_json::to_string(route).unwrap()).unwrap(),
                ),
            },
            model_metadata: vec![],
            claude_models: None,
        }
    }

    #[test]
    fn local_ccs_gemini_edits_replace_credentials_endpoint_and_default_model() {
        let mut route = RuntimeRoute::endpoint(
            Provider::Gemini,
            "CCS",
            "https://old.invalid",
            Some("old-gemini-key".into()),
        );
        route.default_model = Some("gemini-original".into());
        let missing = Path::new("missing-gemini-ccs.db");
        let mut local = imported(Provider::Gemini, &route)
            .into_local(missing)
            .unwrap();
        assert_eq!(local.models[0], "gemini-original");
        assert_eq!(local.base_url, "https://old.invalid");
        local.protected_api_key = Some(credentials::protect("new-gemini-key").unwrap());
        local.base_url = "https://new.invalid".into();
        local.models = vec!["gemini-new".into()];
        let stored = serde_json::to_string(&local).unwrap();
        assert!(!stored.contains("old-gemini-key") && !stored.contains("new-gemini-key"));
        let restored: ModelProvider = serde_json::from_str(&stored).unwrap();
        let actual = restored.runtime_route(missing).unwrap();
        assert!(actual.gemini_service());
        assert_eq!(actual.env["GOOGLE_GEMINI_BASE_URL"], "https://new.invalid");
        assert_eq!(actual.env["GEMINI_API_KEY"], "new-gemini-key");
        assert_eq!(actual.default_model.as_deref(), Some("gemini-new"));
    }

    #[test]
    fn local_ccs_codex_edits_keep_options_without_old_credentials_or_database() {
        let mut route = RuntimeRoute::endpoint(
            Provider::Codex,
            "Imported service",
            "https://old.invalid/v1",
            Some("original-secret".into()),
        );
        route.default_model = Some("original".into());
        let endpoint = &mut route.config.get_mut("model_providers").unwrap()["conduit"];
        endpoint["http_headers"] = json!({"x-private": "header-secret"});
        endpoint["env_http_headers"] = json!({"x-env": "EXTRA_HEADER"});
        endpoint["query_params"] = json!({"version": "test"});
        endpoint["stream_idle_timeout_ms"] = json!(42000);
        let missing = Path::new("missing-ccs-local-edit.db");
        let mut original = imported(Provider::Codex, &route);
        original.base_url = "https://stale-catalog.invalid/v1".into();
        let mut local = original.clone().into_local(missing).unwrap();
        assert_eq!(local.id, original.id);
        assert_eq!(local.models[0], "original");
        assert!(
            serde_json::to_value(local.runtime_route(missing).unwrap()).unwrap()
                == serde_json::to_value(&route).unwrap()
        );
        local.name = "Local service".into();
        local.base_url = "https://local.invalid/v1".into();
        local.models = vec!["local-model".into()];
        local.protected_api_key = Some(credentials::protect("replacement-secret").unwrap());
        let json = serde_json::to_string(&local).unwrap();
        for secret in ["original-secret", "replacement-secret", "header-secret"] {
            assert!(!json.contains(secret));
        }
        let mut restored: ModelProvider = serde_json::from_str(&json).unwrap();
        let actual = restored.runtime_route(missing).unwrap();
        assert!(actual.env["CONDUIT_PROVIDER_API_KEY"] == "replacement-secret");
        assert_eq!(actual.default_model.as_deref(), Some("local-model"));
        let endpoint = &actual.config["model_providers"]["conduit"];
        assert_eq!(endpoint["base_url"], "https://local.invalid/v1");
        assert_eq!(endpoint["name"], "Local service");
        assert!(endpoint["http_headers"]["x-private"] == "header-secret");
        assert_eq!(endpoint["env_http_headers"]["x-env"], "EXTRA_HEADER");
        assert_eq!(endpoint["query_params"]["version"], "test");
        assert_eq!(endpoint["stream_idle_timeout_ms"], 42000);
        restored.protected_api_key = None;
        let cleared = restored.runtime_route(missing).unwrap();
        assert!(!cleared.env.contains_key("CONDUIT_PROVIDER_API_KEY"));
        assert!(
            cleared.config["model_providers"]["conduit"]
                .get("env_key")
                .is_none()
        );
        let ProviderSource::LocalImport { protected_options } = &restored.source else {
            panic!("expected local import")
        };
        assert!(
            !credentials::unprotect(protected_options)
                .unwrap()
                .contains("original-secret")
        );
        assert!(
            serde_json::to_value(restored.clone().into_local(missing).unwrap()).unwrap()
                == serde_json::to_value(restored).unwrap()
        );
    }

    #[test]
    fn local_ccs_claude_edits_preserve_and_update_role_mappings() {
        use claude::{Mapping, Role};
        let mut route = RuntimeRoute::endpoint(
            Provider::Claude,
            "CCS",
            "https://old.invalid/v1",
            Some("original-secret".into()),
        );
        route.default_model = Some("original".into());
        route
            .env
            .insert(Role::Sonnet.env().into(), "sonnet-upstream[1M]".into());
        route.env.insert(
            "ANTHROPIC_DEFAULT_SONNET_MODEL_NAME".into(),
            "Everyday".into(),
        );
        route
            .env
            .insert(Role::Subagent.env().into(), "worker-model".into());
        route
            .env
            .insert("ANTHROPIC_REASONING_MODEL".into(), "reasoning-model".into());
        let missing = Path::new("missing-ccs-local-edit.db");
        let mut local = imported(Provider::Claude, &route)
            .into_local(missing)
            .unwrap();
        let mapping = local.claude_models.as_mut().unwrap();
        assert_eq!(mapping.default_model, "original");
        assert_eq!(mapping.roles[&Role::Sonnet].model, "sonnet-upstream[1M]");
        assert_eq!(mapping.roles[&Role::Sonnet].display_name, "Everyday");
        assert_eq!(mapping.roles[&Role::Subagent].model, "worker-model");
        mapping.default_model = "local-default".into();
        mapping.roles.insert(
            Role::Sonnet,
            Mapping {
                model: "local-sonnet".into(),
                display_name: "Local".into(),
            },
        );
        mapping.roles.remove(&Role::Subagent);
        local.base_url = "https://local.invalid".into();
        local.protected_api_key = None;
        let restored: ModelProvider =
            serde_json::from_str(&serde_json::to_string(&local).unwrap()).unwrap();
        let actual = restored.runtime_route(missing).unwrap();
        assert_eq!(actual.env["ANTHROPIC_BASE_URL"], "https://local.invalid");
        assert_eq!(actual.env[Role::Sonnet.env()], "local-sonnet");
        assert_eq!(actual.env[Role::Subagent.env()], "");
        assert_eq!(actual.env["ANTHROPIC_REASONING_MODEL"], "reasoning-model");
        assert!(actual.env["ANTHROPIC_AUTH_TOKEN"].is_empty());
        assert_eq!(actual.default_model.as_deref(), Some("local-default"));
    }

    #[test]
    fn local_ccs_service_survives_refresh_removal_and_restart() {
        let path = std::env::temp_dir().join(format!(
            "conduit-local-import-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, []).unwrap();
        let route = RuntimeRoute::endpoint(
            Provider::Codex,
            "CCS",
            "https://old.invalid/v1",
            Some("import-secret".into()),
        );
        let original = imported(Provider::Codex, &route);
        let mut local = original.clone().into_local(&path).unwrap();
        local.models = vec!["local-model".into()];
        local.base_url = "https://local.invalid/v1".into();
        let mut store = Store {
            providers: vec![local.clone()],
            ..Default::default()
        };
        let mut catalog = CcsCatalog {
            database_path: path.clone(),
            providers: vec![CcsProvider {
                provider: Provider::Codex,
                id: "external".into(),
                name: "Changed externally".into(),
                current: true,
                models: vec![],
                base_url: "https://external.invalid/v1".into(),
            }],
            ..Default::default()
        };
        store.refresh_ccs_providers(&catalog);
        assert_eq!(store.providers.len(), 1);
        assert!(
            serde_json::to_value(&store.providers[0]).unwrap()
                == serde_json::to_value(&local).unwrap()
        );
        catalog.providers.clear();
        store.refresh_ccs_providers(&catalog);
        assert_eq!(
            store.providers.len(),
            1,
            "CCS removal must not delete a local import"
        );
        std::fs::remove_file(&path).unwrap();
        let mut restored: Store =
            serde_json::from_str(&serde_json::to_string(&store).unwrap()).unwrap();
        restored.load_ccs_catalog();
        let actual = restored.providers[0].runtime_route(&path).unwrap();
        assert_eq!(actual.default_model.as_deref(), Some("local-model"));
        assert_eq!(
            actual.config["model_providers"]["conduit"]["base_url"],
            "https://local.invalid/v1"
        );
        assert!(actual.env["CONDUIT_PROVIDER_API_KEY"] == "import-secret");
    }
}
