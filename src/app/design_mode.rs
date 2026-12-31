//! Native lifecycle navigation; the browser is an optional Design-only resource.
use super::*;
use crate::design::{DesignProject, DesignState};
use serde::{Deserialize, Serialize};

mod actions;
mod activity;
mod boards;
mod compact;
mod conversations;
mod external;
mod external_entry;
mod feedback;
mod media;
mod preview;
mod startup;
mod storage;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;
mod type_picker;
#[cfg(all(test, feature = "ui-tests"))]
mod type_tests;
mod views;
mod working_copy;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum WorkMode {
    #[default]
    Home,
    Design,
    Coding,
}

#[derive(Default)]
pub(super) struct DesignUi {
    pub mode: WorkMode,
    pub(in crate::app) lifecycle_focus: Option<FocusHandle>,
    home_reason: Option<&'static str>,
    preview: Option<preview::Preview>,
    // An explicit close or a failed open stays closed until the view changes or
    // the user retries. Polling must not repeatedly create browser environments.
    preview_auto_open_blocked: bool,
    view_epoch: u64,
    external_pending: bool,
    mobile: bool,
    compact: compact::Layout,
    busy: bool,
    error: Option<String>,
    notice: Option<String>,
    coding_context: Option<NavigationTarget>,
    pending_save: Option<PendingSave>,
    storage_attempt: Option<(u64, u64)>,
    discovery_pending: bool,
    discovery_at: Option<std::time::Instant>,
    brief_panel_visible: bool,
    media: media::Controller,
}

struct PendingSave {
    receipt: crate::persistence::SaveReceipt,
    previous: DesignState,
    coding_session: Option<NavigationTarget>,
    created: Option<CreatedSession>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NavigationTarget {
    pub(crate) workspace: PathBuf,
    pub(crate) session: Option<u64>,
}

struct CreatedSession {
    target: NavigationTarget,
    task: Option<u64>,
    draft: String,
    previous_context: Option<NavigationTarget>,
    previous_mode: WorkMode,
}

impl DesignUi {
    pub(super) fn needs_fast_poll(&self) -> bool {
        self.busy
            || self.pending_save.is_some()
            || self.preview.as_ref().is_some_and(|p| p.needs_fast_poll())
    }

    pub(super) fn web_memory(&self) -> Option<crate::performance::WebMemory> {
        #[cfg(target_os = "windows")]
        if let Some(preview) = &self.preview {
            return crate::performance::WebMemory::sample(preview.processes()?);
        }
        None
    }

    pub fn close_preview(&mut self) {
        self.discovery_at = None;
        self.preview_auto_open_blocked = false;
        // Async artwork actions belong to the view that issued them.
        self.view_epoch = self.view_epoch.wrapping_add(1);
        self.external_pending = false;
        self.notice = None;
        self.error = None;
        if let Some(preview) = self.preview.take() {
            preview.close();
        }
    }

