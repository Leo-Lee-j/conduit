use super::*;

impl ConduitApp {
    /// Resolve by conversation ownership, including background and historical
    /// sessions. UI selection must never decide a running session's filesystem.
    pub(in crate::app) fn design_execution_directory(
        &self,
        session: Option<u64>,
        workspace: &Path,
    ) -> Result<PathBuf, String> {
        let Some(project) = session.and_then(|id| self.store.design.conversation_owner(id)) else {
            return Ok(workspace.to_owned());
        };
        if !startup::same_workspace(workspace, &project.workspace) {
            return Err(label("design.workspace_missing").into());
        }
        if project.storage.is_none() {
            return Err(label("design.storage_not_ready").into());
        }
        crate::design::storage::execution_directory(project, Store::path().parent().unwrap())
    }

    pub(super) fn poll_design_storage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.design_ui.mode != WorkMode::Design
            || !self.writable
            || self.closing
            || self.design_ui.busy
            || self.design_save_pending()
        {
            return;
        }
        let Some(project) = self.design_project().cloned() else {
            return;
        };
        let id = project.id;
        let epoch = self.design_ui.view_epoch;
        if !self.design_board_view_matches(id, epoch) {
            return;
        }
        let data = Store::path().parent().unwrap().to_owned();
        if project.storage.is_none() {
            if self.design_ui.storage_attempt == Some((id, epoch)) {
                return;
            }
            // An old CLI run must finish before relocating the files it is editing.
            if project
                .conversations()
                .any(|session| self.session_busy(session))
            {
                return;
            }
            self.design_ui.storage_attempt = Some((id, epoch));
            self.design_ui.busy = true;
            self.design_ui.notice = Some(label("design.preparing_storage").into());
            let original = project.clone();
            let worker = cx
                .background_executor()
                .spawn(async move { crate::design::storage::prepare(&project, &data) });
            cx.spawn_in(window, async move |this, cx| {
                let result = worker.await;
                let _ = this.update_in(cx, |app, window, cx| {
                    app.design_ui.busy = false;
                    if !app.writable
                        || app.design_save_pending()
                        || !app.design_board_view_matches(id, epoch)
                        || app.design_project() != Some(&original)
                    {
                        cx.notify();
                        return;
                    }
                    app.design_ui.notice = None;
                    match result {
                        Ok(project) => {
                            let previous = app.store.design.clone();
                            *app.store.design.project_mut(id).unwrap() = project;
                            app.design_ui.close_preview();
                            app.design_ui.storage_attempt = Some((id, app.design_ui.view_epoch));
                            app.save_design(previous, None, None, window, cx);
                        }
                        Err(error) => {
                            app.design_ui.error = Some(error);
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
            cx.notify();
            return;
        }
        if self.design_ui.discovery_pending
            || project.viewed_revision.is_some()
            || self
                .design_ui
                .discovery_at
                .is_some_and(|time| time.elapsed() < std::time::Duration::from_secs(1))
        {
            return;
        }
        self.design_ui.discovery_pending = true;
        self.design_ui.discovery_at = Some(std::time::Instant::now());
        let original = project.clone();
        let worker = cx
            .background_executor()
            .spawn(async move { crate::design::storage::discover(&project, &data) });
        cx.spawn_in(window, async move |this, cx| {
            let files = worker.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.design_ui.discovery_pending = false;
                if !app.writable
                    || app.design_ui.busy
                    || app.design_save_pending()
                    || !app.design_board_view_matches(id, epoch)
                    || app.design_project() != Some(&original)
                {
                    return;
                }
                // A file may be midway through an atomic save. The next poll retries.
                let Ok(files) = files else {
                    return;
                };
                if files.is_empty() {
                    return;
                }
                let previous = app.store.design.clone();
                if let Ok(true) = app
                    .store
                    .design
                    .project_mut(id)
                    .unwrap()
                    .append_artboards(&files)
                {
                    if app.design_ui.preview.is_none() {
                        let manually_closed = app.design_ui.preview_auto_open_blocked
                            && app.design_ui.error.is_none();
                        app.design_ui.close_preview();
                        app.design_ui.preview_auto_open_blocked = manually_closed;
                    }
                    app.save_design(previous, None, None, window, cx);
                }
            });
        })
        .detach();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
