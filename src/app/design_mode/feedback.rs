//! Return from a picked prototype element to an editable conversation draft.
use super::*;

impl ConduitApp {
    pub(super) fn can_annotate_design(&self) -> bool {
        self.design_ui.mode == WorkMode::Design
            && self.writable
            && !self.closing
            && !self.design_ui.busy
            && !self.design_save_pending()
            && !self.composer_read_only()
            && self.selected_session.is_some()
            && self
                .design_project()
                .is_some_and(|project| project.design_session == self.selected_session)
    }

    pub(super) fn apply_design_annotation(
        &mut self,
        annotation: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_annotate_design() {
            return;
        }
        let existing = self.input.read(cx).value().to_string();
        let revision = self
            .design_project()
            .and_then(|p| p.viewed_revision.clone())
            .or_else(|| {
                self.design_project().and_then(|p| {
                    p.artboards()
                        .get(p.selected_artboard())
                        .map(|b| b.name.clone())
                })
            })
            .unwrap_or_else(|| label("design.working_copy").into());
        let text = format!("{existing}\n[Design {revision} · {annotation}]\n");
        self.input.update(cx, |input, cx| {
            input.set_value(text.clone(), window, cx);
            input.set_selected_range(text.len()..text.len(), cx);
        });
        if let Some(id) = self.selected_session {
            self.drafts.insert(id, text);
        }
        // GPUI focus alone does not transfer native keyboard input out of WebView2.
        preview::focus_host_window(window);
        self.show_design_chat_pane(window, cx);
        self.input.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
