//! Workspace-colored composer borders and their outward-fading halo.
use super::*;

impl ConduitApp {
    pub(in crate::app) fn workspace_composer_color(
        &self,
        workspace: Option<usize>,
    ) -> Option<Rgba> {
        if !self.store.ui.composer_workspace_color {
            return None;
        }
        let workspace = self.store.workspaces.get(workspace?)?;
        self.store
            .ui
            .workspace_colors
            .get(&workspace.path)
            .copied()
            .map(rgba)
    }
}

fn tint(mut color: Rgba, opacity: f32) -> Hsla {
    color.a *= opacity;
    color.into()
}

fn paint_accent(shell: Stateful<Div>, color: Rgba, running: bool, strength: f32) -> Stateful<Div> {
    let intensity = if running { strength } else { 0.45 };
    shell
        .border_color(tint(
            color,
            if running { 0.85 + 0.15 * strength } else { 0.5 },
        ))
        .shadow(vec![
            BoxShadow {
                color: tint(color, 0.24 * intensity),
                offset: point(px(0.), px(0.)),
                blur_radius: px(4. + 2. * intensity),
                spread_radius: px(0.),
                inset: false,
            },
            BoxShadow {
                color: tint(color, 0.12 * intensity),
                offset: point(px(0.), px(0.)),
                blur_radius: px(10. + 4. * intensity),
                spread_radius: px(0.),
                inset: false,
            },
        ])
}

pub(in crate::app) fn workspace_accent(
    shell: Stateful<Div>,
    color: Option<Rgba>,
    running: bool,
    reduce_motion: bool,
) -> AnyElement {
    let Some(color) = color else {
        return shell.into_any_element();
    };
    if running && !reduce_motion {
        let animation_id = Element::id(&shell).expect("composer shells have an element ID");
        shell
            .with_animation(
                animation_id,
                Animation::new(Duration::from_millis(2400))
                    .repeat()
                    .with_max_fps(30.),
                move |shell, phase| {
                    let strength = 0.8 + 0.2 * (phase * std::f32::consts::TAU).cos();
                    paint_accent(shell, color, true, strength)
                },
            )
            .into_any_element()
    } else {
        paint_accent(shell, color, running, 1.).into_any_element()
    }
}
