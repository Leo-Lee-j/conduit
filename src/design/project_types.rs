//! Internal, pure type policies. Storage, preview isolation, snapshot verification
//! and session transactions remain owned by the Design host.
use super::DesignResult;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Value, json};

mod game_assets;
mod web_prototype;
pub use game_assets::GameAssets;

/// Persist a tagged object so future types can add configuration without changing
/// this field to a different JSON shape. Preserve unsupported definitions so one
/// future project cannot prevent loading or saving the rest of the user's store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProjectType {
    #[default]
    WebPrototype,
    GameAssets(GameAssets),
    Unsupported(Value),
}

#[derive(Deserialize)]
#[serde(tag = "type", deny_unknown_fields)]
enum KnownType {
    #[serde(rename = "web-prototype")]
    WebPrototype {},
    #[serde(rename = "game-assets")]
    GameAssets {
        sprites: bool,
        sfx: bool,
        maps: bool,
    },
}

impl Serialize for ProjectType {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::WebPrototype => json!({"type": "web-prototype"}),
            Self::GameAssets(options) => json!({
                "type": "game-assets", "sprites": options.sprites,
                "sfx": options.sfx, "maps": options.maps,
            }),
            Self::Unsupported(raw) => raw.clone(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ProjectType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        Ok(match serde_json::from_value::<KnownType>(raw.clone()) {
            Ok(KnownType::WebPrototype {}) => Self::WebPrototype,
            Ok(KnownType::GameAssets { sprites, sfx, maps }) if sprites || sfx || maps => {
                Self::GameAssets(GameAssets { sprites, sfx, maps })
            }
            _ => Self::Unsupported(raw),
        })
    }
}

impl ProjectType {
    #[cfg(test)]
    pub(crate) fn game_assets() -> Self {
        Self::GameAssets(GameAssets::default())
    }

    pub(crate) fn label_key(&self) -> &'static str {
        match self {
            Self::WebPrototype => "design.type_web",
            Self::GameAssets(_) => "design.type_game_assets",
            Self::Unsupported(_) => "design.type_unsupported",
        }
    }

    pub(crate) fn handler(&self) -> DesignResult<&dyn ProjectTypeHandler> {
        match self {
            Self::WebPrototype => Ok(&web_prototype::Handler),
            Self::GameAssets(options) if options.sprites || options.sfx || options.maps => {
                Ok(options)
            }
            _ => Err(conduit::i18n::text("design.type_unavailable")),
        }
    }
}

/// Add capabilities when a real caller and implementation exist, rather than
/// exposing no-op validation, export or post-processing hooks.
pub(crate) trait ProjectTypeHandler: Send + Sync {
    /// Type-specific text only; the host appends the selected project's paths.
    fn design_prompt(&self, task: &crate::workflow::WorkItem) -> String;

    /// Ranking hint for discovery, never an instruction to create/overwrite a file.
    /// Entry validation and containment are still enforced by the preview host.
    fn preferred_entry(&self) -> &'static str;

    /// Inserted after membership checks and before the host's immutable-baseline
    /// instructions. This hook cannot authorize export or alter session bindings.
    fn handoff_instructions(&self) -> String;
}
