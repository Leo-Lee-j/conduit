//! Read-only model catalogs from the local cc-switch database.
//!
//! Synchronization captures model metadata and account-protected route snapshots.
//! Imported services then run independently of cc-switch and its database.
use crate::{
    domain::Provider,
    models::{self, ModelOption},
};
use anyhow::Context;
use rusqlite::{Connection, OpenFlags};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct CcsProvider {
    pub provider: Provider,
    pub name: String,
    pub id: String,
    pub current: bool,
    pub models: Vec<ModelOption>,
    pub base_url: String,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CcsCatalog {
    pub database_path: PathBuf,
    pub providers: Vec<CcsProvider>,
    #[serde(skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub protected_routes: std::collections::HashMap<String, String>,
    pub error: Option<String>,
    pub note: Option<String>,
}

impl CcsCatalog {
    pub fn imported_providers(&self) -> impl Iterator<Item = crate::providers::ModelProvider> + '_ {
        self.providers
            .iter()
            .filter(|p| p.provider.descriptor().capabilities.model_services)
            .map(|p| crate::providers::ModelProvider {
                id: crate::providers::ModelProvider::ccs_id(p.provider, &p.id),
                name: p.name.clone(),
                engine: p.provider,
                base_url: p.base_url.clone(),
                api_key_env: String::new(),
                protected_api_key: None,
                models: p.models.iter().map(|m| m.id.clone()).collect(),
                source: crate::providers::ProviderSource::Ccs {
                    id: p.id.clone(),
                    protected_route: self
                        .protected_routes
                        .get(&crate::providers::ModelProvider::ccs_id(p.provider, &p.id))
                        .cloned(),
                },
                model_metadata: p.models.clone(),
                claude_models: None,
            })
    }
    pub fn current(&self, provider: Provider) -> Option<&CcsProvider> {
        self.providers
            .iter()
            .find(|entry| entry.provider == provider && entry.current)
    }
    #[cfg(test)]
    pub fn for_provider(&self, provider: Provider) -> impl Iterator<Item = &CcsProvider> {
        self.providers
            .iter()
            .filter(move |entry| entry.provider == provider)
    }
}

pub fn load() -> CcsCatalog {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else {
        return CcsCatalog {
            note: Some(
                conduit::i18n::text_static("ccs.unable_to_locate_the_user_directory_cc").into(),
            ),
            ..Default::default()
        };
    };
    load_from(&home.join(".cc-switch").join("cc-switch.db"))
}

/// Resolve only the explicitly selected route, without changing cc-switch's
/// current provider. Credentials stay in memory in the child process route.
pub fn runtime_route(
    path: &Path,
    engine: Provider,
    id: &str,
) -> anyhow::Result<crate::providers::RuntimeRoute> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.busy_timeout(Duration::from_millis(500))?;
    let app = match engine {
        Provider::Claude => "claude",
        Provider::Codex => "codex",
        Provider::OpenCode => "opencode",
        Provider::Qoder => "qoder",
        Provider::Gemini => "gemini",
    };
    let raw: String = connection
        .query_row(
            "SELECT settings_config FROM providers WHERE id = ?1 AND app_type = ?2",
            rusqlite::params![id, app],
            |row| row.get(0),
        )
        .context(conduit::i18n::text_static(
            "ccs.the_selected_ccs_provider_no_longer_exists",
        ))?;
    let settings: serde_json::Value = serde_json::from_str(&raw).map_err(|_| {
        anyhow::anyhow!(conduit::i18n::text(
            "ccs.invalid_ccs_provider_configuration"
        ))
    })?;
    route_from_settings(engine, &settings)
}

