//! Working-copy actions and the engine-only context for project-owned design turns.
use super::*;
use crate::commands::RequestIntent;

impl ConduitApp {
    /// Capture this pair when wiring a deferred picker or canvas action.
    pub(super) fn design_board_view_matches(&self, project: u64, epoch: u64) -> bool {
        self.design_ui.mode == WorkMode::Design
            && self.design_ui.view_epoch == epoch
            && !self.closing
            && self.design_project().is_some_and(|p| {
                p.id == project
                    && p.ensure_supported().is_ok()
                    && p.design_session == self.selected_session
                    && self
                        .selected_workspace_path()
                        .is_some_and(|path| startup::same_workspace(&path, &p.workspace))
            })
    }

    pub(super) fn add_design_boards(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_design_boards(true, window, cx);
    }

    pub(super) fn pick_design_boards(
        &mut self,
        append: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self.design_project().map(|p| p.id) else {
            return;
        };
        let epoch = self.design_ui.view_epoch;
        if !self.writable
            || self.design_ui.busy
            || self.design_save_pending()
            || !self.design_board_view_matches(project_id, epoch)
        {
            return;
        }
        if let Some(preview) = &self.design_ui.preview {
            preview.visible(false);
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: append,
            prompt: Some(label("design.choose_html").into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let Ok(Some((original, worker))) = this.update_in(cx, |app, _, cx| {
                if !app.writable
                    || app.design_ui.busy
                    || app.design_save_pending()
                    || !app.design_board_view_matches(project_id, epoch)
                {
                    return None;
                }
                let project = app.design_project()?.clone();
                let original = project.clone();
                let data = Store::path().parent().unwrap().to_owned();
                app.design_ui.busy = true;
                app.design_ui.error = None;
                cx.notify();
                let worker = cx.background_executor().spawn(async move {
                    crate::design::storage::import(&project, &data, &paths, append)
                });
                Some((original, worker))
            }) else {
                return;
            };
            let result = worker.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.design_ui.busy = false;
                if !app.writable
                    || app.design_save_pending()
                    || !app.design_board_view_matches(project_id, epoch)
                    || app.design_project() != Some(&original)
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(project) => {
                        let previous = app.store.design.clone();
                        *app.store.design.project_mut(project_id).unwrap() = project;
                        if !append
                            || original.viewed_revision.is_some()
                            || app.design_ui.preview.is_none()
                        {
                            app.design_ui.close_preview();
                        }
                        app.save_design(previous, None, None, window, cx);
                    }
                    Err(error) => app.design_ui.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn select_design_board(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.design_project() else {
            return;
        };
        let id = project.id;
        if !self.writable
            || self.design_save_pending()
            || window.has_active_dialog(cx)
            || !self.design_board_view_matches(id, self.design_ui.view_epoch)
            || project.viewed_revision.is_some()
            || project.selected_artboard() == index
        {
            return;
        }
        if !self
            .store
            .design
            .project_mut(id)
            .is_some_and(|p| p.select_artboard(index))
        {
            return;
        }
        // Invalidate asynchronous captures, comparisons, external launches and pickers,
        // without tearing down the authorized canvas or touching the session editor.
        self.design_ui.view_epoch = self.design_ui.view_epoch.wrapping_add(1);
        self.design_ui.external_pending = false;
        self.design_ui.error = None;
        self.design_ui.notice = None;
        if let Some(preview) = &self.design_ui.preview {
            preview.select_board(index);
        }
        self.persist();
        cx.notify();
    }

    pub(in crate::app) fn design_turn_prompt(
        &self,
        id: u64,
        workspace: &Path,
        intent: &RequestIntent,
        prompt: String,
    ) -> String {
        if !matches!(intent, RequestIntent::Message) {
            return prompt;
        }
        let Some(project) = self
            .store
            .design
            .conversation_owner(id)
            .filter(|p| startup::same_workspace(workspace, &p.workspace))
        else {
            return prompt;
        };
        let boards = project.artboards();
        let Ok(handler) = project.project_type.handler() else {
            return prompt;
        };
        let preferred_entry = handler.preferred_entry();
        let selected = project.selected_artboard();
        let Ok(execution) = project.working_directory(Store::path().parent().unwrap()) else {
            return prompt;
        };
        let board = boards.get(selected);
        let others: Vec<_> = boards.iter().enumerate()
            .filter(|(index, _)| *index != selected)
            .map(|(_, b)| serde_json::json!({"name": b.name, "working_directory": b.root, "entry": b.entry}))
            .collect();
        let mut context = serde_json::json!({
            "source_workspace": project.workspace,
            "execution_directory": execution,
            "project_type": project.project_type,
            "selected_working_artboard": board.map(|b| b.name.as_str()).unwrap_or(preferred_entry),
            "working_directory": board.map(|b| b.root.as_path()).unwrap_or(&execution),
            "entry": board.map(|b| b.entry.as_path()).unwrap_or(Path::new(preferred_entry)),
            "other_artboards": others,
        });
        if let Some(revision) = project.viewed() {
            context["viewed_read_only_snapshot"] =
                serde_json::json!({"revision": revision.id, "entry": revision.entry_path()});
        }
        // Composer attachments are stored relative to the logical code workspace.
        // Resolve them for this engine request without rewriting the transcript.
        let (text, references) = crate::file_ref::split_prompt(&prompt);
        let prompt = if references.is_empty() {
            prompt
        } else {
            let references = references
                .into_iter()
                .map(|reference| {
                    let path = Path::new(&reference);
                    let path = if path.is_absolute() {
                        path.to_owned()
                    } else {
                        workspace.join(path)
                    };
                    crate::file_ref::FileReference {
                        mention: crate::file_ref::display_path(&path).replace('\\', "/"),
                        path,
                    }
                })
                .collect::<Vec<_>>();
            crate::file_ref::compose_prompt(text, &references)
        };
        if self.store.media.policy(id).read_only {
            return format!(
                "Conduit design context (read only):\n{context}\n\nReview only. Do not modify files or generate media.\n\n{prompt}"
            );
        }
        format!(
            "Conduit design context for this turn (current selection supersedes older working-copy locations):\n{context}\n\n\
             This session runs in the application-managed execution_directory, where you have full working access. Save all generated files there. \
             The source_workspace is read-only reference context: you may read it, but never create, modify, move or delete anything there during Design. \
             Writes outside the execution_directory are rejected; do not try to work around this with shell commands. \
             For a new design, write {preferred_entry} and relative assets in working_directory; the canvas discovers it automatically. \
             When the user asks for new A/B variants, create their HTML files only inside the selected working_directory. \
             After writing the files, add their relative HTML paths to .conduit-artboards.json in that same directory \
             so they appear on the canvas. Preserve existing entries. Example: {{\"entries\":[\"A.html\",\"B.html\"]}}.\n\n{prompt}"
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
