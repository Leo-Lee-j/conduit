//! The Design workspace occupies the full lifecycle content width (in logical pixels).
use super::*;

const SPLIT_MIN_WIDTH: f32 = 960.;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pane {
    #[default]
    Chat,
    Artwork,
}

#[derive(Default)]
pub(super) struct Layout {
    preferred: Pane,
    // None when both panels were rendered. Keep the preference when the window widens.
    rendered: Option<Pane>,
}

impl Layout {
    fn pane_at(&self, width: Pixels) -> Option<Pane> {
        (width < px(SPLIT_MIN_WIDTH)).then_some(self.preferred)
    }

    pub(super) fn sync_width(&mut self, width: Pixels) -> Option<Pane> {
        self.rendered = self.pane_at(width);
        self.rendered
    }

    fn preview_can_show(&self, width: Pixels) -> bool {
        // A poll can run between a resize/click and the next canvas layout.
        self.rendered != Some(Pane::Chat) && self.rendered == self.pane_at(width)
    }
}

impl DesignUi {
    pub(in crate::app) fn chat_pane_visible(&self) -> bool {
        self.compact.rendered.is_none() || self.compact.preferred == Pane::Chat
    }
}

impl ConduitApp {
    pub(super) fn design_preview_visible(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.design_ui.mode == WorkMode::Design
            && !self.settings_ui.open
            // Popovers use a captured preview frame; opening one must not clear
            // the canvas or suspend its live file watcher.
            && self
                .design_ui
                .compact
                .preview_can_show(window.viewport_size().width)
            && self.design_project().is_some()
            && !window.has_active_dialog(cx)
    }

    pub(in crate::app) fn show_design_chat_pane(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_design_pane(Pane::Chat, window, cx);
    }

    pub(super) fn select_design_pane(
        &mut self,
        pane: Pane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.design_ui.compact.preferred = pane;
        if self.design_ui.compact.pane_at(window.viewport_size().width) == Some(Pane::Chat)
            && let Some(preview) = &self.design_ui.preview
        {
            preview.visible(false);
        }
        cx.notify();
    }

    pub(super) fn render_compact_workspace(
        &self,
        pane: Pane,
        panel: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut tabs = h_flex()
            .flex_shrink_0()
            .items_center()
            .px_3()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(rgb(palette().border));
        for (target, id, key) in [
            (Pane::Chat, "design-pane-chat", "design.pane_chat"),
            (Pane::Artwork, "design-pane-artwork", "design.pane_artwork"),
        ] {
            tabs = tabs.child(
                Button::new(id)
                    .debug_selector(move || id.into())
                    .small()
                    .compact()
                    .ghost()
                    .selected(pane == target)
                    .label(label(key))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.select_design_pane(target, window, cx)
                    })),
            );
        }
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(tabs)
            .child(div().flex_1().min_h_0().child(panel))
            .into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
