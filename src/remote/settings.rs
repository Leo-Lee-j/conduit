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
