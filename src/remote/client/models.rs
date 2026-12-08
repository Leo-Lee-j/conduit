//! Bounded model catalog from the host; no local services or credentials are used.
use super::{Client, Error, validate_id};
use crate::providers::ModelChannel;
use serde::Deserialize;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Catalog {
    pub session_id: String,
    pub version: String,
    pub engine: String,
    pub channel: ModelChannel,
    pub model: Option<String>,
    pub can_change: bool,
    pub channels: Vec<Channel>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Channel {
    pub id: ModelChannel,
    pub name: String,
    pub models: Vec<Model>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Model {
    pub id: String,
    pub name: String,
}

fn bounded(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

fn valid_channel(channel: &ModelChannel) -> bool {
    match channel {
        ModelChannel::Cli => true,
        ModelChannel::Provider(id) | ModelChannel::Ccs(id) => bounded(id, 512),
    }
}

impl Catalog {
    pub(crate) fn parse(value: Value, session: &str) -> Result<Self, Error> {
        // Missing selection fields must not silently become a default selection.
        if value.get("model").is_none() {
            return Err(Error::InvalidResponse);
        }
        let catalog: Self = serde_json::from_value(value).map_err(|_| Error::InvalidResponse)?;
        validate_id(&catalog.session_id)?;
        validate_id(&catalog.engine)?;
        if catalog.session_id != session
            || !(3..=128).contains(&catalog.version.len())
            || !bounded(&catalog.version, 128)
            || !valid_channel(&catalog.channel)
            || catalog.model.as_ref().is_some_and(|id| !bounded(id, 512))
            || catalog.channels.is_empty()
            || catalog.channels.len() > 128
            || catalog
                .channels
                .iter()
                .map(|channel| channel.models.len())
                .sum::<usize>()
                > 4096
        {
            return Err(Error::InvalidResponse);
        }
        for (index, channel) in catalog.channels.iter().enumerate() {
            let mut ids = std::collections::HashSet::new();
            if !valid_channel(&channel.id)
                || !bounded(&channel.name, 1024)
                || catalog.channels[..index]
                    .iter()
                    .any(|other| other.id == channel.id)
                || channel.models.iter().any(|model| {
                    !bounded(&model.id, 512)
                        || !bounded(&model.name, 1024)
                        || !ids.insert(&model.id)
                })
            {
                return Err(Error::InvalidResponse);
            }
        }
        if !catalog.contains(&catalog.channel, catalog.model.as_deref()) {
            return Err(Error::InvalidResponse);
        }
        Ok(catalog)
    }

    pub(crate) fn contains(&self, channel: &ModelChannel, model: Option<&str>) -> bool {
        self.channels.iter().any(|choice| {
            &choice.id == channel
                && model.is_none_or(|id| choice.models.iter().any(|model| model.id == id))
        })
    }

    /// Busy state can change while the picker is open. Selection/catalog changes
    /// require reopening it so a click never silently targets a newer snapshot.
    pub(crate) fn same_choices(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.version == other.version
            && self.engine == other.engine
            && self.channel == other.channel
            && self.model == other.model
            && self.channels == other.channels
    }
}

impl Client {
    pub(crate) fn models(&self, session: &str, token: &str) -> Result<Catalog, Error> {
        validate_id(session)?;
        Catalog::parse(
            self.get_json(&format!("/sessions/{session}/models"), token)?,
            session,
        )
    }
}

#[cfg(test)]
mod tests;
