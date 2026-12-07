use super::*;
use crate::design::{GameAssets, ProjectType};
use gpui_kit::component::checkbox::Checkbox;

#[derive(Default)]
pub(super) struct TypePicker {
    pub selected: ProjectType,
    previous_game_assets: GameAssets,
}

impl TypePicker {
    fn select(&mut self, game_assets: bool) {
        if let ProjectType::GameAssets(options) = &self.selected {
            self.previous_game_assets = options.clone();
        }
        self.selected = if game_assets {
            ProjectType::GameAssets(self.previous_game_assets.clone())
        } else {
            ProjectType::WebPrototype
        };
    }

    fn categories(&self, cx: &mut Context<Self>) -> Option<Div> {
        let ProjectType::GameAssets(options) = &self.selected else {
            return None;
        };
        let choices = [
            (
                "design-assets-sprites",
                "design.asset_sprites",
                options.sprites,
            ),
            ("design-assets-sfx", "design.asset_sfx", options.sfx),
            ("design-assets-maps", "design.asset_maps", options.maps),
        ];
        let last = choices.iter().filter(|(_, _, enabled)| *enabled).count() == 1;
        Some(
            v_flex()
                .gap_2()
                .child(div().text_sm().child(label("design.asset_categories")))
                .child(
                    h_flex()
                        .flex_wrap()
                        .gap_3()
                        .children(choices.into_iter().enumerate().map(
                            |(index, (id, key, enabled))| {
                                Checkbox::new(id)
                                    .debug_selector(move || id.into())
                                    .small()
                                    .label(label(key))
                                    .checked(enabled)
                                    .disabled(last && enabled)
                                    .on_click(cx.listener(move |picker, checked: &bool, _, cx| {
                                        let ProjectType::GameAssets(options) = &picker.selected
                                        else {
                                            return;
                                        };
                                        let mut options = options.clone();
                                        match index {
                                            0 => options.sprites = *checked,
                                            1 => options.sfx = *checked,
                                            _ => options.maps = *checked,
                                        }
                                        // Also guard stale callbacks, independent of disabled rendering.
                                        if options.sprites || options.sfx || options.maps {
                                            picker.selected = ProjectType::GameAssets(options);
                                            cx.notify();
                                        }
                                    }))
                            },
                        )),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette().muted))
                        .child(label("design.asset_categories_hint")),
                ),
        )
    }
}

impl Render for TypePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_2()
            .child(div().text_sm().child(label("design.project_type")))
            .child(
                h_flex().gap_2().children(
                    [
                        ("design-type-web", "design.type_web", false),
                        ("design-type-game-assets", "design.type_game_assets", true),
                    ]
                    .into_iter()
                    .map(|(id, key, game_assets)| {
                        let selected =
                            matches!(self.selected, ProjectType::GameAssets(_)) == game_assets;
                        Button::new(id)
                            .debug_selector(move || id.into())
                            .small()
                            .outline()
                            .label(label(key))
                            .selected(selected)
                            .toggled(selected)
                            .on_click(cx.listener(move |picker, _, _, cx| {
                                picker.select(game_assets);
                                cx.notify();
                            }))
                    }),
                ),
            )
            .children(self.categories(cx))
    }
}
