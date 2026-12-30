//! The picker owns its form. Browsing workspaces never changes the live editor.
use super::*;
use crate::workspace_files::display_path;

struct ProjectPicker {
    host: Entity<ConduitApp>,
    form: Option<Entity<actions::DesignForm>>,
    error: Option<String>,
}

impl ConduitApp {
    pub(in crate::app::design_mode) fn project_picker_ready(&self) -> bool {
        self.design_ui.mode == WorkMode::Design
            && self.can_enter_mode(WorkMode::Design)
            && !self.composer_save_pending()
            && !self
                .selected_session
                .is_some_and(|id| self.pending_new_session(id))
    }

    pub(in crate::app) fn design_project_picker_entry(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.design_ui.mode != WorkMode::Design {
            return None;
        }
        let project = self.design_project();
        let workspace = self.selected_workspace_path();
        let name = project.map_or(label("sidebar.projects"), |p| p.title.as_str());
        let path = workspace.as_deref().map(display_path);
        Some(
            h_flex()
                .min_w_0()
                .gap_1()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    Button::new("design-project-picker")
                        .debug_selector(|| "design-project-picker".into())
                        .small()
                        .compact()
                        .ghost()
                        .max_w(px(200.))
                        .icon(IconName::ChevronDown)
                        .label(name.to_owned())
                        .tooltip(path.map_or_else(
                            || label("design.choose_workspace").to_owned(),
                            |path| format!("{name}\n{path}"),
                        ))
                        .disabled(!self.project_picker_ready())
                        .on_click(
                            cx.listener(|app, _, window, cx| app.open_project_picker(window, cx)),
                        ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn design_new_project_button(&self, cx: &mut Context<Self>) -> AnyElement {
        Button::new("design-new-project")
            .debug_selector(|| "design-new-project".into())
            .small()
            .outline()
            .icon(IconName::Plus)
            .label(label("design.new"))
            .disabled(!self.writable || !self.project_picker_ready())
            .on_click(cx.listener(|app, _, window, cx| {
                if app.selected_workspace.is_some() {
                    app.new_design_dialog(window, cx);
                } else {
                    app.open_project_picker(window, cx);
                }
            }))
            .into_any_element()
    }

    fn open_project_picker(&self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.project_picker_ready() || window.has_active_dialog(cx) {
            return;
        }
        if let Some(preview) = &self.design_ui.preview {
            preview.visible(false);
        }
        let host = cx.entity();
        let picker = cx.new(|cx| {
            cx.observe(&host, |_, _, cx| cx.notify()).detach();
            ProjectPicker {
                host,
                form: None,
                error: None,
            }
        });
        window.open_dialog(cx, move |dialog, window, cx| {
            let title = if picker.read(cx).form.is_some() {
                "design.new"
            } else {
                "sidebar.projects"
            };
            let picker = picker.clone();
            dialog
                .title(label(title))
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(600.)))
                .content(move |content, _, _| content.child(picker.clone()))
        });
    }
}

impl ProjectPicker {
    fn open_project(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.host.update(cx, |app, cx| {
            if !app.project_picker_ready() {
                return Err("workflow.unavailable");
            }
            // Reject stale rows in place, keeping the current project and preview.
            let (index, session) = app.design_mode_target(id)?;
            if session
                .is_some_and(|id| app.pending_new_session(id) || app.session_draft_save_pending(id))
            {
                return Err("workflow.unavailable");
            }
            let already_here = app.store.design.selected_project == Some(id)
                && app.selected_workspace == Some(index)
                && app.selected_session == session;
            if already_here || app.select_design_project(id, window, cx) {
                Ok(())
            } else {
                Err("workflow.unavailable")
            }
        });
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(key) => {
                self.error = Some(label(key).into());
                cx.notify();
            }
        }
    }

    fn new_in(&mut self, workspace: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.host.read(cx);
        if !app.project_picker_ready() || !app.writable {
            return;
        }
        if let Err(key) = app.mode_workspace(workspace, None) {
            self.error = Some(label(key).into());
        } else {
            self.error = None;
            let workspace = workspace.to_owned();
            let host = self.host.clone();
            self.form = Some(cx.new(|cx| actions::DesignForm::new(host, workspace, window, cx)));
        }
        cx.notify();
    }

    fn list(&self, cx: &Context<Self>) -> Div {
        let app = self.host.read(cx);
        let ready = app.project_picker_ready();
        let mut list = v_flex()
            .gap_2()
            .child(div().font_semibold().child(label("search.all_workspaces")));
        for workspace in &app.store.workspaces {
            let path = workspace.path.clone();
            let display = display_path(&path);
            list = list.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().text_sm().child(display.clone()))
                    .child(
                        Button::new(SharedString::from(format!("design-picker-new-{display}")))
                            .small()
                            .outline()
                            .label(label("design.new"))
                            .disabled(!ready || !app.writable)
                            .on_click(cx.listener(move |picker, _, window, cx| {
                                picker.new_in(&path, window, cx)
                            })),
                    ),
            );
        }
        if app.store.workspaces.is_empty() {
            list = list.child(label("design.choose_workspace"));
        }
        if !app.store.design.projects.is_empty() {
            list = list.child(
                div()
                    .mt_2()
                    .font_semibold()
                    .child(label("sidebar.projects")),
            );
        }
        for project in app.store.design.projects.iter().rev() {
            let id = project.id;
            let path = display_path(&project.workspace);
            list = list.child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_semibold().child(project.title.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette().muted))
                                    .child(label(if project.ensure_supported().is_err() {
                                        "design.type_unavailable"
                                    } else {
                                        project.project_type.label_key()
                                    })),
                            )
                            .child(div().text_xs().text_color(rgb(palette().muted)).child(path)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("design-picker-project-{id}")))
                            .debug_selector(move || format!("design-picker-project-{id}"))
                            .small()
                            .ghost()
                            .label(label("design.enter"))
                            .selected(app.store.design.selected_project == Some(id))
                            .disabled(
                                !ready
                                    || project.ensure_supported().is_err()
                                    || project.design_session.is_some_and(|s| {
                                        app.pending_new_session(s)
                                            || app.session_draft_save_pending(s)
                                    }),
                            )
                            .on_click(cx.listener(move |picker, _, window, cx| {
                                picker.open_project(id, window, cx)
                            })),
                    ),
            );
        }
        list
    }
}

impl Render for ProjectPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(form) = &self.form {
            return form.clone().into_any_element();
        }
        v_flex()
            .id("design-picker-content")
            .gap_3()
            .max_h((window.viewport_size().height - px(190.)).clamp(px(90.), px(540.)))
            .overflow_y_scroll()
            .child(self.list(cx))
            .children(self.error.clone().map(|error| {
                div()
                    .text_xs()
                    .text_color(rgb(palette().warning_text))
                    .child(error)
            }))
            .into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "project_picker_tests.rs"]
mod tests;
