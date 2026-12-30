//! Per-session model routes. No global CLI or cc-switch configuration is changed.
use crate::domain::Provider;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub mod claude;
pub mod credentials;
pub mod discovery;
mod imported;

/// Only catalog changes invalidate the model panel; ordinary parent renders do not.
pub struct ProviderCatalogChanged;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelChannel {
    #[default]
    Cli,
    Ccs(String),
    #[serde(alias = "custom")]
    Provider(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningEffort {
    #[default]
    Default,
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Ultra,
}

impl ReasoningEffort {
    /// Preserve the CLI/model default until the user explicitly chooses a level.
    pub fn for_provider(_provider: Provider) -> Self {
        Self::Default
    }

    pub const ALL: [Self; 9] = [
        Self::Default,
        Self::None,
        Self::Minimal,
        Self::Low,
        Self::Medium,
        Self::High,
        Self::Xhigh,
        Self::Max,
        Self::Ultra,
    ];
    pub fn wire(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::None => Some("none"),
            Self::Minimal => Some("minimal"),
            Self::Low => Some("low"),
            Self::Medium => Some("medium"),
            Self::High => Some("high"),
            Self::Xhigh => Some("xhigh"),
            Self::Max => Some("max"),
            Self::Ultra => Some("ultra"),
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => conduit::i18n::text_static("model_picker.follow_default"),
            Self::None => conduit::i18n::text_static("providers.no_reasoning"),
            Self::Minimal => conduit::i18n::text_static("providers.minimal"),
            Self::Low => conduit::i18n::text_static("providers.low"),
            Self::Medium => conduit::i18n::text_static("providers.medium"),
            Self::High => conduit::i18n::text_static("providers.high"),
            Self::Xhigh => conduit::i18n::text_static("providers.extra_high"),
            Self::Max => conduit::i18n::text_static("providers.maximum"),
            Self::Ultra => "Ultra",
        }
    }
    pub fn from_wire(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|level| level.wire() == Some(value))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelProvider {
    pub id: String,
    pub name: String,
    pub engine: Provider,
    pub base_url: String,
    /// Name of an inherited environment variable, never the credential itself.
    pub api_key_env: String,
    /// Windows account protected ciphertext, never a plaintext credential.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protected_api_key: Option<String>,
    pub models: Vec<String>,
    /// Origin is metadata; all providers share one registry and picker.
    #[serde(default)]
    pub source: ProviderSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub model_metadata: Vec<crate::models::ModelOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_models: Option<claude::ClaudeModels>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderSource {
    #[default]
    Local,
    /// Locally managed import. Extra route options remain account-protected.
    LocalImport { protected_options: String },
    Ccs {
        id: String,
        /// Account-protected import snapshot, including credentials and headers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        protected_route: Option<String>,
    },
}

impl ProviderSource {
    pub fn is_local(&self) -> bool {
        !matches!(self, Self::Ccs { .. })
    }
}

impl ModelProvider {
    pub fn ccs_id(engine: Provider, id: &str) -> String {
        let engine = engine.descriptor().id;
        format!("ccs:{engine}:{id}")
    }

    pub fn catalog(&self) -> Vec<crate::models::ModelOption> {
        let mut catalog: Vec<_> = self
            .models
            .iter()
            .map(|id| {
                self.model_metadata
                    .iter()
                    .find(|m| m.id == *id)
                    .cloned()
                    .unwrap_or_else(|| crate::models::ModelOption {
                        id: id.clone(),
                        label: id.clone(),
                        note: String::new(),
                        context_window: None,
                    })
            })
            .collect();
        if self.engine == Provider::Claude
            && let Some(mapping) = &self.claude_models
        {
            mapping.extend_catalog(&mut catalog);
        }
        catalog
    }

    pub fn runtime_route(&self, database: &std::path::Path) -> Result<RuntimeRoute> {
        match &self.source {
            ProviderSource::Local | ProviderSource::LocalImport { .. } => self.route(),
            ProviderSource::Ccs {
                protected_route: Some(snapshot),
                ..
            } => Ok(serde_json::from_str(&credentials::unprotect(snapshot)?)?),
            // Compatibility for imports saved before route snapshots were introduced.
            ProviderSource::Ccs { id, .. } => crate::ccs::runtime_route(database, self.engine, id),
        }
    }
    pub fn validate(&self) -> Result<()> {
        if !self.engine.descriptor().capabilities.model_services {
            bail!(conduit::i18n::text(if self.engine == Provider::Qoder {
                "qoder.native_route"
            } else if self.engine == Provider::Gemini {
                "gemini.native_route"
            } else {
                "providers.opencode_uses_its_native_provider_configuration_configure"
            }));
        }
        if self.name.trim().is_empty() {
            bail!(conduit::i18n::text("providers.enter_a_provider_name"));
        }
        discovery::endpoint(&self.base_url)?;
        if !self.api_key_env.is_empty()
            && (!self
                .api_key_env
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
                || self.api_key_env.starts_with(|c: char| c.is_ascii_digit()))
        {
            bail!(conduit::i18n::text(
                "providers.api_key_environment_variable_names_may_contain"
            ));
        }
        if let Some(mapping) = &self.claude_models {
            mapping.validate()?;
        }
        if (self.models.is_empty() && self.claude_models.is_none())
            || self
                .models
                .iter()
                .any(|id| id.trim().is_empty() || id.contains('\0'))
        {
            bail!(conduit::i18n::text("providers.enter_at_least_one_model_id"));
        }
        Ok(())
    }

    pub fn route(&self) -> Result<RuntimeRoute> {
        self.validate()?;
        let key = self.api_key()?;
        let mut route = RuntimeRoute::endpoint(self.engine, &self.name, &self.base_url, key);
        route.default_model = self.models.first().cloned();
        if self.engine == Provider::Claude
            && let Some(mapping) = &self.claude_models
        {
            mapping.apply(&mut route);
        }
        self.apply_imported_options(&mut route)?;
        Ok(route)
    }

    pub fn api_key(&self) -> Result<Option<String>> {
        if let Some(protected) = &self.protected_api_key {
            credentials::unprotect(protected).map(Some)
        } else if self.api_key_env.is_empty() {
            Ok(None)
        } else {
            Ok(Some(
                std::env::var(&self.api_key_env)
                    .ok()
                    .filter(|v| !v.trim().is_empty())
                    .ok_or_else(|| {
                        anyhow::anyhow!(conduit::i18n::format(
                            "providers.set_environment_variable_and_restart_conduit_first",
                            &[("arg0", self.api_key_env.to_string())]
                        ))
                    })?,
            ))
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct RuntimeRoute {
    #[serde(skip)]
    pub image_references: Vec<std::path::PathBuf>,
    #[serde(skip)]
    pub design_server: Option<Value>,
    pub config: serde_json::Map<String, Value>,
    pub default_model: Option<String>,
    pub acp_variant: Option<String>,
    pub env: BTreeMap<String, String>,
}

impl RuntimeRoute {
    pub fn gemini_service(&self) -> bool {
        self.config.get("gemini_service").and_then(Value::as_bool) == Some(true)
    }

    pub fn endpoint(engine: Provider, name: &str, url: &str, key: Option<String>) -> Self {
        let url = discovery::runtime_base_url(url, engine);
        let mut route = Self::default();
        match engine {
            Provider::OpenCode | Provider::Qoder => {}
            Provider::Gemini => {
                route.config.insert("gemini_service".into(), json!(true));
                // Never fall back to another account's inherited authentication.
                for name in [
                    "GEMINI_API_KEY",
                    "GEMINI_MODEL",
                    "GOOGLE_API_KEY",
                    "GOOGLE_VERTEX_BASE_URL",
                    "GOOGLE_GENAI_USE_VERTEXAI",
                    "GOOGLE_GENAI_USE_GCA",
                    "GEMINI_CLI_USE_COMPUTE_ADC",
                    "GEMINI_CLI_AUTH_OVERRIDE",
                    "GEMINI_DEFAULT_AUTH_TYPE",
                    "CLOUD_SHELL",
                ] {
                    route.env.insert(name.into(), String::new());
                }
                route.env.insert("GOOGLE_GEMINI_BASE_URL".into(), url);
                if let Some(key) = key {
                    route.env.insert("GEMINI_API_KEY".into(), key);
                }
            }
            Provider::Claude => {
                route.env.insert("ANTHROPIC_BASE_URL".into(), url);
                route
                    .env
                    .insert("CLAUDE_CODE_USE_BEDROCK".into(), "0".into());
                route
                    .env
                    .insert("CLAUDE_CODE_USE_VERTEX".into(), "0".into());
                route
                    .env
                    .insert("CLAUDE_CODE_USE_FOUNDRY".into(), "0".into());
                // Keep credentials scoped to the child process.
                for name in [
                    "ANTHROPIC_AUTH_TOKEN",
                    "ANTHROPIC_API_KEY",
                    "CLAUDE_CODE_OAUTH_TOKEN",
                ] {
                    route.env.insert(name.into(), String::new());
                }
                if let Some(key) = key {
                    route.env.insert("ANTHROPIC_AUTH_TOKEN".into(), key);
                }
            }
            Provider::Codex => {
                let mut provider = json!({"name":name,"base_url":url,"wire_api":"responses","requires_openai_auth":false});
                if let Some(key) = key {
                    route.env.insert("CONDUIT_PROVIDER_API_KEY".into(), key);
                    provider["env_key"] = json!("CONDUIT_PROVIDER_API_KEY");
                }
                route
                    .config
                    .insert("model_provider".into(), json!("conduit"));
                route
                    .config
                    .insert("model_providers".into(), json!({"conduit":provider}));
            }
        }
        route
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn legacy_providers_load_and_protected_credentials_only_enter_runtime_environment() {
        let _locale = crate::test_support::chinese();
        let mut provider: ModelProvider = serde_json::from_value(json!({
            "id":"test", "name":"Test", "engine":"Codex", "base_url":"https://example.invalid/v1", "api_key_env":"", "models":["test-model"]
        })).unwrap();
        assert!(provider.protected_api_key.is_none());
        provider.protected_api_key = Some(credentials::protect("fixture-only-key").unwrap());
        let serialized = serde_json::to_string(&provider).unwrap();
        assert!(!serialized.contains("fixture-only-key"));
        let restored: ModelProvider = serde_json::from_str(&serialized).unwrap();
        let route = restored.route().unwrap();
        assert_eq!(route.env["CONDUIT_PROVIDER_API_KEY"], "fixture-only-key");
        assert_eq!(route.default_model.as_deref(), Some("test-model"));
        assert!(
            !serde_json::to_string(&route.config)
                .unwrap()
                .contains("fixture-only-key")
        );
    }
}
