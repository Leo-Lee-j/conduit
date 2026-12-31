//! Validated execution permission snapshot from the host.
use super::{Client, Error, validate_id};
use crate::domain::{PermissionLevel, Provider};
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Permissions {
    pub session_id: String,
    pub version: String,
    pub engine: String,
    pub permission: PermissionLevel,
    pub choices: Vec<PermissionLevel>,
    pub confined: bool,
    pub can_change: bool,
}

impl Permissions {
    pub(crate) fn provider(&self) -> Option<Provider> {
        Provider::ALL
            .into_iter()
            .find(|provider| format!("{provider:?}").to_ascii_lowercase() == self.engine)
    }

    pub(crate) fn parse(value: Value, session: &str) -> Result<Self, Error> {
        let state: Self = serde_json::from_value(value).map_err(|_| Error::InvalidResponse)?;
        validate_id(&state.session_id)?;
        let expected = if state.confined && state.permission == PermissionLevel::ReadOnly {
            vec![PermissionLevel::ReadOnly]
        } else if state.confined {
            vec![PermissionLevel::WorkspaceWrite]
        } else {
            vec![
                PermissionLevel::ReadOnly,
                PermissionLevel::WorkspaceWrite,
                PermissionLevel::FullAccess,
            ]
        };
        if state.session_id != session
            || !(3..=128).contains(&state.version.len())
            || state.version.chars().any(char::is_control)
            || state.provider().is_none()
            || state.choices.len() != expected.len()
            || !expected.iter().all(|level| state.choices.contains(level))
            || !state.choices.contains(&state.permission)
            || (state.confined && state.can_change)
        {
            return Err(Error::InvalidResponse);
        }
        Ok(state)
    }

    pub(crate) fn same_selection(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.version == other.version
            && self.engine == other.engine
            && self.permission == other.permission
            && self.choices == other.choices
            && self.confined == other.confined
    }
}

impl Client {
    pub(crate) fn permissions(&self, session: &str, token: &str) -> Result<Permissions, Error> {
        validate_id(session)?;
        Permissions::parse(
            self.get_json(&format!("/sessions/{session}/permission"), token)?,
            session,
        )
    }
}

#[cfg(test)]
mod tests;
