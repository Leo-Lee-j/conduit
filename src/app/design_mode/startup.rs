//! Resolve the original launcher and recovery targets before entering a workbench.
use super::*;

const NO_TARGET: &str = "design.startup_target_missing";
const WORKSPACE: &str = "design.workspace_missing";
const DIRECTORY: &str = "design.directory_unavailable";
const PROJECT: &str = "design.project_missing";
const SESSION: &str = "design.session_unavailable";

// Store::load canonicalizes registered paths. Older Windows bookmarks can use
// the same absolute directory without the verbatim prefix. Compare components,
// never follow a renamed path or a new junction to a different registered ID.
pub(super) fn same_workspace(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let (mut l, mut r) = (left.components(), right.components());
        let (Some(Component::Prefix(a)), Some(Component::Prefix(b))) = (l.next(), r.next()) else {
            return false;
        };
        let same_prefix = match (a.kind(), b.kind()) {
            (Prefix::Disk(a), Prefix::VerbatimDisk(b))
            | (Prefix::VerbatimDisk(a), Prefix::Disk(b)) => a == b,
            (Prefix::UNC(a, b), Prefix::VerbatimUNC(c, d))
            | (Prefix::VerbatimUNC(a, b), Prefix::UNC(c, d)) => a == c && b == d,
            _ => false,
        };
        same_prefix && l.eq(r)
    }
    #[cfg(not(windows))]
    false
}

impl ConduitApp {
    pub(super) fn mode_workspace(
        &self,
        path: &Path,
        session: Option<u64>,
    ) -> Result<usize, &'static str> {
        // Workspace paths are stable navigation IDs; following an unregistered
        // alias here could redirect a stale bookmark to a different workspace.
        let index = self
            .store
            .workspaces
            .iter()
            .position(|w| same_workspace(&w.path, path))
            .ok_or(WORKSPACE)?;
        let workspace = &self.store.workspaces[index];
        if std::fs::read_dir(&workspace.path).is_err() {
            return Err(DIRECTORY);
        }
        if session.is_some_and(|id| {
            !workspace
                .visible_sessions()
                .any(|s| s.id == id && !s.archived)
        }) {
            return Err(SESSION);
        }
        Ok(index)
    }

    pub(super) fn design_mode_target(&self, id: u64) -> Result<(usize, Option<u64>), &'static str> {
        self.design_conversation_target(id, None)
    }

    pub(super) fn design_conversation_target(
        &self,
        id: u64,
        historical: Option<u64>,
    ) -> Result<(usize, Option<u64>), &'static str> {
        let project = self.store.design.project(id).ok_or(PROJECT)?;
        project
            .ensure_supported()
            .map_err(|_| "design.type_unavailable")?;
        if !self.store.workflow.tasks.iter().any(|task| {
            task.id == project.task_id
                && same_workspace(&task.workspace, &project.workspace)
                && !task.archived
        }) {
            return Err(PROJECT);
        }
        let session = historical.or(project.design_session);
        if session.is_some_and(|id| !project.owns_conversation(id)) {
            return Err(SESSION);
        }
        Ok((self.mode_workspace(&project.workspace, session)?, session))
    }

    pub(in crate::app) fn finish_mode_startup(
        &mut self,
        explicit_route: bool,
        recovered: Option<NavigationTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.restore_design_drafts(window, cx);
        if explicit_route {
            if let Some(id) = self.selected_session
                && self.store.design.conversation_owner(id).is_some()
                && let Some(path) = self.selected_workspace_path()
            {
                let coding = self.recent_coding_session(&path);
                self.enter_coding_target(&path, coding, window, cx);
                return;
            }
            self.design_ui.mode = WorkMode::Coding;
            self.design_ui.coding_context = self.design_navigation_target();
            self.remember_coding_target();
            return;
        }
        if !self.store.ui.remember_work_mode {
            return;
        }
        match self.store.ui.last_work_mode {
            WorkMode::Home => {}
            WorkMode::Design => {
                if let Some(id) = self.store.design.selected_project {
                    self.select_design_project(id, window, cx);
                } else {
                    self.mode_target_unavailable(PROJECT, window, cx);
                }
            }
            WorkMode::Coding => {
                // A newer durable selection wins over an exit snapshot left by
                // an older run. Legacy installs can recover their last opened
                // conversation even if the one-shot snapshot has been consumed.
                let target = self
                    .store
                    .ui
                    .last_coding_target
                    .clone()
                    .or(recovered)
                    .or_else(|| {
                        let id = *self.store.ui.recent_sessions.first()?;
                        let workspace = self
                            .store
                            .workspaces
                            .iter()
                            .find(|w| w.sessions.iter().any(|s| s.id == id))?;
                        Some(NavigationTarget {
                            workspace: workspace.path.clone(),
                            session: Some(id),
                        })
                    });
                let Some(target) = target else {
                    self.mode_target_unavailable(NO_TARGET, window, cx);
                    return;
                };
                let mut target = target;
                if target
                    .session
                    .is_some_and(|id| self.store.design.conversation_owner(id).is_some())
                {
                    target.session = self.recent_coding_session(&target.workspace);
                }
                match self.mode_workspace(&target.workspace, target.session) {
                    Ok(index) => {
                        self.design_ui.mode = WorkMode::Coding;
                        // Keep the child route and editor restored with the drafts.
                        self.switch_context(index, target.session, true, window, cx);
                        self.ensure_child_editor(window, cx);
                        self.design_ui.coding_context = self.design_navigation_target();
                    }
                    Err(reason) => self.mode_target_unavailable(reason, window, cx),
                }
            }
        }
    }
}
