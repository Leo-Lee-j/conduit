use super::*;

impl ConduitApp {
    pub(in crate::app) fn design_chat_is_visible(&self, session: u64) -> bool {
        self.design_ui.chat_pane_visible()
            && self.selected_session == Some(session)
            && self
                .design_project()
                .is_some_and(|p| p.design_session == Some(session))
    }

    // Resolve the clicked conversation, independently of either mode's last selection.
    pub(in crate::app) fn open_activity_session(
        &mut self,
        session: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((workspace, _)) = self.session_control.locate(&self.store.workspaces, session)
        else {
            return false;
        };
        let path = &self.store.workspaces[workspace].path;
        if let Some(project) = self.store.design.conversation_owner(session) {
            if !startup::same_workspace(&project.workspace, path) {
                return false;
            }
            let opened = self.select_project_conversation(project.id, Some(session), window, cx);
            if opened {
                self.show_design_chat_pane(window, cx);
            }
            return opened;
        }
        let path = path.clone();
        self.enter_coding_target(&path, Some(session), window, cx)
    }

    pub(in crate::app) fn open_notification_workspace(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.design_ui.mode != WorkMode::Coding {
            return self.enter_coding_target(path, None, window, cx);
        }
        let Some(index) = self.store.workspaces.iter().position(|w| w.path == path) else {
            return false;
        };
        self.switch(index, None, window, cx);
        true
    }

    pub(super) fn recent_coding_session(&self, path: &Path) -> Option<u64> {
        let workspace = self
            .store
            .workspaces
            .iter()
            .find(|w| startup::same_workspace(&w.path, path))?;
        let design_sessions: HashSet<_> = self
            .store
            .design
            .projects
            .iter()
            .filter(|project| startup::same_workspace(&project.workspace, path))
            .flat_map(DesignProject::conversations)
            .collect();
        let eligible = |session: &&crate::domain::SessionRecord| {
            !session.archived && !session.is_subagent && !design_sessions.contains(&session.id)
        };
        let remembered = self
            .design_ui
            .coding_context
            .as_ref()
            .filter(|target| startup::same_workspace(&target.workspace, path))
            .and_then(|target| target.session);
        workspace
            .sessions
            .iter()
            .filter(eligible)
            .max_by_key(|s| (Some(s.id) == remembered, s.last_activity_at(), s.id))
            .map(|session| session.id)
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{Event, WorkMode};
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        cx.run_until_parked();
    }

    #[gpui_kit::test]
    fn home_routes_approval_to_design_and_keeps_finished_coding_unread(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (app, cx, root) = crate::app::queue::tests::fixture(cx, "home-activity");
        let (design_session, _design_sender) = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let coding = crate::app::queue::tests::running(app, 1);
                app.input
                    .update(cx, |input, cx| input.set_value("coding draft", window, cx));
                app.set_work_mode(WorkMode::Design, window, cx);
                app.create_design(
                    &root,
                    "Settings".into(),
                    "Preview".into(),
                    vec![],
                    window,
                    cx,
                )
                .unwrap();
                app.persistence.flush();
                app.poll_design(window, cx);
                let session = app.selected_session.unwrap();
                let design = crate::app::queue::tests::running(app, session);
                app.input
                    .update(cx, |input, cx| input.set_value("design draft", window, cx));
                app.set_work_mode(WorkMode::Home, window, cx);
                coding
                    .send(Event::Finished {
                        error: None,
                        cancelled: false,
                    })
                    .unwrap();
                design
                    .send(Event::Approval(crate::protocol::Approval {
                        id: "home-approval".into(),
                        title: "Review change".into(),
                        detail: String::new(),
                        wire_id: serde_json::json!(1),
                        input: serde_json::json!({}),
                        allow_once: true,
                        kind: crate::protocol::ApprovalKind::ClaudeTool,
                    }))
                    .unwrap();
                app.poll_streams(window, cx);
                assert_eq!(app.design_ui.mode, WorkMode::Home);
                assert!(!app.session_is_visible(session));
                assert!(app.session_control.unread_completed.contains(&1));
                assert!(app.design_ui.preview.is_none());
                (session, design)
            })
        });
        cx.simulate_resize(size(px(1050.), px(850.)));
        draw(cx);
        assert!(cx.debug_bounds("workspace-active-task-1").is_some());
        let selector = format!("workspace-active-task-{design_session}");
        let row = cx.debug_bounds(selector.leak()).unwrap().center();
        cx.simulate_mouse_down(row, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(row, MouseButton::Left, Modifiers::default());
        draw(cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                assert_eq!(app.design_ui.mode, WorkMode::Design);
                assert_eq!(app.selected_session, Some(design_session));
                assert!(app.session_is_visible(design_session));
                assert_eq!(app.input.read(cx).value().as_ref(), "design draft");
                assert!(
                    !app.session_control.runs[&design_session]
                        .approvals
                        .is_empty()
                );
                assert!(app.design_ui.preview.is_none());
                app.set_work_mode(WorkMode::Home, window, cx);
                assert!(app.open_activity_session(1, window, cx));
                assert_eq!(app.design_ui.mode, WorkMode::Coding);
                assert_eq!(app.input.read(cx).value().as_ref(), "coding draft");
                assert!(!app.session_control.unread_completed.contains(&1));
                app.session_control.runs.clear();
                app.persistence.flush();
            })
        });
    }
}