fn route_from_settings(
    engine: Provider,
    settings: &serde_json::Value,
) -> anyhow::Result<crate::providers::RuntimeRoute> {
    use crate::providers::RuntimeRoute;
    use anyhow::bail;
    match engine {
        Provider::Qoder => bail!(conduit::i18n::text("qoder.native_route")),
        Provider::Gemini => {
            let env = &settings["env"];
            let key = gemini_api_key(settings)
                .context(conduit::i18n::text_static("gemini.service_authentication"))?;
            let url = env["GOOGLE_GEMINI_BASE_URL"]
                .as_str()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or("https://generativelanguage.googleapis.com");
            crate::providers::discovery::endpoint(url)?;
            let mut route = RuntimeRoute::endpoint(engine, "CCS", url, Some(key.into()));
            route.default_model = gemini_model(settings).map(str::to_owned);
            Ok(route)
        }
        Provider::OpenCode => bail!(conduit::i18n::text(
            "ccs.ccs_routing_is_not_yet_supported_for"
        )),
        Provider::Claude => {
            let env = &settings["env"];
            let Some(url) = env["ANTHROPIC_BASE_URL"].as_str().filter(|v| !v.is_empty()) else {
                bail!(conduit::i18n::text("ccs.this_ccs_provider_has_no_base_url"));
            };
            let key = env["ANTHROPIC_AUTH_TOKEN"]
                .as_str()
                .or_else(|| env["ANTHROPIC_API_KEY"].as_str())
                .map(str::to_owned);
            let mut route = RuntimeRoute::endpoint(engine, "CCS", url, key);
            route.default_model = settings["model"]
                .as_str()
                .or_else(|| env["ANTHROPIC_MODEL"].as_str())
                .map(str::to_owned);
            for (name, value) in env.as_object().into_iter().flatten() {
                if (name.starts_with("ANTHROPIC_DEFAULT_")
                    || name == "CLAUDE_CODE_SUBAGENT_MODEL"
                    || name == "ANTHROPIC_REASONING_MODEL")
                    && let Some(value) = value.as_str()
                {
                    route.env.insert(name.clone(), value.into());
                }
            }
            Ok(route)
        }
        Provider::Codex => {
            let config = settings["config"].as_str().unwrap_or("");
            let config: toml::Value = config.parse().map_err(|_| {
                anyhow::anyhow!(conduit::i18n::text(
                    "ccs.ccs_codex_configuration_is_not_valid_toml"
                ))
            })?;
            let name = config
                .get("model_provider")
                .and_then(toml::Value::as_str)
                .context(conduit::i18n::text_static(
                    "ccs.this_ccs_provider_has_no_model_provider",
                ))?;
            let provider = config
                .get("model_providers")
                .and_then(|v| v.get(name))
                .context(conduit::i18n::text_static(
                    "ccs.ccs_provider_endpoint_definition_missing",
                ))?;
            let url = provider
                .get("base_url")
                .and_then(toml::Value::as_str)
                .context(conduit::i18n::text_static(
                    "ccs.ccs_provider_base_url_missing",
                ))?;
            let key = settings
                .pointer("/auth/OPENAI_API_KEY")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    provider
                        .get("env_key")
                        .and_then(toml::Value::as_str)
                        .and_then(|key| std::env::var(key).ok())
                });
            let mut route = RuntimeRoute::endpoint(engine, name, url, key);
            route.default_model = config
                .get("model")
                .and_then(toml::Value::as_str)
                .map(str::to_owned);
            let target = &mut route.config.get_mut("model_providers").unwrap()["conduit"];
            for field in [
                "wire_api",
                "http_headers",
                "env_http_headers",
                "query_params",
                "request_max_retries",
                "stream_max_retries",
                "stream_idle_timeout_ms",
            ] {
                if let Some(value) = provider.get(field) {
                    target[field] = serde_json::to_value(value)?;
                }
            }
            Ok(route)
        }
    }
}

