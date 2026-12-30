use super::*;

pub(super) struct NewProject {
    pub title: String,
    pub goal: String,
    pub criteria: Vec<crate::workflow::Criterion>,
    pub project_type: crate::design::ProjectType,
}

pub(super) struct DesignForm {
    host: Entity<ConduitApp>,
    pub(super) workspace: PathBuf,
    pub(super) title: Entity<InputState>,
    pub(super) goal: Entity<TextareaState>,
    criteria: Entity<TextareaState>,
    pub(super) project_type: Entity<type_picker::TypePicker>,
    error: Option<String>,
    _title_subscription: Subscription,
}

impl DesignForm {
    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(super) fn new(
        host: Entity<ConduitApp>,
        workspace: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title =
            cx.new(|cx| InputState::new(window, cx).placeholder(label("design.task_title")));
        let title_subscription = cx.observe(&title, |_, _, cx| cx.notify());
        Self {
            host,
            workspace,
            title,
            goal: cx.new(|cx| TextareaState::new(window, cx).placeholder(label("design.goal"))),
            criteria: cx
                .new(|cx| TextareaState::new(window, cx).placeholder(label("design.criteria"))),
            project_type: cx.new(|_| type_picker::TypePicker::default()),
            error: None,
            _title_subscription: title_subscription,
        }
    }

    pub(super) fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().trim().to_owned();
        if title.is_empty() {
            return;
        }
        let project = NewProject {
            title,
            goal: self.goal.read(cx).value().trim().to_owned(),
            criteria: self
                .criteria
                .read(cx)
                .value()
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| crate::workflow::Criterion {
                    text: line.into(),
                    done: false,
                    ..Default::default()
                })
                .collect(),
            project_type: self.project_type.read(cx).selected.clone(),
        };
        let result = self.host.update(cx, |app, cx| {
            if !app.can_create_design_project() {
                return Err(label("workflow.unavailable").to_owned());
            }
            app.create_design_project(&self.workspace, project, window, cx)
        });
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}

impl Render for DesignForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let path = crate::workspace_files::display_path(&self.workspace);
        let name = self
            .workspace
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(&path);
        let missing_title = self.title.read(cx).value().trim().is_empty();
        v_flex()
            .min_w_0()
            .gap_3()
            .child(
                v_flex()
                    .id("design-new-content")
                    .max_h((window.viewport_size().height - px(235.)).clamp(px(100.), px(580.)))
                    .overflow_y_scroll()
                    .gap_3()
                    .child(
                        div()
                            .id("design-new-workspace")
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(rgb(palette().muted))
                            .child(conduit::i18n::format(
                                "design.handoff_workspace",
                                &[("path", name.to_owned())],
                            ))
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(path.clone())
                                    .build(window, cx)
                            }),
                    )
                    .child(
                        div()
                            .debug_selector(|| "design-new-title".into())
                            .child(Input::new(&self.title).h(px(32.))),
                    )
                    .child(self.project_type.clone())
                    .child(
                        div()
                            .debug_selector(|| "design-new-goal".into())
                            .child(Textarea::new(&self.goal).h(px(100.))),
                    )
                    .child(Textarea::new(&self.criteria).h(px(80.))),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .justify_end()
                    .border_t_1()
                    .border_color(rgb(palette().border))
                    .pt_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(rgb(palette().muted))
                            .child(self.error.clone().unwrap_or_else(|| {
                                if missing_title {
                                    label("design.title_required").into()
                                } else {
                                    String::new()
                                }
                            })),
                    )
                    .child(
                        Button::new("design-create")
                            .debug_selector(|| "design-create".into())
                            .label(label("design.create"))
                            .primary()
                            .small()
                            .focus_ring(true)
                            .disabled(
                                missing_title || !self.host.read(cx).can_create_design_project(),
                            )
                            .on_click(cx.listener(|form, _, window, cx| form.create(window, cx))),
                    ),
            )
    }
}

impl ConduitApp {
    pub(super) fn can_create_design_project(&self) -> bool {
        self.writable
            && !self.closing
            && !self.design_ui.busy
            && !self.design_save_pending()
            && self.project_picker_ready()
    }