    fn dismiss_preview(&mut self) {
        self.close_preview();
        self.preview_auto_open_blocked = true;
    }
}

impl Drop for DesignUi {
    fn drop(&mut self) {
        self.close_preview();
    }
}

fn label(key: &'static str) -> &'static str {
    conduit::i18n::text_static(key)
}

impl ConduitApp {
    fn design_navigation_target(&self) -> Option<NavigationTarget> {
        Some(NavigationTarget {
            workspace: self.selected_workspace_path()?,
            session: self.selected_session,
        })
    }

    pub(super) fn remember_coding_target(&mut self) {
        if self.design_ui.mode != WorkMode::Coding {
            return;
        }
        let Some(target) = self.design_navigation_target() else {
            return;
        };
        if self.store.ui.last_coding_target.as_ref() != Some(&target)
            || self.store.ui.last_work_mode != WorkMode::Coding
        {
            self.store.ui.last_coding_target = Some(target);
            self.store.ui.last_work_mode = WorkMode::Coding;
            self.dirty = true;
        }
    }

    fn restore_design_navigation(
        &mut self,
        target: NavigationTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match self.mode_workspace(&target.workspace, target.session) {
            Ok(index) => self.switch_mode_target(index, target.session, window, cx),
            Err(reason) => self.mode_target_unavailable(reason, window, cx),
        }
    }

    pub(super) fn design_pending_session(&self, id: u64) -> bool {
        self.design_ui.pending_save.as_ref().is_some_and(|save| {
            save.created
                .as_ref()
                .is_some_and(|created| created.target.session == Some(id))
        })
    }

    pub(super) fn design_session_navigated(&mut self) {
        if self.design_ui.mode == WorkMode::Design
            && self
                .design_project()
                .is_some_and(|p| p.design_session != self.selected_session)
        {
            self.design_ui.close_preview();
            self.design_ui.mode = WorkMode::Coding;
            self.store.ui.last_work_mode = WorkMode::Coding;
            self.design_ui.coding_context = self.design_navigation_target();
        }
    }

    fn restore_design_drafts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The ordinary exit recovery owns edited drafts. A crash immediately
        // after handoff can recover the initial draft from the durable binding.
        for project in &self.store.design.projects {
            if project.ensure_supported().is_err() {
                continue;
            }
            for binding in project
                .implementation
                .iter()
                .chain(&project.implementation_history)
            {
                if !self.drafts.contains_key(&binding.coding_session)
                    && self
                        .session_control
                        .locate(&self.store.workspaces, binding.coding_session)
                        .is_some_and(|(w, s)| {
                            let workspace = &self.store.workspaces[w];
                            startup::same_workspace(&workspace.path, &project.workspace)
                                && workspace.sessions[s].message_count() == 0
                        })
                    && let Some(revision) = project.revision(&binding.revision_id)
                {
                    self.drafts.insert(
                        binding.coding_session,
                        crate::design::handoff_prompt(project, revision),
                    );
                }
            }
        }
        if let Some(id) = self.selected_session
            && let Some(draft) = self.drafts.get(&id).cloned()
        {
            self.input
                .update(cx, |input, cx| input.set_value(draft, window, cx));
        }
    }

    fn design_project(&self) -> Option<&DesignProject> {
        self.store
            .design
            .selected_project
            .and_then(|id| self.store.design.project(id))
    }

    pub(super) fn design_save_pending(&self) -> bool {
        self.design_ui.pending_save.is_some()
    }

    pub(super) fn set_work_mode(
        &mut self,
        mode: WorkMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_enter_mode(mode) || mode == self.design_ui.mode {
            return;
        }
        if mode == WorkMode::Design
            && let Some(id) = self.store.design.selected_project
        {
            self.select_design_project(id, window, cx);
            return;
        }
        if mode == WorkMode::Coding
            && let Some(target) = self.design_ui.coding_context.clone()
        {
            self.enter_coding_target(&target.workspace, target.session, window, cx);
            return;
        }
        self.change_mode(mode);
        if mode != WorkMode::Home {
            // The unbound workbench is a picker. Wait for an explicit workspace.
            self.clear_workspace_selection(window, cx);
        }
        self.persist();
        cx.notify();
    }

    fn can_enter_mode(&self, mode: WorkMode) -> bool {
        !self.closing
            && !self.design_save_pending()
            && !(mode == WorkMode::Design && self.design_ui.busy)
    }

    fn change_mode(&mut self, mode: WorkMode) {
        if self.design_ui.mode == WorkMode::Coding && mode != WorkMode::Coding {
            self.design_ui.coding_context = self.design_navigation_target();
        }
        self.design_ui.close_preview();
        self.design_ui.mode = mode;
        self.design_ui.home_reason = None;
        self.store.ui.last_work_mode = mode;
    }

    fn mode_target_unavailable(
        &mut self,
        reason: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_mode(WorkMode::Home);
        if self
            .design_ui
            .coding_context
            .as_ref()
            .is_some_and(|target| {
                self.mode_workspace(&target.workspace, target.session)
                    .is_err()
            })
        {
            self.design_ui.coding_context = None;
        }
        self.design_ui.home_reason = Some(reason);
        self.clear_workspace_selection(window, cx);
        self.persist();
        cx.notify();
    }

    fn switch_mode_target(
        &mut self,
        index: usize,
        session: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same_editor =
            self.selected_workspace == Some(index) && self.selected_session == session;
        let selection = same_editor.then(|| self.input.read(cx).selected_range());
        if let Some(id) = session {
            self.detach_reference_chat(id, cx);
        }
        self.switch(index, session, window, cx);
        if let Some(selection) = selection {
            self.input
                .update(cx, |input, cx| input.set_selected_range(selection, cx));
        }
    }

    fn enter_coding_target(
        &mut self,
        workspace: &Path,
        session: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_enter_mode(WorkMode::Coding)
            || session.is_some_and(|id| {
                self.pending_new_session(id) || self.store.design.conversation_owner(id).is_some()
            })
        {
            return false;
        }
        let index = match self.mode_workspace(workspace, session) {
            Ok(index) => index,
            Err(reason) => {
                self.mode_target_unavailable(reason, window, cx);
                return false;
            }
        };
        self.change_mode(WorkMode::Coding);
        self.switch_mode_target(index, session, window, cx);
        self.design_ui.coding_context = self.design_navigation_target();
        self.persist();
        cx.notify();
        true
    }

    fn select_design_project(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.select_project_conversation(id, None, window, cx)
    }

    fn select_project_conversation(
        &mut self,
        id: u64,
        historical: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_enter_mode(WorkMode::Design) || self.composer_save_pending() {
            return false;
        }
        let (index, session) = match self.design_conversation_target(id, historical) {
            Ok(target) => target,
            Err(reason) => {
                if historical.is_some() {
                    return false;
                }
                if self.store.design.selected_project == Some(id) {
                    self.store.design.selected_project = None;
                }
                self.mode_target_unavailable(reason, window, cx);
                return false;
            }
        };
        if session
            .is_some_and(|id| self.pending_new_session(id) || self.session_draft_save_pending(id))
        {
            return false;
        }
        let same_project = self.design_ui.mode == WorkMode::Design
            && self.store.design.selected_project == Some(id);
        if session.is_some_and(|session| {
            self.store
                .design
                .activate_conversation(id, session)
                .is_err()
        }) || self.store.design.select_project(id).is_err()
        {
            self.mode_target_unavailable("design.project_missing", window, cx);
            return false;
        }
        if !same_project {
            self.change_mode(WorkMode::Design);
        }
        self.design_ui.error = None;
        self.switch_mode_target(index, session, window, cx);
        self.persist();
        cx.notify();
        true
    }

    pub(super) fn poll_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_media_tools(window, cx);
        if let Some(result) = self
            .design_ui
            .pending_save
            .as_ref()
            .and_then(|save| save.receipt.poll())
        {
            let save = self.design_ui.pending_save.take().unwrap();
            match result {
                Ok(()) => {
                    self.design_ui.notice = Some(label("design.saved").into());
                    if let Some(target) = save.coding_session {
                        self.enter_coding_target(&target.workspace, target.session, window, cx);
                    }
                }
                Err(error) => {
                    self.rollback_design(save.previous, save.created, window, cx);
                    self.design_ui.error = Some(error);
                    self.persist();
                }
            }
            cx.notify();
        }
        self.poll_design_storage(window, cx);
        self.ensure_design_preview(window, cx);
        if let Some(preview) = self.design_ui.preview.clone() {
            preview.visible(self.design_preview_visible(window, cx));
            preview.poll_live();
            if preview.changed() {
                if let Some(index) = preview.board_request() {
                    self.select_design_board(index, window, cx);
                }
                if let Some(error) = preview.error() {
                    self.design_ui.error = Some(error);
                }
                if let Some(annotation) = preview.annotation() {
                    self.apply_design_annotation(&annotation, window, cx);
                }
                cx.notify();
            }
            if self.writable
                && !self.closing
                && !self.design_ui.busy
                && !self.design_save_pending()
                && let files = preview.discovered()
                && !files.is_empty()
                && let Some(id) = self
                    .design_project()
                    .filter(|p| p.viewed_revision.is_none())
                    .map(|p| p.id)
            {
                let previous = self.store.design.clone();
                let project = self.store.design.project_mut(id).unwrap();
                match project.append_artboards(&files) {
                    Ok(true) => {
                        self.save_design(previous, None, None, window, cx);
                    }
                    Ok(false) => {}
                    Err(error) => {
                        self.design_ui.error = Some(error);
                        cx.notify();
                    }
                }
            }
            // Import and directory discovery use confirmed saves. Do not show a new
            // board before the save succeeds, since failure restores the old list.
            if !self.closing
                && !self.design_ui.busy
                && !self.design_save_pending()
                && let Some(project) = self.design_project()
                && project.viewed_revision.is_none()
                && !preview.sync_boards(project)
            {
                self.open_design_preview(window, cx);
            }
        }
    }