pub fn load_from(path: &Path) -> CcsCatalog {
    let mut catalog = CcsCatalog {
        database_path: path.to_path_buf(),
        ..Default::default()
    };
    if !path.exists() {
        catalog.note =
            Some(conduit::i18n::text_static("ccs.cc_switch_database_not_found_showing_the").into());
        return catalog;
    }
    let connection = match Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Ok(connection) => connection,
        Err(error) => {
            catalog.error = Some(conduit::i18n::format(
                "ccs.unable_to_open_the_cc_switch_database",
                &[("error", format!("{}", error))],
            ));
            return catalog;
        }
    };
    if let Err(error) = connection.busy_timeout(Duration::from_millis(500)) {
        catalog.error = Some(conduit::i18n::format(
            "ccs.unable_to_set_cc_switch_read_timeout",
            &[("error", format!("{}", error))],
        ));
        return catalog;
    }
    let mut providers = match claude_providers(&connection) {
        Ok(providers) => providers,
        Err(error) => {
            catalog.error = Some(conduit::i18n::format(
                "ccs.failed_to_read_cc_switch_claude_models",
                &[("error", format!("{}", error))],
            ));
            return catalog;
        }
    };
    match codex_providers(&connection) {
        Ok(codex) => providers.extend(codex),
        Err(error) => {
            catalog.error = Some(conduit::i18n::format(
                "ccs.failed_to_read_cc_switch_codex_models",
                &[("error", format!("{}", error))],
            ));
            return catalog;
        }
    }
    match gemini_providers(&connection) {
        Ok((gemini, skipped)) => {
            providers.extend(gemini);
            if skipped {
                catalog.note = Some(conduit::i18n::text("ccs.gemini_api_key_only"));
            }
        }
        Err(_) => {
            catalog.error = Some(conduit::i18n::text(
                "ccs.invalid_ccs_provider_configuration",
            ));
            return catalog;
        }
    }
    if providers.is_empty() && catalog.note.is_none() {
        catalog.note =
            Some(conduit::i18n::text_static("ccs.no_claude_codex_models_to_list_in").into());
    }
    // Read each complete configuration once; persist secrets only as ciphertext.
    for provider in &mut providers {
        let app = match provider.provider {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::OpenCode => "opencode",
            Provider::Qoder => "qoder",
            Provider::Gemini => "gemini",
        };
        let raw: rusqlite::Result<String> = connection.query_row(
            "SELECT settings_config FROM providers WHERE id = ?1 AND app_type = ?2",
            rusqlite::params![provider.id, app],
            |row| row.get(0),
        );
        let settings = raw
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok());
        let endpoint = settings.as_ref().and_then(|settings| {
            if provider.provider == Provider::Claude {
                settings.pointer("/env/ANTHROPIC_BASE_URL")
            } else {
                settings.get("config")
            }
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
        });
        provider.base_url = match (provider.provider, endpoint) {
            (Provider::Claude, Some(url)) => url,
            (Provider::Codex, Some(config)) => config
                .parse::<toml::Value>()
                .ok()
                .and_then(|v| {
                    let name = v.get("model_provider")?.as_str()?;
                    v.get("model_providers")?
                        .get(name)?
                        .get("base_url")?
                        .as_str()
                        .map(str::to_owned)
                })
                .unwrap_or_default(),
            (Provider::Gemini, _) => settings
                .as_ref()
                .and_then(|s| s.pointer("/env/GOOGLE_GEMINI_BASE_URL"))
                .and_then(serde_json::Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .unwrap_or("https://generativelanguage.googleapis.com")
                .to_owned(),
            _ => String::new(),
        };
        if !provider.base_url.is_empty() {
            let snapshot = settings
                .as_ref()
                .context("Missing imported provider configuration")
                .and_then(|settings| route_from_settings(provider.provider, settings))
                .and_then(|route| Ok(serde_json::to_string(&route)?))
                .and_then(|json| crate::providers::credentials::protect(&json));
            match snapshot {
                Ok(snapshot) => {
                    catalog.protected_routes.insert(
                        crate::providers::ModelProvider::ccs_id(provider.provider, &provider.id),
                        snapshot,
                    );
                }
                Err(_) => {
                    // Do not publish a partial import or include secret-bearing input in errors.
                    catalog.error = Some(conduit::i18n::text(
                        "ccs.invalid_ccs_provider_configuration",
                    ));
                    return catalog;
                }
            }
        }
    }
    catalog.providers = providers;
    catalog
}

fn gemini_api_key(settings: &serde_json::Value) -> Option<&str> {
    let env = &settings["env"];
    if env["GOOGLE_GENAI_USE_VERTEXAI"]
        .as_str()
        .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
        || env["GOOGLE_GENAI_USE_VERTEXAI"].as_bool() == Some(true)
    {
        return None;
    }
    env["GEMINI_API_KEY"]
        .as_str()
        .filter(|key| !key.trim().is_empty() && !key.chars().any(char::is_control))
}

fn gemini_model(settings: &serde_json::Value) -> Option<&str> {
    ["/env/GEMINI_MODEL", "/config/model/name"]
        .into_iter()
        .filter_map(|path| settings.pointer(path).and_then(serde_json::Value::as_str))
        .map(str::trim)
        .find(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
}

fn gemini_providers(connection: &Connection) -> rusqlite::Result<(Vec<CcsProvider>, bool)> {
    let mut statement = connection.prepare(
        "SELECT id, name, is_current, settings_config FROM providers
         WHERE app_type = 'gemini' AND json_valid(settings_config)
         ORDER BY is_current DESC, sort_index, name",
    )?;
    let mut providers = Vec::new();
    let mut skipped = false;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? != 0,
            row.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        let (id, name, current, raw) = row?;
        let settings: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
        if gemini_api_key(&settings).is_none() {
            skipped = true;
            continue;
        }
        let mut models = Vec::new();
        if let Some(model) = gemini_model(&settings) {
            models::push_model(
                &mut models,
                model,
                model,
                conduit::i18n::text_static("chat.default"),
            );
        }
        providers.push(CcsProvider {
            provider: Provider::Gemini,
            id,
            name,
            current,
            models,
            base_url: String::new(),
        });
    }
    Ok((providers, skipped))
}