    pub(super) fn new_design_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable || self.closing || self.design_ui.busy || self.design_save_pending() {
            return;
        }
        let Some(workspace) = self.selected_workspace_path() else {
            self.design_ui.error = Some(label("design.choose_workspace").into());
            cx.notify();
            return;
        };
        if let Some(preview) = &self.design_ui.preview {
            preview.visible(false);
        }
        let host = cx.entity();
        let form = cx.new(|cx| DesignForm::new(host, workspace, window, cx));
        window.open_dialog(cx, move |dialog, window, _| {
            let form = form.clone();
            dialog
                .title(label("design.new"))
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(520.)))
                .content(move |content, _, _| content.child(form.clone()))
        });
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn create_design(
        &mut self,
        workspace: &Path,
        title: String,
        goal: String,
        criteria: Vec<crate::workflow::Criterion>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.create_design_project(
            workspace,
            NewProject {
                title,
                goal,
                criteria,
                project_type: Default::default(),
            },
            window,
            cx,
        )
    }

    pub(super) fn create_design_project(
        &mut self,
        workspace: &Path,
        spec: NewProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let NewProject {
            title,
            goal,
            criteria,
            project_type,
        } = spec;
        project_type.handler()?;
        self.mode_workspace(workspace, None).map_err(label)?;
        let previous_workflow = self.store.workflow.clone();
        let mut candidate_design = self.store.design.clone();
        let coding_context = self.design_ui.coding_context.clone();
        let previous_context = self.design_navigation_target();
        let previous_mode = self.design_ui.mode;
        let task_id = self.store.workflow.save_task(crate::workflow::WorkItem {
            id: 0,
            workspace: workspace.to_owned(),
            title,
            goal,
            criteria,
            branch: None,
            sessions: vec![],
            status: Default::default(),
            archived: false,
            created_at: unix_now(),
            origin: None,
            check_source: None,
            acceptance_revision: 0,
            acceptance_history: vec![],
        })?;
        let task = self
            .store
            .workflow
            .tasks
            .iter()
            .find(|task| task.id == task_id)
            .unwrap()
            .clone();
        let id = match candidate_design.create_project_with_type(&task, None, project_type) {
            Ok(id) => id,
            Err(error) => {
                self.store.workflow = previous_workflow;
                return Err(error);
            }
        };
        if let Err(error) = crate::design::storage::initialize(
            candidate_design.project_mut(id).unwrap(),
            Store::path().parent().unwrap(),
        ) {
            self.store.workflow = previous_workflow;
            return Err(error);
        }
        let prompt = match conversations::context_draft(&task, candidate_design.project(id)) {
            Ok(prompt) => prompt,
            Err(error) => {
                self.store.workflow = previous_workflow;
                return Err(error);
            }
        };
        let session = match self.workflow_session(
            super::super::workflow::SessionDraft {
                workspace,
                provider: self.composer_provider(),
                title: &format!("Design · {}", task.title),
                prompt: &prompt,
                preset: None,
            },
            window,
            cx,
        ) {
            Ok(session) => session,
            Err(error) => {
                self.store.workflow = previous_workflow;
                return Err(error);
            }
        };
        let previous = self.store.design.clone();
        candidate_design.activate_conversation(id, session)?;
        self.store.design = candidate_design;
        self.store
            .workflow
            .tasks
            .iter_mut()
            .find(|task| task.id == task_id)
            .unwrap()
            .sessions
            .push(session);
        self.design_ui.close_preview();
        self.design_ui.mode = WorkMode::Design;
        self.design_ui.coding_context = coding_context;
        self.store.design.selected_project = Some(id);
        self.design_ui.error = None;
        self.save_design(
            previous,
            None,
            Some(CreatedSession {
                target: NavigationTarget {
                    workspace: workspace.to_owned(),
                    session: Some(session),
                },
                task: Some(task_id),
                draft: prompt,
                previous_context,
                previous_mode,
            }),
            window,
            cx,
        );
        Ok(())
    }

    pub(super) fn choose_design_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pick_design_boards(false, window, cx);
    }

    pub(super) fn ensure_design_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing
            || self.design_ui.busy
            || self.design_save_pending()
            || self.design_ui.preview.is_some()
            || self.design_ui.preview_auto_open_blocked
            || !self.design_preview_visible(window, cx)
        {
            return;
        }
        let Some(project) = self.design_project() else {
            return;
        };
        // A failed migration/save must keep its error visible. Do not fall back
        // to opening the legacy source and replace that error with WebView status.
        if self.writable && project.storage.is_none() && project.viewed_revision.is_none() {
            return;
        }
        let has_entry = if project.viewed_revision.is_some() {
            project.viewed().is_some()
        } else {
            project.source_root.is_some() && project.entry.is_some()
        };
        if has_entry && self.design_board_view_matches(project.id, self.design_ui.view_epoch) {
            self.open_design_preview(window, cx);
        }
    }

    pub(super) fn open_design_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.design_ui.mode != WorkMode::Design || self.closing || self.design_ui.busy {
            return;
        }
        let Some(project) = self.design_project().cloned() else {
            return;
        };
        if project.viewed_revision.is_some() && project.viewed().is_none() {
            return;
        }
        // Starting the same view must not invalidate an outstanding file picker
        // or external-browser request. Replacing an existing controller still does.
        if self.design_ui.preview.is_some() {
            self.design_ui.close_preview();
        }
        self.design_ui.preview_auto_open_blocked = true;
        self.design_ui.error = None;
        let data = Store::path().parent().unwrap().to_owned();
        match preview::Preview::open(
            &project,
            &data,
            self.design_ui.mobile,
            gpui_kit::component::Theme::global(cx).is_dark(),
            window,
        ) {
            Ok(preview) => self.design_ui.preview = Some(preview),
            Err(error) => {
                self.design_ui.error = Some(format!("{}\n{error}", label("design.preview_failed")))
            }
        }
        cx.notify();
    }

    pub(super) fn capture_design(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable || self.closing || self.design_ui.busy || self.design_save_pending() {
            return;
        }
        let Some(project) = self.design_project() else {
            return;
        };
        let Some((root, entry)) = project.source_root.clone().zip(project.entry.clone()) else {
            return;
        };
        let project_id = project.id;
        let epoch = self.design_ui.view_epoch;
        if !self.design_board_view_matches(project_id, epoch) {
            return;
        }
        let viewed = project.viewed_revision.clone();
        let Some(task) = self
            .store
            .workflow
            .tasks
            .iter()
            .find(|task| {
                task.id == project.task_id
                    && !task.archived
                    && startup::same_workspace(&task.workspace, &project.workspace)
            })
            .cloned()
        else {
            return;
        };
        let destination = match project.revisions_directory(Store::path().parent().unwrap()) {
            Ok(path) => path,
            Err(error) => {
                self.design_ui.error = Some(error);
                cx.notify();
                return;
            }
        };
        let project = project.clone();
        self.design_ui.busy = true;
        self.design_ui.error = None;
        let worker = cx.background_executor().spawn(async move {
            let result = crate::design::capture_project_revision(
                &project,
                &root,
                &entry,
                &destination,
                &task,
            );
            (
                root,
                entry,
                crate::design::RequirementSnapshot::from(&task),
                result,
            )
        });
        cx.spawn_in(window, async move |this, cx| {
            let (root, entry, requirements, result) = worker.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.design_ui.busy = false;
                if !app.writable
                    || app.design_save_pending()
                    || !app.design_board_view_matches(project_id, epoch)
                    || !app.design_project().is_some_and(|p| {
                        p.source_root.as_ref() == Some(&root)
                            && p.entry.as_ref() == Some(&entry)
                            && p.viewed_revision == viewed
                            && working_copy::live_requirements(p, &app.store.workflow).as_ref()
                                == Some(&requirements)
                    })
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(revision) => {
                        let previous = app.store.design.clone();
                        match app.store.design.add_revision(project_id, revision) {
                            Ok(()) => {
                                app.design_ui.close_preview();
                                app.save_design(previous, None, None, window, cx);
                            }
                            Err(error) => app.design_ui.error = Some(error),
                        }
                    }
                    Err(error) => app.design_ui.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn selected_handoff_project(&self, id: u64, revision: &str) -> Option<&DesignProject> {
        self.design_project().filter(|project| {
            self.design_ui.mode == WorkMode::Design
                && project.ensure_supported().is_ok()
                && project.id == id
                && project.viewed_revision.as_deref() == Some(revision)
        })
    }

    pub(super) fn design_handoff_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.design_ui.mode != WorkMode::Design
            || !self.writable
            || self.closing
            || self.design_ui.busy
            || self.design_save_pending()
        {
            return;
        }
        let Some(project) = self.design_project() else {
            return;
        };
        let Some((index, revision)) =
            project.revisions.iter().enumerate().find(|(_, revision)| {
                Some(revision.id.as_str()) == project.viewed_revision.as_deref()
            })
        else {
            return;
        };
        let id = project.id;
        let has_baseline = project.implementation.is_some();
        let revision = std::rc::Rc::new(revision.clone());
        let summary = conduit::i18n::format(
            "design.snapshot_summary",
            &[
                ("version", format!("v{}", index + 1)),
                ("files", revision.files.len().to_string()),
                ("size", revision.total_bytes().div_ceil(1024).to_string()),
            ],
        );
        let path_label = |key, path: &Path| {
            conduit::i18n::format(key, &[("path", crate::workspace_files::display_path(path))])
        };
        let workspace = path_label("design.handoff_workspace", &revision.workspace);
        let snapshot = path_label("design.handoff_snapshot", &revision.snapshot_root);
        if let Some(preview) = &self.design_ui.preview {
            preview.visible(false);
        }
        let host = cx.entity();
        window.open_dialog(cx, move |dialog, window, cx| {
            let app = host.read(cx);
            let stale = app.selected_handoff_project(id, &revision.id).is_none();
            let disabled = stale
                || !app.writable
                || app.closing
                || app.design_ui.busy
                || app.design_save_pending();
            let details = v_flex()
                .w_full()
                .min_w_0()
                .flex_shrink_0()
                .gap_3()
                .child(
                    div()
                        .font_semibold()
                        .child(revision.requirements.title.clone()),
                )
                .child(div().text_xs().child(summary.clone()))
                .child(div().text_xs().child(workspace.clone()))
                .child(div().text_xs().child(snapshot.clone()))
                .child(super::views::brief::requirements_body(
                    &revision.requirements,
                ))
                .when(has_baseline, |body| {
                    body.child(div().text_xs().child(label("design.new_baseline")))
                })
                .child(
                    div()
                        .debug_selector(|| "design-handoff-hint".into())
                        .text_sm()
                        .child(label("design.handoff_hint")),
                );
            let (host, revision) = (host.clone(), revision.clone());
            dialog
                .title(label("design.handoff_title"))
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(560.)))
                .child(details)
                .footer(
                    h_flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .when(stale, |row| {
                            row.child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .text_color(rgb(palette().warning_text))
                                    .child(label("design.version_changed")),
                            )
                        })
                        .child(
                            Button::new("design-handoff-confirm")
                                .debug_selector(|| "design-handoff-confirm".into())
                                .small()
                                .primary()
                                .label(label("design.prepare_coding"))
                                .disabled(disabled)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    host.update(cx, |app, cx| {
                                        if let Some(project) =
                                            app.selected_handoff_project(id, &revision.id)
                                        {
                                            app.prepare_design_handoff(
                                                project.clone(),
                                                (*revision).clone(),
                                                window,
                                                cx,
                                            );
                                        }
                                    });
                                }),
                        ),
                )
        });
    }

    pub(super) fn prepare_design_handoff(
        &mut self,
        project: DesignProject,
        revision: crate::design::DesignRevision,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable || self.closing || self.design_ui.busy || self.design_save_pending() {
            return;
        }
        self.design_ui.busy = true;
        let check = revision.clone();
        let worker = cx
            .background_executor()
            .spawn(async move { crate::design::verify_revision(&check) });
        cx.spawn_in(window, async move |this, cx| {
            let result = worker.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.design_ui.busy = false;
                if app.closing {
                    return;
                }
                let result = result.and_then(|_| {
                    // The dialog can outlive its project, and verification can outlive the dialog.
                    let current = app
                        .selected_handoff_project(project.id, &revision.id)
                        .ok_or(label("design.version_changed"))?;
                    if current.revision(&revision.id) != Some(&revision) {
                        return Err(label("design.version_changed").into());
                    }
                    let prompt = crate::design::handoff_prompt(current, &revision);
                    let previous_context = app.design_navigation_target();
                    let coding_context = app.design_ui.coding_context.clone();
                    let previous_mode = app.design_ui.mode;
                    let id = app.workflow_session(
                        super::super::workflow::SessionDraft {
                            workspace: &project.workspace,
                            provider: app.composer_provider(),
                            title: &format!("Coding · {}", project.title),
                            prompt: &prompt,
                            preset: None,
                        },
                        window,
                        cx,
                    )?;
                    let target = NavigationTarget {
                        workspace: project.workspace.clone(),
                        session: Some(id),
                    };
                    let previous = app.store.design.clone();
                    app.store
                        .design
                        .bind_implementation(project.id, id, &revision.id)?;
                    if let Some(task) = app
                        .store
                        .workflow
                        .tasks
                        .iter_mut()
                        .find(|t| t.id == project.task_id)
                    {
                        task.sessions.push(id);
                    }
                    if let Some(context) = previous_context.clone() {
                        app.restore_design_navigation(context, window, cx);
                    }
                    app.design_ui.mode = WorkMode::Design;
                    app.design_ui.coding_context = coding_context;
                    app.save_design(
                        previous,
                        Some(target.clone()),
                        Some(CreatedSession {
                            target,
                            task: None,
                            draft: prompt,
                            previous_context,
                            previous_mode,
                        }),
                        window,
                        cx,
                    );
                    Ok(())
                });
                if let Err(error) = result {
                    app.design_ui.error = Some(error);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod handoff_tests;
