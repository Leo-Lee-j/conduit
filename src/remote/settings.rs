//! The complete allowlist for remote application preferences. No credentials or paths.
use super::Fault;
use crate::domain::PermissionLevel;
use crate::providers::ModelChannel;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Settings {
    pub language: String,
    pub auto_rename: bool,
    pub default_session_permission: PermissionLevel,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SettingsPatch {
    #[serde(default, deserialize_with = "present")]
    pub language: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub auto_rename: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    pub default_session_permission: Option<PermissionLevel>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Defaults {
    pub version: String,
    pub engine: String,
    pub channel: DefaultChannelId,
    pub model: Option<String>,
    pub channels: Vec<DefaultChannel>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct DefaultChannel {
    pub id: DefaultChannelId,
    pub name: String,
    pub models: Vec<DefaultModel>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct DefaultModel {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ProviderPage {
    pub items: Vec<Provider>,
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Provider {
    pub id: String,
    pub version: String,
    pub engine: String,
    pub name: String,
    pub source: String,
    pub read_only: bool,
    pub read_only_reason: Option<String>,
    pub base_url: String,
    pub models: Vec<String>,
    pub credential: CredentialState,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct CredentialState {
    pub mode: CredentialMode,
    pub configured: bool,
    pub environment_name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CredentialMode {
    None,
    Stored,
    Environment,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateProvider {
    pub engine: String,
    pub name: String,
    pub base_url: String,
    pub models: Vec<String>,
    pub credential: CredentialWrite,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProviderPatch {
    #[serde(default, deserialize_with = "present")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub base_url: Option<String>,
    #[serde(default, deserialize_with = "present")]
    pub models: Option<Vec<String>>,
    pub credential: Option<CredentialWrite>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum CredentialWrite {
    Keep {},
    Set { value: String },
    UseEnv { name: String },
    Clear {},
}

impl CreateProvider {
    pub(crate) fn validate(&self) -> Result<(), Fault> {
        validate_provider_fields(&self.name, &self.base_url, &self.models)?;
        if matches!(self.credential, CredentialWrite::Keep {}) {
            return Err(invalid_provider());
        }
        self.credential.validate()
    }
}

impl ProviderPatch {
    pub(crate) fn validate(&self) -> Result<(), Fault> {
        if self.name.is_none()
            && self.base_url.is_none()
            && self.models.is_none()
            && self.credential.is_none()
        {
            return Err(invalid_provider());
        }
        if let (Some(name), Some(base_url), Some(models)) =
            (&self.name, &self.base_url, &self.models)
        {
            validate_provider_fields(name, base_url, models)?;
        } else {
            if let Some(name) = &self.name {
                validate_provider_name(name)?;
            }
            if let Some(base_url) = &self.base_url {
                validate_provider_url(base_url)?;
            }
            if let Some(models) = &self.models {
                validate_provider_models(models)?;
            }
        }
        if let Some(credential) = &self.credential {
            credential.validate()?;
        }
        Ok(())
    }
}

impl CredentialWrite {
    fn validate(&self) -> Result<(), Fault> {
        match self {
            Self::Keep {} | Self::Clear {} => Ok(()),
            Self::Set { value } if !value.trim().is_empty() && value.len() <= 16_384 => Ok(()),
            Self::UseEnv { name }
                if !name.is_empty()
                    && name.len() <= 256
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && !name.starts_with(|c: char| c.is_ascii_digit()) =>
            {
                Ok(())
            }
            _ => Err(invalid_provider()),
        }
    }
}

fn validate_provider_fields(name: &str, base_url: &str, models: &[String]) -> Result<(), Fault> {
    validate_provider_name(name)?;
    validate_provider_url(base_url)?;
    validate_provider_models(models)
}

fn validate_provider_name(name: &str) -> Result<(), Fault> {
    if name.trim().is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        return Err(invalid_provider());
    }
    Ok(())
}

fn validate_provider_url(base_url: &str) -> Result<(), Fault> {
    if base_url.trim().is_empty() || base_url.len() > 2048 || base_url.chars().any(char::is_control)
    {
        return Err(invalid_provider());
    }
    Ok(())
}

fn validate_provider_models(models: &[String]) -> Result<(), Fault> {
    if models.is_empty()
        || models.len() > 1000
        || models
            .iter()
            .any(|id| id.trim().is_empty() || id.len() > 128 || id.chars().any(char::is_control))
    {
        return Err(invalid_provider());
    }
    Ok(())
}

fn invalid_provider() -> Fault {
    Fault::new(
        422,
        "validation_failed",
        "Check the model service fields and try again.",
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum DefaultChannelId {
    Cli {},
    Provider { provider_id: String },
}

impl DefaultChannelId {
    pub(crate) fn from_model(channel: &ModelChannel, engine: crate::domain::Provider) -> Self {
        match channel {
            ModelChannel::Cli => Self::Cli {},
            ModelChannel::Provider(provider_id) => Self::Provider {
                provider_id: provider_id.clone(),
            },
            ModelChannel::Ccs(id) => Self::Provider {
                provider_id: crate::providers::ModelProvider::ccs_id(engine, id),
            },
        }
    }

    pub(crate) fn into_model(self) -> ModelChannel {
        match self {
            Self::Cli {} => ModelChannel::Cli,
            Self::Provider { provider_id } => ModelChannel::Provider(provider_id),
        }
    }

    fn validate(&self) -> bool {
        match self {
            Self::Cli {} => true,
            Self::Provider { provider_id } => {
                !provider_id.is_empty()
                    && provider_id.len() <= 512
                    && !provider_id.chars().any(char::is_control)
            }
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DefaultsPatch {
    pub channel: DefaultChannelId,
    #[serde(deserialize_with = "required_nullable")]
    pub model: Option<String>,
}

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn required_nullable<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)
}

impl DefaultsPatch {
    pub(crate) fn validate(&self) -> Result<(), Fault> {
        if !self.channel.validate()
            || self.model.as_ref().is_some_and(|model| {
                model.is_empty()
                    || model.len() > 512
                    || model.chars().any(char::is_whitespace)
                    || model.chars().any(char::is_control)
            })
        {
            return Err(Fault::new(
                422,
                "invalid_model",
                "Select a model configured on the desktop.",
            ));
        }
        Ok(())
    }
}

impl SettingsPatch {
    pub(crate) fn validate(&self) -> Result<(), Fault> {
        if self.language.is_none()
            && self.auto_rename.is_none()
            && self.default_session_permission.is_none()
        {
            return Err(Fault::new(
                400,
                "invalid_request",
                "Choose a setting to change.",
            ));
        }
        if self.language.as_ref().is_some_and(|id| {
            !conduit::i18n::languages()
                .iter()
                .any(|language| &language.id == id)
        }) {
            return Err(Fault::new(
                422,
                "unknown_language",
                "Select a language supported by the desktop.",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preference_patch_is_nonempty_typed_and_rejects_unknown_fields() {
        let patch: SettingsPatch = serde_json::from_value(serde_json::json!({
            "language": "en", "auto_rename": false,
            "default_session_permission": "read_only"
        }))
        .unwrap();
        assert!(patch.validate().is_ok());
        assert!(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({}))
                .unwrap()
                .validate()
                .is_err()
        );
        assert!(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({"api_key":"secret"}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({"language":null})).is_err()
        );
        let unknown: SettingsPatch =
            serde_json::from_value(serde_json::json!({"language":"not-a-language"})).unwrap();
        assert_eq!(unknown.validate().unwrap_err().http_status, 422);
        assert!(
            serde_json::from_value::<SettingsPatch>(serde_json::json!({
                "default_session_permission": "unknown"
            }))
            .is_err()
        );
    }
}