fn claude_providers(connection: &Connection) -> rusqlite::Result<Vec<CcsProvider>> {
    let mut statement = connection.prepare(
        "SELECT name, is_current,
            json_extract(settings_config, '$.model'),
            json_extract(settings_config, '$.env.ANTHROPIC_MODEL'),
            json_extract(settings_config, '$.env.ANTHROPIC_DEFAULT_OPUS_MODEL'),
            json_extract(settings_config, '$.env.ANTHROPIC_DEFAULT_SONNET_MODEL'),
            json_extract(settings_config, '$.env.ANTHROPIC_DEFAULT_HAIKU_MODEL'),
            json_extract(settings_config, '$.env.ANTHROPIC_DEFAULT_FABLE_MODEL'),
            json_extract(settings_config, '$.env.CLAUDE_CODE_SUBAGENT_MODEL'),
            json_extract(settings_config, '$.env.ANTHROPIC_REASONING_MODEL'), id
         FROM providers
         WHERE app_type = 'claude' AND json_valid(settings_config)
         ORDER BY is_current DESC, sort_index, name",
    )?;
    let rows = statement.query_map([], |row| {
        let name: String = row.get(0)?;
        let current: bool = row.get::<_, i64>(1)? != 0;
        let mut models = Vec::new();
        for (index, role) in [
            conduit::i18n::text_static("chat.default"),
            conduit::i18n::text_static("chat.default"),
            "Opus",
            "Sonnet",
            "Haiku",
            "Fable",
            conduit::i18n::text_static("ccs.subagent"),
            conduit::i18n::text_static("ccs.reasoning"),
        ]
        .into_iter()
        .enumerate()
        {
            if let Some(id) = row
                .get::<_, Option<String>>(index + 2)?
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty())
            {
                models::push_model(&mut models, &id, &id, role);
            }
        }
        let id: String = row.get(10)?;
        Ok((name, current, models, id))
    })?;
    let mut providers = Vec::new();
    for row in rows {
        let (name, current, models, id) = row?;
        providers.push(CcsProvider {
            provider: Provider::Claude,
            id,
            name,
            current,
            models,
            base_url: String::new(),
        });
    }
    Ok(providers)
}

fn codex_providers(connection: &Connection) -> rusqlite::Result<Vec<CcsProvider>> {
    let mut statement = connection.prepare(
        "SELECT p.name, p.is_current,
            json_extract(m.value, '$.model'),
            json_extract(m.value, '$.displayName'),
            json_extract(m.value, '$.contextWindow'),
            json_extract(m.value, '$.visibility'), p.id
         FROM providers p, json_each(p.settings_config, '$.modelCatalog.models') m
         WHERE p.app_type = 'codex' AND json_valid(p.settings_config)
         ORDER BY p.is_current DESC, p.sort_index, p.name",
    )?;
    let rows = statement.query_map([], |row| {
        let name: String = row.get(0)?;
        let current: bool = row.get::<_, i64>(1)? != 0;
        let id: Option<String> = row.get(2)?;
        let display: Option<String> = row.get(3)?;
        let context: Option<i64> = row.get(4)?;
        let visibility: Option<String> = row.get(5)?;
        Ok((
            name,
            current,
            id,
            display,
            context,
            visibility,
            row.get::<_, String>(6)?,
        ))
    })?;
    let mut providers: Vec<CcsProvider> = Vec::new();
    for row in rows {
        let (name, current, id, display, context, visibility, provider_id) = row?;
        if visibility.as_deref() == Some("hide") {
            continue;
        }
        let Some(id) = id
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        let index = match providers
            .iter()
            .position(|entry| entry.provider == Provider::Codex && entry.id == provider_id)
        {
            Some(index) => index,
            None => {
                providers.push(CcsProvider {
                    provider: Provider::Codex,
                    id: provider_id,
                    name: name.clone(),
                    current,
                    models: Vec::new(),
                    base_url: String::new(),
                });
                providers.len() - 1
            }
        };
        let label = display
            .filter(|label| !label.trim().is_empty())
            .unwrap_or_else(|| id.clone());
        let note = context_note(context);
        models::push_model_with_context(
            &mut providers[index].models,
            &id,
            &label,
            &note,
            context.map(|tokens| tokens.max(0) as u64),
        );
    }
    // Older CCS records may only contain config.toml, without modelCatalog.
    let mut statement = connection.prepare(
        "SELECT id, name, is_current, json_extract(settings_config, '$.config')
         FROM providers WHERE app_type = 'codex' AND json_valid(settings_config)
         ORDER BY is_current DESC, sort_index, name",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? != 0,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    for row in rows {
        let (id, name, current, config) = row?;
        if providers.iter().any(|p| p.id == id) {
            continue;
        }
        let mut models = vec![];
        if let Some(config) = config.and_then(|v| v.parse::<toml::Value>().ok())
            && let Some(model) = config.get("model").and_then(toml::Value::as_str)
        {
            models::push_model(
                &mut models,
                model,
                model,
                conduit::i18n::text_static("chat.default"),
            );
        }
        providers.push(CcsProvider {
            provider: Provider::Codex,
            id,
            name,
            current,
            models,
            base_url: String::new(),
        });
    }
    Ok(providers)
}

