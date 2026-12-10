//! The complete allowlist for remote application preferences. No credentials or paths.
use super::Fault;
use crate::domain::PermissionLevel;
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

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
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
