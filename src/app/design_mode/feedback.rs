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
        let revision = if let Some(id) = self
            .design_project()
            .and_then(|p| p.viewed_revision.as_ref())
        {
            // Convert internal revision ID to user-visible version number.
            self.design_project()
                .and_then(|p| p.revisions.iter().position(|r| &r.id == id))
                .map(|index| format!("v{}", index + 1))
                .unwrap_or_else(|| id.clone())
        } else {
            self.design_project()
                .and_then(|p| {
                    p.artboards()
                        .get(p.selected_artboard())
                        .map(|b| b.name.clone())
                })
                .unwrap_or_else(|| label("design.working_copy").into())
        };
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