fn context_note(context: Option<i64>) -> String {
    match context {
        Some(tokens) if tokens >= 1_000_000 => conduit::i18n::format(
            "ccs.context_m",
            &[("arg0", format!("{:.1}", tokens as f64 / 1_000_000.0))],
        ),
        Some(tokens) if tokens >= 1_000 => {
            conduit::i18n::format("ccs.context_k", &[("arg0", format!("{}", tokens / 1_000))])
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn database(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "conduit-ccs-{name}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        directory.join("cc-switch.db")
    }

    fn create_database(path: &Path) {
        let connection = Connection::open(path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE providers (
                    id TEXT NOT NULL,
                    app_type TEXT NOT NULL,
                    name TEXT NOT NULL,
                    settings_config TEXT NOT NULL,
                    sort_index INTEGER,
                    is_current BOOLEAN NOT NULL DEFAULT 0,
                    PRIMARY KEY (id, app_type)
                );",
            )
            .unwrap();
    }

    #[test]
    fn reads_model_fields_without_credentials() {
        let _locale = crate::test_support::chinese();
        let path = database("models");
        create_database(&path);
        let connection = Connection::open(&path).unwrap();
        connection
            .execute(
                "INSERT INTO providers (id, app_type, name, settings_config, sort_index, is_current)
                 VALUES (?1, 'claude', 'proxy-a', ?2, 0, 1)",
                params![
                    "claude-a",
                    serde_json::json!({
                        "env": {
                            "ANTHROPIC_AUTH_TOKEN": "claude-secret",
                            "ANTHROPIC_BASE_URL": "https://ignore.invalid",
                            "ANTHROPIC_MODEL": "claude-main",
                            "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-main",
                            "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet"
                        }
                    })
                    .to_string()
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO providers (id, app_type, name, settings_config, sort_index, is_current)
                 VALUES (?1, 'claude', 'proxy-b', ?2, 1, 0)",
                params![
                    "claude-b",
                    serde_json::json!({"model": "claude-top"}).to_string()
                ],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO providers (id, app_type, name, settings_config, sort_index, is_current)
                 VALUES (?1, 'codex', 'codex-main', ?2, 0, 1)",
                params![
                    "codex-a",
                    serde_json::json!({
                        "auth": {"OPENAI_API_KEY": "codex-secret"},
                        "config": "ignored",
                        "modelCatalog": {"models": [
                            {"model": "gpt-main", "displayName": "GPT Main", "contextWindow": 1050000},
                            {"model": "gpt-hidden", "visibility": "hide"}
                        ]}
                    })
                    .to_string()
                ],
            )
            .unwrap();
        drop(connection);

        let catalog = load_from(&path);
        assert!(catalog.error.is_none());
        assert_eq!(catalog.providers.len(), 3);
        let claude = catalog.current(Provider::Claude).unwrap();
        assert_eq!(claude.name, "proxy-a");
        assert_eq!(claude.models.len(), 2);
        assert_eq!(claude.models[0].id, "claude-main");
        assert!(claude.models[0].note.contains("默认"));
        assert!(claude.models[0].note.contains("Opus"));
        let codex = catalog.current(Provider::Codex).unwrap();
        assert_eq!(codex.name, "codex-main");
        assert_eq!(codex.models.len(), 1);
        assert_eq!(codex.models[0].label, "GPT Main");
        assert!(codex.models[0].note.contains("1.1M"));
        let debug = format!("{catalog:?}");
        assert!(!debug.contains("claude-secret"));
        assert!(!debug.contains("codex-secret"));
        assert_eq!(claude.base_url, "https://ignore.invalid");
    }

    #[test]
    #[cfg(windows)]
    fn imported_snapshots_survive_database_changes_removal_and_restart() {
        use crate::{providers::ModelProvider, store::Store};
        let _locale = crate::test_support::chinese();
        let path = database("durable-import");
        create_database(&path);
        let connection = Connection::open(&path).unwrap();
        let codex_settings = serde_json::json!({
            "auth": {"OPENAI_API_KEY": "snapshot-codex-secret"},
            "config": "model = \"codex-snapshot\"\nmodel_provider = \"proxy\"\n[model_providers.proxy]\nbase_url = \"https://codex.invalid/v1\"\nwire_api = \"responses\"\nstream_idle_timeout_ms = 42000\n[model_providers.proxy.http_headers]\nx-private = \"snapshot-header-secret\"\n[model_providers.proxy.query_params]\nversion = \"2026-test\"\n",
            "modelCatalog": {"models": [
                {"model": "codex-snapshot", "displayName": "Cached Codex", "contextWindow": 256000},
                {"model": "codex-secondary"}
            ]}
        });
        let claude_settings = serde_json::json!({"env": {
            "ANTHROPIC_BASE_URL": "https://claude.invalid",
            "ANTHROPIC_AUTH_TOKEN": "snapshot-claude-secret",
            "ANTHROPIC_MODEL": "claude-snapshot",
            "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-snapshot",
            "CLAUDE_CODE_SUBAGENT_MODEL": "claude-subagent-snapshot"
        }});
        for (app, settings) in [("codex", &codex_settings), ("claude", &claude_settings)] {
            connection
                .execute(
                    "INSERT INTO providers VALUES ('shared-id', ?1, 'Snapshot', ?2, 0, 1)",
                    params![app, settings.to_string()],
                )
                .unwrap();
        }
        let gemini_settings = serde_json::json!({"env": {
            "GEMINI_API_KEY":"snapshot-gemini-secret",
            "GOOGLE_GEMINI_BASE_URL":"https://gemini.invalid",
            "GEMINI_MODEL":"gemini-snapshot"
        }});
        connection
            .execute(
                "INSERT INTO providers VALUES ('shared-id', 'gemini', 'Snapshot', ?1, 0, 1)",
                [gemini_settings.to_string()],
            )
            .unwrap();
        let mut store = Store::default();
        let imported = load_from(&path);
        assert!(imported.error.is_none());
        store.refresh_ccs_providers(&imported);
        store.session_defaults.insert(
            Provider::Gemini,
            crate::store::SessionDefaults {
                channel: crate::providers::ModelChannel::Provider(ModelProvider::ccs_id(
                    Provider::Gemini,
                    "shared-id",
                )),
                model: Some("gemini-snapshot".into()),
            },
        );
        let saved = path.with_extension("state.json");
        store.save_to(&saved).unwrap();
        let json = std::fs::read_to_string(&saved).unwrap();
        for secret in [
            "snapshot-codex-secret",
            "snapshot-claude-secret",
            "snapshot-header-secret",
            "snapshot-gemini-secret",
        ] {
            assert!(!json.contains(secret));
            assert!(!format!("{imported:?}").contains(secret));
        }
        let mut restored = Store::load_from(&saved).unwrap();
        let codex_id = ModelProvider::ccs_id(Provider::Codex, "shared-id");
        let claude_id = ModelProvider::ccs_id(Provider::Claude, "shared-id");
        let mut changed = codex_settings.clone();
        changed["auth"]["OPENAI_API_KEY"] = "updated-codex-secret".into();
        changed["modelCatalog"]["models"] = serde_json::json!([
            {"model": "codex-snapshot", "displayName": "Updated Codex", "contextWindow": 512000}
        ]);
        connection
            .execute(
                "UPDATE providers SET settings_config = ?1 WHERE app_type = 'codex'",
                [changed.to_string()],
            )
            .unwrap();
        let provider = restored
            .providers
            .iter()
            .find(|p| p.id == codex_id)
            .unwrap();
        assert_eq!(
            provider.runtime_route(&path).unwrap().env["CONDUIT_PROVIDER_API_KEY"],
            "snapshot-codex-secret"
        );
        assert_eq!(provider.catalog()[0].label, "Cached Codex");
        assert_eq!(
            restored
                .load_ccs_catalog()
                .current(Provider::Codex)
                .unwrap()
                .models
                .len(),
            2
        );
        // Only explicit synchronization adopts changed credentials and removed models.
        restored.refresh_ccs_providers(&load_from(&path));
        let provider = restored
            .providers
            .iter()
            .find(|p| p.id == codex_id)
            .unwrap();
        assert_eq!(provider.catalog().len(), 1);
        assert_eq!(provider.catalog()[0].label, "Updated Codex");
        assert_eq!(provider.catalog()[0].context_window, Some(512000));
        assert_eq!(
            provider.runtime_route(&path).unwrap().env["CONDUIT_PROVIDER_API_KEY"],
            "updated-codex-secret"
        );
        drop(connection);
        std::fs::remove_file(&path).unwrap();
        restored.refresh_ccs_providers(&load_from(&path));
        std::fs::write(&path, "invalid database").unwrap();
        restored.refresh_ccs_providers(&load_from(&path));
        std::fs::remove_file(&path).unwrap();
        restored.save_to(&saved).unwrap();
        let mut restarted = Store::load_from(&saved).unwrap();
        assert_eq!(
            restarted
                .load_ccs_catalog()
                .current(Provider::Codex)
                .unwrap()
                .id,
            "shared-id"
        );
        assert_eq!(restarted.providers.len(), 3);
        assert_eq!(
            restarted.session_defaults[&Provider::Gemini].channel,
            crate::providers::ModelChannel::Provider(ModelProvider::ccs_id(
                Provider::Gemini,
                "shared-id"
            ))
        );
        assert_eq!(
            restarted.session_defaults[&Provider::Gemini]
                .model
                .as_deref(),
            Some("gemini-snapshot")
        );
        let gemini = restarted
            .providers
            .iter()
            .find(|p| p.id == ModelProvider::ccs_id(Provider::Gemini, "shared-id"))
            .unwrap();
        assert_eq!(gemini.catalog()[0].id, "gemini-snapshot");
        let route = gemini.runtime_route(&path).unwrap();
        assert!(route.gemini_service());
        assert_eq!(route.env["GEMINI_API_KEY"], "snapshot-gemini-secret");
        assert_eq!(
            route.env["GOOGLE_GEMINI_BASE_URL"],
            "https://gemini.invalid"
        );
        assert_eq!(route.default_model.as_deref(), Some("gemini-snapshot"));
        let codex = restarted
            .providers
            .iter()
            .find(|p| p.id == codex_id)
            .unwrap();
        let route = codex.runtime_route(&path).unwrap();
        assert_eq!(route.default_model.as_deref(), Some("codex-snapshot"));
        assert_eq!(
            route.env["CONDUIT_PROVIDER_API_KEY"],
            "updated-codex-secret"
        );
        let config = &route.config["model_providers"]["conduit"];
        assert_eq!(config["base_url"], "https://codex.invalid/v1");
        assert_eq!(
            config["http_headers"]["x-private"],
            "snapshot-header-secret"
        );
        assert_eq!(config["query_params"]["version"], "2026-test");
        assert_eq!(config["stream_idle_timeout_ms"], 42000);
        let claude = restarted
            .providers
            .iter()
            .find(|p| p.id == claude_id)
            .unwrap();
        let route = claude.runtime_route(&path).unwrap();
        assert_eq!(route.default_model.as_deref(), Some("claude-snapshot"));
        assert_eq!(route.env["ANTHROPIC_BASE_URL"], "https://claude.invalid");
        assert_eq!(route.env["ANTHROPIC_AUTH_TOKEN"], "snapshot-claude-secret");
        assert_eq!(
            route.env["ANTHROPIC_DEFAULT_SONNET_MODEL"],
            "claude-sonnet-snapshot"
        );
        assert_eq!(
            route.env["CLAUDE_CODE_SUBAGENT_MODEL"],
            "claude-subagent-snapshot"
        );
    }

    #[test]
    fn missing_or_invalid_database_is_reported() {
        let _locale = crate::test_support::chinese();
        let missing = database("missing");
        let catalog = load_from(&missing);
        assert!(catalog.note.is_some());
        assert!(catalog.error.is_none());

        let invalid = database("invalid");
        std::fs::write(&invalid, b"not a database").unwrap();
        let catalog = load_from(&invalid);
        assert!(catalog.error.is_some());
    }

    #[test]
    fn gemini_imports_supported_credentials_and_keeps_selection_read_only() {
        let path = database("gemini-routes");
        create_database(&path);
        let connection = Connection::open(&path).unwrap();
        for (id, settings) in [
            (
                "a",
                serde_json::json!({"env":{"GEMINI_API_KEY":"gemini-a","GEMINI_MODEL":"gemini-a-model","GOOGLE_GEMINI_BASE_URL":"https://a.invalid"}}),
            ),
            (
                "b",
                serde_json::json!({"env":{"GEMINI_API_KEY":"gemini-b","GEMINI_MODEL":"  "},"config":{"model":{"name":"gemini-b-model"}}}),
            ),
            (
                "no-model",
                serde_json::json!({"env":{"GEMINI_API_KEY":"gemini-no-model"}}),
            ),
            (
                "oauth",
                serde_json::json!({"env":{},"config":{"security":{"auth":{"selectedType":"oauth-personal"}}}}),
            ),
            (
                "vertex",
                serde_json::json!({"env":{"GEMINI_API_KEY":"vertex-key","GOOGLE_GENAI_USE_VERTEXAI":"true"}}),
            ),
            ("empty", serde_json::json!({"env":{"GEMINI_API_KEY":"  "}})),
        ] {
            connection
                .execute(
                    "INSERT INTO providers VALUES (?1, 'gemini', 'same-name', ?2, 0, ?3)",
                    params![id, settings.to_string(), i64::from(id == "a")],
                )
                .unwrap();
        }
        let catalog = load_from(&path);
        assert!(catalog.error.is_none(), "{:?}", catalog.error);
        assert!(catalog.note.is_some());
        assert_eq!(catalog.for_provider(Provider::Gemini).count(), 3);
        assert_eq!(catalog.imported_providers().count(), 3);
        assert_eq!(catalog.current(Provider::Gemini).unwrap().id, "a");
        let route = runtime_route(&path, Provider::Gemini, "b").unwrap();
        assert_eq!(route.env["GEMINI_API_KEY"], "gemini-b");
        assert_eq!(
            route.env["GOOGLE_GEMINI_BASE_URL"],
            "https://generativelanguage.googleapis.com"
        );
        assert_eq!(route.default_model.as_deref(), Some("gemini-b-model"));
        assert!(runtime_route(&path, Provider::Gemini, "oauth").is_err());
        assert!(runtime_route(&path, Provider::Gemini, "vertex").is_err());
        assert!(!format!("{catalog:?}").contains("gemini-b\""));
        assert_eq!(
            connection
                .query_row("SELECT is_current FROM providers WHERE id='a'", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            1
        );
    }

    #[test]
    fn config_only_ccs_routes_use_stable_ids_and_selected_credentials() {
        let _locale = crate::test_support::chinese();
        let path = database("routes");
        create_database(&path);
        let connection = Connection::open(&path).unwrap();
        for (id, key, url) in [
            ("a", "fixture-a", "https://a.invalid/v1"),
            ("b", "fixture-b", "https://b.invalid/v1"),
        ] {
            let settings = serde_json::json!({"auth":{"OPENAI_API_KEY":key},"config":format!("model = \"model-{id}\"\nmodel_provider = \"proxy\"\n[model_providers.proxy]\nname = \"proxy\"\nbase_url = \"{url}\"\nwire_api = \"responses\"\n")});
            connection.execute("INSERT INTO providers (id, app_type, name, settings_config, sort_index, is_current) VALUES (?1, 'codex', 'same-name', ?2, 0, ?3)", params![id, settings.to_string(), i64::from(id == "a")]).unwrap();
        }
        let catalog = load_from(&path);
        assert_eq!(catalog.providers.len(), 2);
        assert_eq!(catalog.for_provider(Provider::Codex).count(), 2);
        assert_eq!(catalog.current(Provider::Codex).unwrap().id, "a");
        let route = runtime_route(&path, Provider::Codex, "b").unwrap();
        assert_eq!(
            route.config["model_providers"]["conduit"]["base_url"],
            "https://b.invalid/v1"
        );
        assert_eq!(route.env["CONDUIT_PROVIDER_API_KEY"], "fixture-b");
        assert_eq!(route.default_model.as_deref(), Some("model-b"));
        assert!(!format!("{catalog:?}").contains("fixture-b"));
        assert!(runtime_route(&path, Provider::Claude, "b").is_err());
        assert_eq!(
            connection
                .query_row("SELECT is_current FROM providers WHERE id='a'", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap(),
            1
        );
    }
}
