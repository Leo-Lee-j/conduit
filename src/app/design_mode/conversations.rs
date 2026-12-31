//! Project-owned chat creation, history and navigation.
use super::*;

mod manage;
mod menu;

pub(super) fn context_draft(
    task: &crate::workflow::WorkItem,
    project: Option<&DesignProject>,
) -> Result<String, String> {
    if let Some(project) = project {
        project.ensure_supported()?;
    }
    let project_type = project
        .map(|p| &p.project_type)
        .unwrap_or(&crate::design::ProjectType::WebPrototype);
    let mut draft = project_type.handler()?.design_prompt(task);
    if let Some(project) = project
        && let Ok(directory) = project.working_directory(Store::path().parent().unwrap())
    {
        draft.push_str(&format!(
            "\n\n{}: {}",
            label("design.working_directory"),
            directory.display()
        ));
    }
    if let Some(project) = project
        && let Some(root) = &project.source_root
    {
        draft.push_str(&format!(
            "\n\n{}: {}",
            label("design.source_directory"),
            root.display()
        ));
        if let Some(entry) = &project.entry {
            draft.push_str(&format!(
                "\n{}: {}",
                label("design.revision_entry"),
                entry.display()
            ));
        }
    }
    Ok(draft)
}

impl ConduitApp {
    pub(in crate::app) fn session_in_mode_history(&self, id: u64) -> bool {
        match self.design_ui.mode {
            WorkMode::Home => true,
            WorkMode::Design => self
                .design_project()
                .is_some_and(|p| p.owns_conversation(id)),
            WorkMode::Coding => self.store.design.conversation_owner(id).is_none(),
        }
    }

    pub(in crate::app) fn mode_recent_sessions(&self) -> Vec<u64> {
        if self.design_ui.mode == WorkMode::Design {
            return self
                .design_project()
                .into_iter()
                .flat_map(DesignProject::conversations)
                .collect();
        }
        self.store
            .ui
            .recent_sessions
            .iter()
            .copied()
            .filter(|id| self.session_in_mode_history(*id))
            .collect()
    }

    /// Common tab/search navigation can carry a Design ID, including one from
    /// an older store. Resolve it before touching either pane's editor.
    pub(in crate::app) fn route_design_conversation(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(owner) = self.store.design.conversation_owner(id) else {
            return false;
        };
        if self.design_ui.mode == WorkMode::Design
            && self.store.design.selected_project == Some(owner.id)
            && owner.design_session == Some(id)
        {
            return false;
        }
        let project = owner.id;
        self.select_project_conversation(project, Some(id), window, cx);
        true
    }

    pub(in crate::app) fn new_design_conversation(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.design_ui.mode != WorkMode::Design
            || !self.writable
            || !self.can_enter_mode(WorkMode::Design)
            || self.composer_save_pending()
        {
            return;
        }
        let Some(project) = self.design_project() else {
            return;
        };
        let (project_id, task_id) = (project.id, project.task_id);
        if !matches!(self.design_mode_target(project_id), Ok((workspace, id)) if workspace == index && id == self.selected_session)
        {
            return;
        }
        let Some(task) = self
            .store
            .workflow
            .tasks
            .iter()
            .position(|t| t.id == task_id)
        else {
            return;
        };
        let draft = match context_draft(&self.store.workflow.tasks[task], Some(project)) {
            Ok(draft) => draft,
            Err(error) => {
                self.design_ui.error = Some(error);
                cx.notify();
                return;
            }
        };
        if draft.len() > crate::workflow::MAX_CONTEXT_BYTES {
            self.design_ui.error = Some(label("workflow.context_limit").into());
            cx.notify();
            return;
        }
        let previous_context = self.design_navigation_target();
        let previous = self.store.design.clone();
        let provider = self.new_session_provider;
        let mut session = self.prepare_workspace_session(index, provider, true);
        session.permission = self.store.ui.default_session_permission;
        let id = session.id;
        if let Err(error) = self.store.design.activate_conversation(project_id, id) {
            self.design_ui.error = Some(error);
            cx.notify();
            return;
        }
        let workspace = &mut self.store.workspaces[index];
        let target = NavigationTarget {
            workspace: workspace.path.clone(),
            session: Some(id),
        };
        workspace.sessions.insert(0, session);
        self.next_id = id + 1;
        self.session_control.changed(id);
        self.store.workflow.tasks[task].sessions.push(id);
        self.drafts.insert(id, draft.clone());
        self.switch_mode_target(index, Some(id), window, cx);
        self.show_design_chat_pane(window, cx);
        self.save_design(
            previous,
            None,
            Some(CreatedSession {
                target,
                task: None,
                draft,
                previous_context,
                previous_mode: WorkMode::Design,
            }),
            window,
            cx,
        );
    }

    pub(in crate::app::design_mode) fn design_conversations_button(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(project) = self.design_project() else {
            return div().into_any_element();
        };
        let project_id = project.id;
        let epoch = self.design_ui.view_epoch;
        let owner = cx.entity();
        let trigger = Button::new("design-conversations")
            .debug_selector(|| "design-conversations".into())
            .small()
            .compact()
            .ghost()
            .label(label("design.conversations"))
            .icon(IconName::ChevronDown)
            .disabled(!self.can_enter_mode(WorkMode::Design) || self.composer_save_pending())
            .on_click(|_, _, cx| cx.stop_propagation());
        Popover::new(("design-conversations-dropdown", project_id))
            .anchor(Anchor::TopRight)
            .p_2()
            .trigger(trigger)
            .on_open_change(cx.listener(|_, _, _, cx| cx.notify()))
            .content(move |_, window, cx| {
                let popover = cx.entity().downgrade();
                window.use_keyed_state(
                    ("design-conversations-list", project_id),
                    cx,
                    |window, cx| {
                        menu::ConversationMenu::new(
                            owner.clone(),
                            project_id,
                            epoch,
                            popover,
                            window,
                            cx,
                        )
                    },
                )
            })
            .into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod dropdown_tests;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;
