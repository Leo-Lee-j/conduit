use super::*;

impl ConduitApp {
    pub(super) fn can_manage_design_conversation(&self, id: u64, cx: &App) -> bool {
        self.writable
            && self.design_ui.mode == WorkMode::Design
            && self.can_enter_mode(WorkMode::Design)
            && !self.composer_save_pending()
            && self
                .design_project()
                .is_some_and(|p| p.owns_conversation(id))
            && self
                .session(id)
                .is_some_and(|s| !s.archived && !s.is_subagent)
            && !self.session_busy(id)
            && !self.session_draft_save_pending(id)
            && !self.session_control.queue_saves.contains_key(&id)
            && !self.child_draft_pending(id, cx)
            && !self
                .store
                .child_commands
                .iter()
                .any(|command| command.root == id)
            && !self.store.child_bindings.iter().any(|(child, binding)| {
                binding.root == id
                    && (self.session_busy(*child)
                        || self.session_control.queue_saves.contains_key(child))
            })
    }

    /// Conversation lifecycle never removes a project's artwork or revisions.
    pub(super) fn remove_design_conversation(
        &mut self,
        id: u64,
        archive: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_manage_design_conversation(id, cx) {
            return false;
        }
        let project = self.design_project().unwrap();
        let project_id = project.id;
        let next = project.conversations().find(|other| {
            *other != id
                && self
                    .session(*other)
                    .is_some_and(|s| !s.archived && !s.is_subagent)
        });
        let Ok(workspace) = self.mode_workspace(&project.workspace, next) else {
            return false;
        };
        if next.is_some_and(|next| {
            self.pending_new_session(next) || self.session_draft_save_pending(next)
        }) {
            return false;
        }
        let project = self.store.design.project_mut(project_id).unwrap();
        if project.design_session == Some(id) {
            project.design_session = next;
            project
                .design_session_history
                .retain(|other| Some(*other) != next);
            if archive {
                project.design_session_history.push(id);
            }
        }
        if !archive {
            project.design_session_history.retain(|other| *other != id);
        }
        if self.selected_session == Some(id) {
            // switch_mode_target saves the outgoing draft and restores the next
            // one. Do this before generic lifecycle code chooses its fallback.
            self.switch_mode_target(workspace, next, window, cx);
            if next.is_none() {
                self.input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
        }
        if archive {
            self.toggle_archive(id, cx);
        } else {
            self.delete_session(id, cx);
            for task in &mut self.store.workflow.tasks {
                task.sessions.retain(|session| *session != id);
            }
        }
        self.persist();
        cx.notify();
        true
    }
}