    fn save_design(
        &mut self,
        previous: DesignState,
        coding_session: Option<NavigationTarget>,
        created: Option<CreatedSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.store.ui.last_work_mode = self.design_ui.mode;
        match self.persist_confirmed() {
            Ok(receipt) => {
                self.design_ui.pending_save = Some(PendingSave {
                    receipt,
                    previous,
                    coding_session,
                    created,
                })
            }
            Err(error) => {
                self.rollback_design(previous, created, window, cx);
                self.design_ui.error = Some(error);
                self.persist();
            }
        }
        cx.notify();
    }

    fn rollback_design(
        &mut self,
        previous: DesignState,
        created: Option<CreatedSession>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conversation_project = created
            .as_ref()
            .and_then(|c| c.target.session)
            .and_then(|s| self.store.design.conversation_owner(s))
            .map(|p| p.id)
            .filter(|id| previous.project(*id).is_some());
        self.store.design = previous;
        let Some(created) = created else {
            return;
        };
        let Some(session) = created.target.session else {
            return;
        };
        let selected = self.selected_session == Some(session);
        let draft = if selected {
            self.input.read(cx).value().to_string()
        } else {
            self.drafts.get(&session).cloned().unwrap_or_default()
        };
        let has_attachments = self
            .composer_files
            .iter()
            .any(|(target, files)| target.session == Some(session) && !files.references.is_empty());
        let untouched = draft == created.draft
            && !has_attachments
            && self
                .session(session)
                .is_some_and(|s| s.message_count() == 0)
            && !self.session_control.runs.contains_key(&session);
        if !untouched {
            // An editor can change while disk I/O is pending. Preserve that work
            // as an ordinary, unbound conversation, including its task/materials.
            self.drafts.insert(session, draft);
            // An edited extra conversation still has its original project. Keep
            // the draft there for retry when persistence becomes available.
            if let Some(project) = conversation_project {
                let _ = self.store.design.activate_conversation(project, session);
                return;
            }
            if selected {
                self.change_mode(WorkMode::Coding);
                self.design_ui.coding_context = Some(created.target);
            }
            return;
        }
        if selected {
            self.store.ui.last_work_mode = created.previous_mode;
            self.design_ui.mode = created.previous_mode;
            if let Some(target) = created.previous_context {
                self.restore_design_navigation(target, window, cx);
            }
            if self.selected_session == Some(session) {
                if let Some(index) = self
                    .selected_workspace
                    .filter(|index| *index < self.store.workspaces.len())
                {
                    self.switch(index, None, window, cx);
                } else {
                    self.selected_session = None;
                    self.input
                        .update(cx, |input, cx| input.set_value("", window, cx));
                }
            }
        }
        {
            for workspace in &mut self.store.workspaces {
                workspace.sessions.retain(|s| s.id != session);
            }
            for task in &mut self.store.workflow.tasks {
                task.sessions.retain(|id| *id != session);
            }
            self.drafts.remove(&session);
            self.open_tabs
                .retain(|tab| *tab != DocumentTab::Chat(session));
            if let Some(task) = created.task {
                self.store.workflow.tasks.retain(|t| t.id != task);
            }
        }
    }
}
