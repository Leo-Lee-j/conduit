use super::ProjectTypeHandler;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameAssets {
    pub sprites: bool,
    pub sfx: bool,
    pub maps: bool,
}

impl Default for GameAssets {
    fn default() -> Self {
        Self {
            sprites: true,
            sfx: true,
            maps: true,
        }
    }
}

impl GameAssets {
    fn categories(&self) -> String {
        [
            (self.sprites, "sprites/"),
            (self.sfx, "audio/"),
            (self.maps, "maps/"),
        ]
        .into_iter()
        .filter_map(|(enabled, name)| enabled.then_some(name))
        .collect::<Vec<_>>()
        .join(", ")
    }
}

impl ProjectTypeHandler for GameAssets {
    fn design_prompt(&self, task: &crate::workflow::WorkItem) -> String {
        format!(
            "{}\n\n{}\n\n{}\n\n{}",
            conduit::i18n::text("design.game_assets_prompt"),
            task.prompt(),
            conduit::i18n::text("design.game_assets_output_prompt"),
            conduit::i18n::format(
                "design.asset_scope_prompt",
                &[("categories", self.categories())],
            ),
        )
    }

    fn preferred_entry(&self) -> &'static str {
        "gallery.html"
    }

    fn handoff_instructions(&self) -> String {
        format!(
            "Read the confirmed game assets ({}) and their metadata from the immutable snapshot. \
             The gallery.html page is a review aid; integrate the assets into the task's engine and asset conventions. \
             Before copying into assets/ or another destination, inspect existing files and report conflicting paths. \
             Never overwrite conflicting files without explicit user approval. Copy required files and preserve their relative references; \
             do not move files out of the snapshot. Generate engine metadata only for the engine actually used by the task, \
             and verify resource references, dimensions, animation frames and audio playback as applicable.",
            self.categories()
        )
    }
}
