//! Project tasks, explicit parallel runs, handoffs and session drafts.
use super::plugin_ui::right::{RightBody, RightView};
use super::*;
use crate::workflow::{self, Criterion, Preset, TaskStatus, WorkItem};
use conduit::plugins::{builtins, ids::ViewId, state::ViewInstanceKey};
use gpui_kit::component::tag::Tag;
mod brainstorm;
mod branching;
mod lessons;
mod presets;
mod recovery;
mod trials;

#[cfg(all(test, feature = "ui-tests"))]
mod tests;

fn label(key: &'static str) -> &'static str {
    conduit::i18n::text_static(key)
}

fn acceptance_revision_view(revision: &workflow::AcceptanceRevision) -> Div {
    v_flex()
        .gap_1()
        .child(div().font_semibold().child(conduit::i18n::format(
            "workflow.acceptance_revision",
            &[("revision", revision.revision.to_string())],
        )))
        .child(div().child(revision.goal.clone()))
        .when_some(revision.branch.clone(), |row, branch| {
            row.child(div().child(branch))
        })
        .children(revision.criteria.iter().map(|criterion| {
            let accepted_at = criterion
                .accepted_at
                .and_then(|timestamp| i64::try_from(timestamp).ok())
                .and_then(|timestamp| chrono::DateTime::from_timestamp(timestamp, 0))
                .map(|time| format!(" · {} UTC", time.format("%Y-%m-%d %H:%M")))
                .unwrap_or_default();
            div().child(format!(
                "{} {}{}",
                if criterion.done { "☑" } else { "☐" },
                criterion.text,
                accepted_at
            ))
        }))
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Tasks,
    Presets,
    Handoff,
    Lessons,
    Brainstorm,
}

pub(super) struct SessionDraft<'a> {
    pub workspace: &'a Path,
    pub provider: Provider,
    pub title: &'a str,
    pub prompt: &'a str,
    pub preset: Option<&'a Preset>,
}

#[derive(Default)]
struct HandoffState {
    generated: Option<(String, String)>, // actual message boundary and unedited text
    alternate: Option<(String, String)>,
}

#[derive(Default)]
struct HandoffDraft {
    through: String,
    notes: String,
    context: String,
    state: HandoffState,
}

pub(super) struct WorkflowPanel {
    host: WeakEntity<ConduitApp>,
    workspace: PathBuf,
    page: Page,
    title: Entity<InputState>,
    goal: Entity<TextareaState>,
    criteria: Entity<TextareaState>,
    preset_name: Entity<InputState>,
    preset_prompt: Entity<TextareaState>,
    preset_extensions: presets::Fields,
    lessons: lessons::Fields,
    brainstorm: brainstorm::Fields,
    through: Entity<InputState>,
    notes: Entity<TextareaState>,
    context: Entity<TextareaState>,
    source_session: Option<u64>,
    handoff: HandoffState,
    handoff_drafts: BTreeMap<Option<u64>, HandoffDraft>,
    editing: Option<u64>,
    show_archived: bool,
    error: Option<String>,
    shown: usize,
    _subscriptions: Vec<Subscription>,
}

impl ConduitApp {
    pub(super) fn activate_workflow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workflow_panels
            .retain(|path, _| self.store.workspaces.iter().any(|w| &w.path == path));
        if let Some(workspace) = self.selected_workspace_path() {
            if let Some(panel) = self.workflow_panels.get(&workspace).cloned() {
                let source = self.selected_session;
                let through = source
                    .and_then(|id| self.session(id))
                    .map_or(0, |s| s.messages.len());
                panel.update(cx, |panel, cx| {
                    panel.select_source(source, through, self, window, cx)
                });
            } else {
                self.open_workflow_at(None, None, window, cx);
            }
        }
    }

    pub(super) fn render_workflow_view(
        &mut self,
        _: &ViewInstanceKey,
        _: &Window,
        _: &mut Context<Self>,
    ) -> RightView {
        self.selected_workspace_path()
            .and_then(|workspace| self.workflow_panels.get(&workspace))
            .map_or(RightBody::Loading, |panel| {
                RightBody::Content(panel.clone().into_any_element())
            })
            .into()
    }

    pub(super) fn open_workflow_task(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_workflow_at(None, Some(id), window, cx);
    }

    pub(super) fn open_handoff_at(
        &mut self,
        session: u64,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_session != Some(session) {
            return;
        }
        self.open_workflow_at(Some(index), None, window, cx);
    }

    fn open_workflow_at(
        &mut self,
        message: Option<usize>,
        task: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selected_task = task
            .and_then(|id| self.store.workflow.tasks.iter().find(|t| t.id == id))
            .cloned();
        if task.is_some() && selected_task.is_none() {
            return;
        }
        let Some(workspace) = selected_task
            .as_ref()
            .map(|task| task.workspace.clone())
            .or_else(|| self.selected_workspace_path())
        else {
            return;
        };
        let archived = selected_task.as_ref().is_some_and(|task| task.archived);
        if self.selected_workspace_path().as_ref() != Some(&workspace) {
            let Some(index) = self
                .store
                .workspaces
                .iter()
                .position(|w| w.path == workspace)
            else {
                return;
            };
            self.switch(index, None, window, cx);
        }
        let source_session = (self.selected_workspace_path().as_ref() == Some(&workspace))
            .then_some(self.selected_session)
            .flatten();
        let through = source_session
            .and_then(|id| self.session(id))
            .map_or(0, |s| message.map_or(s.messages.len(), |i| i + 1));
        let host = cx.entity();
        let view = self
            .workflow_panels
            .get(&workspace)
            .cloned()
            .unwrap_or_else(|| {
                cx.new(|cx| {
                    let title = cx
                        .new(|cx| InputState::new(window, cx).placeholder(label("workflow.name")));
                    let goal = cx.new(|cx| {
                        TextareaState::new(window, cx).placeholder(label("workflow.goal"))
                    });
                    let criteria = cx.new(|cx| {
                        TextareaState::new(window, cx).placeholder(label("workflow.criteria_hint"))
                    });
                    let preset_name = cx
                        .new(|cx| InputState::new(window, cx).placeholder(label("workflow.name")));
                    let preset_prompt = cx.new(|cx| {
                        TextareaState::new(window, cx).placeholder(label("workflow.goal"))
                    });
                    let through =
                        cx.new(|cx| InputState::new(window, cx).default_value(through.to_string()));
                    let notes = cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .default_value(
                                source_session
                                    .and_then(|id| self.session(id))
                                    .map(|s| s.handoff.notes.clone())
                                    .unwrap_or_default(),
                            )
                            .placeholder(label("workflow.handoff_notes_hint"))
                    });
                    let context = cx.new(|cx| {
                        TextareaState::new(window, cx).placeholder(label("workflow.context_hint"))
                    });
                    let subscriptions = vec![
                        cx.observe(&host, |_, _, cx| cx.notify()),
                        cx.observe(&through, |_, _, cx| cx.notify()),
                        cx.observe(&notes, |_, _, cx| cx.notify()),
                    ];
                    WorkflowPanel {
                        host: host.downgrade(),
                        workspace: workspace.clone(),
                        page: if message.is_some() {
                            Page::Handoff
                        } else {
                            Page::Tasks
                        },
                        title,
                        goal,
                        criteria,
                        preset_name,
                        preset_prompt,
                        preset_extensions: presets::Fields::new(window, cx),
                        lessons: lessons::Fields::new(window, cx),
                        brainstorm: brainstorm::Fields::new(window, cx),
                        through,
                        notes,
                        context,
                        source_session,
                        handoff: HandoffState::default(),
                        handoff_drafts: BTreeMap::new(),
                        editing: None,
                        show_archived: archived,
                        error: None,
                        shown: 30,
                        _subscriptions: subscriptions,
                    }
                })
            });
        if let Some(index) = message {
            view.update(cx, |panel, cx| {
                panel.select_source(source_session, through, self, window, cx);
                panel.page = Page::Handoff;
                panel.through.update(cx, |input, cx| {
                    input.set_value(through.to_string(), window, cx)
                });
                // The host is already being updated. Read notes only after restoring
                // the selected session's draft, without re-borrowing the host entity.
                let result = panel.build_handoff(self, index, cx);
                panel.apply_handoff(result, window, cx);
            });
        }
        if let Some(task) = selected_task {
            view.update(cx, |panel, cx| {
                panel.page = Page::Tasks;
                panel.show_archived = archived;
                if panel.editing != Some(task.id) {
                    panel.fill_task(Some(task), window, cx);
                }
                cx.notify();
            });
        }
        self.workflow_panels.insert(workspace, view);
        self.open_right_view(&ViewId::new(builtins::WORKFLOW).unwrap(), window, cx);
    }

    pub(super) fn workflow_session(
        &mut self,
        draft: SessionDraft<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        let SessionDraft {
            workspace,
            provider,
            title,
            prompt,
            preset,
        } = draft;
        if !self.writable
            || self.closing
            || self.composer_save_pending()
            || !self.store.cli.enabled(provider)
        {
            return Err(label("workflow.unavailable").into());
        }
        let composed = preset.map(|preset| preset.composed_prompt(true));
        let prompt = composed.as_deref().unwrap_or(prompt);
        if prompt.trim().is_empty() || prompt.len() > workflow::MAX_CONTEXT_BYTES {
            return Err(label("workflow.context_limit").into());
        }
        let index = self
            .store
            .workspaces
            .iter()
            .position(|w| w.path == workspace)
            .ok_or_else(|| label("workflow.missing").to_owned())?;
        if let Some(preset) = preset {
            if preset.workspace != workspace || preset.provider != provider || preset.archived {
                return Err(label("workflow.missing").into());
            }
            if let ModelChannel::Provider(id) = &preset.channel
                && !self
                    .store
                    .providers
                    .iter()
                    .any(|p| &p.id == id && p.engine == provider)
            {
                return Err(label("workflow.service_missing").into());
            }
        }
        let previous_workspace = self.selected_workspace;
        let previous_session = self.selected_session;
        let id = self
            .create_session(index, provider, cx)
            .ok_or_else(|| label("workflow.unavailable").to_owned())?;
        if let Some(session) = self.session_mut(id) {
            if let Some(preset) = preset {
                preset.apply(session);
            }
            session.title = title.chars().take(120).collect();
        }
        self.selected_workspace = previous_workspace;
        self.selected_session = previous_session;
        self.switch(index, Some(id), window, cx);
        self.input.update(cx, |input, cx| {
            input.set_value(prompt.to_owned(), window, cx)
        });
        self.drafts.insert(id, prompt.to_owned());
        self.close_settings(window, cx);
        self.persist();
        cx.notify();
        Ok(id)
    }
}

impl WorkflowPanel {
    fn select_source(
        &mut self,
        source: Option<u64>,
        through: usize,
        app: &ConduitApp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if source == self.source_session {
            return;
        }
        self.handoff_drafts.insert(
            self.source_session,
            HandoffDraft {
                through: self.through.read(cx).value().to_string(),
                notes: self.notes.read(cx).value().to_string(),
                context: self.context.read(cx).value().to_string(),
                state: std::mem::take(&mut self.handoff),
            },
        );
        self.source_session = source;
        let draft = self
            .handoff_drafts
            .remove(&source)
            .unwrap_or_else(|| HandoffDraft {
                through: through.to_string(),
                notes: source
                    .and_then(|id| app.session(id))
                    .map(|s| s.handoff.notes.clone())
                    .unwrap_or_default(),
                context: String::new(),
                state: HandoffState::default(),
            });
        self.handoff = draft.state;
        self.through
            .update(cx, |input, cx| input.set_value(draft.through, window, cx));
        self.notes
            .update(cx, |input, cx| input.set_value(draft.notes, window, cx));
        self.context
            .update(cx, |input, cx| input.set_value(draft.context, window, cx));
        self.error = None;
        cx.notify();
    }

    fn preset_configuration(&self, app: &ConduitApp) -> (ComposerSelection, PermissionLevel) {
        let session = app
            .selected_session
            .filter(|_| app.selected_workspace_path().as_ref() == Some(&self.workspace))
            .and_then(|id| app.session(id));
        (
            session
                .map(ComposerSelection::from_session)
                .unwrap_or_else(|| app.default_selection(app.new_session_provider)),
            session.map_or(app.pending_permission, |s| s.permission),
        )
    }

    fn host(&self) -> Result<Entity<ConduitApp>, String> {
        self.host
            .upgrade()
            .ok_or_else(|| label("workflow.missing").into())
    }

    fn write<R>(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut ConduitApp, &mut Context<ConduitApp>) -> Result<R, String>,
    ) -> Result<R, String> {
        self.host()?.update(cx, |app, cx| {
            if !app.writable
                || app.closing
                || !app
                    .store
                    .workspaces
                    .iter()
                    .any(|w| w.path == self.workspace)
            {
                return Err(label("workflow.unavailable").into());
            }
            let result = f(app, cx)?;
            app.persist();
            cx.notify();
            Ok(result)
        })
    }

    fn result<R>(&mut self, result: Result<R, String>, cx: &mut Context<Self>) {
        self.error = result.err();
        cx.notify();
    }

    fn save_task(&mut self, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().to_string();
        let goal = self.goal.read(cx).value().to_string();
        let criteria: Vec<_> = self
            .criteria
            .read(cx)
            .value()
            .lines()
            .filter(|s| !s.trim().is_empty())
            .map(|s| Criterion {
                text: s.trim().to_owned(),
                done: false,
                ..Default::default()
            })
            .collect();
        let result = self.write(cx, |app, _| {
            let old = self
                .editing
                .and_then(|id| {
                    app.store
                        .workflow
                        .tasks
                        .iter()
                        .find(|t| t.id == id && t.workspace == self.workspace)
                })
                .cloned();
            if self.editing.is_some() && old.is_none() {
                return Err(label("workflow.missing").into());
            }
            let mut task = old.unwrap_or_else(|| WorkItem {
                id: 0,
                workspace: self.workspace.clone(),
                title: String::new(),
                goal: String::new(),
                branch: (app.git.workspace.as_ref() == Some(&self.workspace))
                    .then(|| app.git.repository.as_ref().map(|r| r.current.clone()))
                    .flatten(),
                sessions: vec![],
                criteria: vec![],
                status: TaskStatus::Planned,
                archived: false,
                created_at: unix_now(),
                origin: None,
                check_source: None,
                acceptance_revision: 0,
                acceptance_history: vec![],
            });
            task.title = title;
            task.goal = goal;
            task.criteria = criteria;
            app.store.workflow.save_task(task)
        });
        if let Ok(id) = &result {
            self.editing = Some(*id);
        }
        self.result(result, cx);
    }

    fn edit_task(&mut self, id: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.host().ok().and_then(|host| {
            host.read(cx)
                .store
                .workflow
                .tasks
                .iter()
                .find(|t| Some(t.id) == id && t.workspace == self.workspace)
                .cloned()
        });
        self.fill_task(task, window, cx);
    }

    fn fill_task(&mut self, task: Option<WorkItem>, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = task.as_ref().map(|t| t.id);
        self.error = None;
        self.title.update(cx, |input, cx| {
            input.set_value(
                task.as_ref().map_or(String::new(), |t| t.title.clone()),
                window,
                cx,
            )
        });
        self.goal.update(cx, |input, cx| {
            input.set_value(
                task.as_ref().map_or(String::new(), |t| t.goal.clone()),
                window,
                cx,
            )
        });
        self.criteria.update(cx, |input, cx| {
            input.set_value(
                task.as_ref().map_or(String::new(), |t| {
                    t.criteria
                        .iter()
                        .map(|c| c.text.as_str())
                        .collect::<Vec<_>>()
                        .join("\n")
                }),
                window,
                cx,
            )
        });
        cx.notify();
    }

    fn update_task(
        &mut self,
        id: u64,
        f: impl FnOnce(&mut WorkItem) -> Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let result = self.write(cx, |app, _| {
            let task = app
                .store
                .workflow
                .tasks
                .iter_mut()
                .find(|t| t.id == id && t.workspace == self.workspace)
                .ok_or_else(|| label("workflow.missing").to_owned())?;
            f(task)
        });
        self.result(result, cx);
    }

    fn link_session(&mut self, id: u64, cx: &mut Context<Self>) {
        let result = self.write(cx, |app, _| {
            let session = app
                .selected_session
                .filter(|_| app.selected_workspace_path().as_ref() == Some(&self.workspace))
                .ok_or_else(|| label("workflow.select_session").to_owned())?;
            let task = app
                .store
                .workflow
                .tasks
                .iter_mut()
                .find(|t| t.id == id && t.workspace == self.workspace)
                .ok_or_else(|| label("workflow.missing").to_owned())?;
            if !task.sessions.contains(&session) {
                task.sessions.push(session);
            }
            Ok(())
        });
        self.result(result, cx);
    }

    fn start_task(
        &mut self,
        id: u64,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.write(cx, |app, cx| {
            let task = app
                .store
                .workflow
                .tasks
                .iter()
                .find(|t| t.id == id && t.workspace == self.workspace && !t.archived)
                .cloned()
                .ok_or_else(|| label("workflow.missing").to_owned())?;
            let session = app.workflow_session(
                SessionDraft {
                    workspace: &self.workspace,
                    provider,
                    title: &task.title,
                    prompt: &task.prompt(),
                    preset: None,
                },
                window,
                cx,
            )?;
            let task = app
                .store
                .workflow
                .tasks
                .iter_mut()
                .find(|t| t.id == id)
                .unwrap();
            task.sessions.push(session);
            Ok(())
        });
        self.result(result, cx);
    }

    fn save_preset(&mut self, cx: &mut Context<Self>) {
        let name = self.preset_name.read(cx).value().to_string();
        let prompt = self.preset_prompt.read(cx).value().to_string();
        let skills =
            workflow::parse_extension_names(&self.preset_extensions.skills.read(cx).value());
        let mcp_servers =
            workflow::parse_extension_names(&self.preset_extensions.mcp.read(cx).value());
        let result = self.write(cx, |app, _| {
            let (selection, permission) = self.preset_configuration(app);
            let mut preset = Preset {
                id: 0,
                workspace: self.workspace.clone(),
                name,
                prompt,
                provider: selection.engine,
                channel: selection.channel,
                model: selection.model,
                effort: selection.effort,
                acp_variant: selection.opencode.variant,
                permission,
                skills,
                mcp_servers,
                archived: false,
            };
            if let Some(id) = self.preset_extensions.editing {
                let saved = self.find_preset(app, id)?;
                preset.id = id;
                if !self.preset_extensions.sync_route {
                    preset.provider = saved.provider;
                    preset.channel = saved.channel.clone();
                    preset.model = saved.model.clone();
                    preset.effort = saved.effort;
                    preset.acp_variant = saved.acp_variant.clone();
                    preset.permission = saved.permission;
                }
            }
            app.store.workflow.save_preset(preset)
        });
        if let Ok(id) = &result {
            self.preset_extensions.editing = Some(*id);
            self.preset_extensions.sync_route = false;
        }
        self.result(result, cx);
    }

    fn use_preset(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.write(cx, |app, cx| {
            let preset = self.find_preset(app, id)?.clone();
            app.workflow_session(
                SessionDraft {
                    workspace: &self.workspace,
                    provider: preset.provider,
                    title: &preset.name,
                    prompt: &preset.prompt,
                    preset: Some(&preset),
                },
                window,
                cx,
            )
        });
        self.result(result, cx);
    }

    fn save_handoff_notes(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.read(cx).value();
        let result = self.write(cx, |app, _| {
            if notes.len() > 16 * 1024 {
                return Err(label("workflow.handoff_notes_limit").into());
            }
            let session = app
                .store
                .workspaces
                .iter_mut()
                .find(|w| w.path == self.workspace)
                .and_then(|w| {
                    w.sessions
                        .iter_mut()
                        .find(|s| Some(s.id) == self.source_session && !s.is_subagent)
                })
                .ok_or_else(|| label("workflow.select_session").to_owned())?;
            session.handoff.notes = notes.to_string();
            Ok(())
        });
        self.result(result, cx);
    }

    fn build_handoff(
        &self,
        app: &ConduitApp,
        index: usize,
        cx: &Context<Self>,
    ) -> Result<String, String> {
        let session = self
            .source_session
            .and_then(|id| {
                app.store
                    .workspaces
                    .iter()
                    .find(|w| w.path == self.workspace)?
                    .sessions
                    .iter()
                    .find(|s| s.id == id)
            })
            .ok_or_else(|| label("workflow.select_session").to_owned())?;
        workflow::handoff(
            &self.workspace,
            session,
            index,
            &app.store.workflow.tasks,
            &self.notes.read(cx).value(),
        )
    }

    fn prepare_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.host().and_then(|host| {
            let index = self
                .through
                .read(cx)
                .value()
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .ok_or_else(|| label("workflow.invalid_message").to_owned())?;
            self.build_handoff(host.read(cx), index, cx)
        });
        self.apply_handoff(result, window, cx);
    }

    fn apply_handoff(
        &mut self,
        result: Result<String, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let through = self.through.read(cx).value().to_string();
        let original = self.context.read(cx).value().to_string();
        let previous = self
            .handoff
            .generated
            .as_ref()
            .map(|(n, _)| n.clone())
            .unwrap_or_default();
        let edited = !original.is_empty()
            && self
                .handoff
                .generated
                .as_ref()
                .is_none_or(|(_, text)| *text != original);
        if (result.is_err() || edited) && !previous.is_empty() {
            self.through.update(cx, |input, cx| {
                input.set_value(previous.clone(), window, cx)
            });
        }
        let text = match result {
            Err(error) => return self.result::<()>(Err(error), cx),
            Ok(text) => text,
        };
        if !edited || original == text {
            self.set_handoff(through, text, window, cx);
            return;
        }
        let source = self.source_session;
        let panel = cx.weak_entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (panel, original, previous, through, text) = (
                panel.clone(),
                original.clone(),
                previous.clone(),
                through.clone(),
                text.clone(),
            );
            dialog
                .confirm()
                .title(label("workflow.handoff_edited"))
                .description(conduit::i18n::format(
                    "workflow.handoff_replace_hint",
                    &[("index", through.clone())],
                ))
                .cancel_text(label("workflow.handoff_keep"))
                .ok_text(label("workflow.handoff_new"))
                .on_ok(move |_, window, cx| {
                    let _ = panel.update(cx, |panel, cx| {
                        if panel.source_session != source
                            || panel.context.read(cx).value().as_ref() != original.as_str()
                        {
                            return;
                        }
                        panel.handoff.alternate = Some((previous.clone(), original.clone()));
                        panel.set_handoff(through.clone(), text.clone(), window, cx);
                    });
                    true
                })
        });
    }

    fn set_handoff(
        &mut self,
        through: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.through
            .update(cx, |input, cx| input.set_value(through.clone(), window, cx));
        self.context
            .update(cx, |input, cx| input.set_value(text.clone(), window, cx));
        self.handoff.generated = Some((through, text));
        self.result(Ok(()), cx);
    }

    fn swap_handoff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((through, text)) = self.handoff.alternate.take() else {
            return;
        };
        let previous = self
            .handoff
            .generated
            .take()
            .map(|(n, _)| n)
            .unwrap_or_default();
        self.handoff.alternate = Some((previous, self.context.read(cx).value().to_string()));
        self.set_handoff(through, text, window, cx);
        // A restored manual draft must still ask before being overwritten.
        if let Some((_, baseline)) = &mut self.handoff.generated {
            baseline.clear();
        }
    }

    fn send_handoff(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.context.read(cx).value().to_string();
        let result = self.write(cx, |app, cx| {
            app.workflow_session(
                SessionDraft {
                    workspace: &self.workspace,
                    provider,
                    title: label("workflow.handoff_session"),
                    prompt: &prompt,
                    preset: None,
                },
                window,
                cx,
            )
        });
        self.result(result, cx);
    }

    fn task_page(&self, writable: bool, cx: &mut Context<Self>) -> AnyElement {
        let mut tasks = self
            .host()
            .ok()
            .map(|host| {
                host.read(cx)
                    .store
                    .workflow
                    .tasks
                    .iter()
                    .filter(|t| t.workspace == self.workspace && t.archived == self.show_archived)
                    .rev()
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        tasks.sort_by_key(|task| Some(task.id) != self.editing);
        let mut page = v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .font_semibold()
                    .child(label(if self.editing.is_some() {
                        "workflow.edit"
                    } else {
                        "workflow.new_task"
                    })),
            )
            .child(label("workflow.name"))
            .child(Input::new(&self.title))
            .child(label("workflow.goal"))
            .child(Textarea::new(&self.goal).h(px(90.)))
            .child(label("workflow.criteria_hint"))
            .child(Textarea::new(&self.criteria).h(px(80.)))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("task-save")
                            .label(label("workflow.save_task"))
                            .small()
                            .disabled(!writable)
                            .on_click(cx.listener(|this, _, _, cx| this.save_task(cx))),
                    )
                    .child(
                        Button::new("task-new")
                            .label(label("workflow.new_task"))
                            .small()
                            .ghost()
                            .on_click(
                                cx.listener(|this, _, window, cx| this.edit_task(None, window, cx)),
                            ),
                    )
                    .child(
                        Button::new("task-archive-filter")
                            .label(label("workflow.archived"))
                            .small()
                            .ghost()
                            .selected(self.show_archived)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_archived = !this.show_archived;
                                this.shown = 30;
                                cx.notify();
                            })),
                    ),
            );
        if tasks.is_empty() {
            page = page.child(label("workflow.no_tasks"));
        }
        for task in tasks.iter().take(self.shown) {
            let id = task.id;
            let owner = cx.weak_entity();
            let engines_owner = owner.clone();
            let mut card = v_flex()
                .id(("work-item", id))
                .w_full()
                .min_w_0()
                .py_3()
                .gap_2()
                .border_t_1()
                .border_color(rgb(palette().border))
                .child(
                    div()
                        .text_size(ui_text_size(13.))
                        .font_semibold()
                        .child(format!("#{} · {}", id, task.title)),
                )
                .child(div().text_size(ui_text_size(12.)).child(task.goal.clone()));
            if let Some(branch) = &task.branch {
                card = card.child(
                    div()
                        .text_size(ui_text_size(11.))
                        .text_color(rgb(palette().muted))
                        .child(branch.clone()),
                );
            }
            if !task.acceptance_history.is_empty() {
                let history = task.acceptance_history.clone();
                card = card.child(
                    Button::new(("acceptance-history", id))
                        .ghost()
                        .small()
                        .label(label("workflow.acceptance_history"))
                        .on_click(move |_, window, cx| {
                            let history = history.clone();
                            window.open_dialog(cx, move |dialog, _, _| {
                                dialog.title(label("workflow.acceptance_history")).child(
                                    v_flex()
                                        .id("acceptance-history-body")
                                        .max_h(px(420.))
                                        .overflow_y_scroll()
                                        .gap_3()
                                        .children(
                                            history.iter().rev().map(acceptance_revision_view),
                                        ),
                                )
                            });
                        }),
                );
            }
            for (index, criterion) in task.criteria.iter().enumerate() {
                let criterion_id = criterion.id;
                let criterion_text = criterion.text.clone();
                let revision = task.acceptance_revision;
                card = card.child(
                    Button::new((SharedString::from(format!("task-{id}-criterion")), index))
                        .small()
                        .ghost()
                        .label(format!(
                            "{} {}",
                            if criterion.done { "☑" } else { "☐" },
                            criterion.text
                        ))
                        .disabled(!writable || task.archived)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_task(
                                id,
                                |task| {
                                    if task.acceptance_revision != revision {
                                        return Ok(());
                                    }
                                    if let Some(c) = task.criteria.get_mut(index).filter(|c| {
                                        c.id == criterion_id && c.text == criterion_text
                                    }) {
                                        c.done = !c.done;
                                        c.accepted_at = c.done.then(unix_now);
                                        if !c.done && task.status == TaskStatus::Done {
                                            task.status = TaskStatus::Review;
                                        }
                                    }
                                    Ok(())
                                },
                                cx,
                            )
                        })),
                );
            }
            if task.status == TaskStatus::Done && !task.archived {
                card = card.child(
                    Button::new(("lesson-suggest", id))
                        .small()
                        .label(label("workflow.lesson_suggest"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.page = Page::Lessons;
                            this.lessons.select_task(id, window, cx);
                            this.error = None;
                            cx.notify();
                        })),
                );
            }
            let workspace = self.workspace.clone();
            if let Ok(host) = self.host() {
                for session in &task.sessions {
                    let session = *session;
                    let weak = host.downgrade();
                    let workspace = workspace.clone();
                    let title = host.read(cx).session(session).map(|s| s.title.clone());
                    card = card.child(
                        Button::new(SharedString::from(format!("task-{id}-session-{session}")))
                            .small()
                            .ghost()
                            .label(title.unwrap_or_else(|| {
                                format!("#{session} · {}", label("workflow.missing"))
                            }))
                            .on_click(move |_, window, cx| {
                                let _ = weak.update(cx, |app, cx| {
                                    if let Some(index) = app.store.workspaces.iter().position(|w| {
                                        w.path == workspace
                                            && w.sessions.iter().any(|s| s.id == session)
                                    }) {
                                        app.switch(index, Some(session), window, cx);
                                        cx.notify();
                                    }
                                });
                            }),
                    );
                }
            }
            card = card.child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        ChoicePicker::new(("task-status", id))
                            .small()
                            .label(task.status.label())
                            .disabled(!writable || task.archived)
                            .choices(move |mut menu, _, _| {
                                for status in TaskStatus::ALL {
                                    let owner = owner.clone();
                                    menu = menu.item(ChoiceItem::new(status.label()).on_select(
                                        move |_, cx| {
                                            let _ = owner.update(cx, |this, cx| {
                                                this.update_task(id, |t| t.set_status(status), cx)
                                            });
                                        },
                                    ));
                                }
                                menu
                            }),
                    )
                    .child(
                        Button::new(("task-edit", id))
                            .small()
                            .ghost()
                            .label(label("workflow.edit"))
                            .disabled(!writable)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_task(Some(id), window, cx)
                            })),
                    )
                    .child(
                        Button::new(("task-brainstorm", id))
                            .small()
                            .ghost()
                            .label(label("brainstorm.title"))
                            .disabled(!writable || task.archived)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.brainstorm_from_task(id, window, cx);
                            })),
                    )
                    .child(
                        Button::new(("task-link", id))
                            .small()
                            .ghost()
                            .label(label("workflow.link_session"))
                            .disabled(!writable || task.archived)
                            .on_click(cx.listener(move |this, _, _, cx| this.link_session(id, cx))),
                    )
                    .child(
                        Button::new(("task-session", id))
                            .small()
                            .ghost()
                            .label(label("workflow.prepare_session"))
                            .disabled(!writable || task.archived)
                            .dropdown_menu(move |mut menu, _, _| {
                                for provider in Provider::ALL {
                                    let owner = engines_owner.clone();
                                    menu =
                                        menu.item(PopupMenuItem::new(provider.label()).on_click(
                                            move |_, window, cx| {
                                                let _ = owner.update(cx, |this, cx| {
                                                    this.start_task(id, provider, window, cx)
                                                });
                                            },
                                        ));
                                }
                                menu
                            }),
                    )
                    .child(
                        Button::new(("task-worktree", id))
                            .small()
                            .ghost()
                            .label(label("workflow.worktree"))
                            .disabled(!writable || task.archived)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(host) = this.host.upgrade() {
                                    let workspace = this.workspace.clone();
                                    this.error = host
                                        .update(cx, |app, cx| {
                                            app.task_worktree(id, &workspace, window, cx)
                                        })
                                        .err();
                                }
                                cx.notify();
                            })),
                    )
                    .when(task.archived && task.origin.is_some(), |row| {
                        row.child(
                            Button::new(("task-cleanup", id))
                                .small()
                                .ghost()
                                .label(label("workflow.cleanup"))
                                .disabled(!writable)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(host) = this.host.upgrade() {
                                        host.update(cx, |app, cx| {
                                            app.cleanup_task_worktree(id, window, cx)
                                        });
                                    }
                                })),
                        )
                    })
                    .child(
                        Button::new(("task-archive", id))
                            .small()
                            .ghost()
                            .label(label(if task.archived {
                                "workflow.restore"
                            } else {
                                "workflow.archive"
                            }))
                            .disabled(!writable)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.update_task(
                                    id,
                                    |t| {
                                        t.archived = !t.archived;
                                        Ok(())
                                    },
                                    cx,
                                )
                            })),
                    ),
            );
            page = page.child(card.child(self.trial_controls(task, writable, cx)));
        }
        if tasks.len() > self.shown {
            page = page.child(
                Button::new("task-more")
                    .small()
                    .label(label("workflow.more"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shown += 30;
                        cx.notify();
                    })),
            );
        }
        page.into_any_element()
    }

    fn preset_page(&self, writable: bool, cx: &mut Context<Self>) -> AnyElement {
        let presets = self
            .host()
            .ok()
            .map(|host| {
                host.read(cx)
                    .store
                    .workflow
                    .presets
                    .iter()
                    .filter(|p| p.workspace == self.workspace && p.archived == self.show_archived)
                    .rev()
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let route = self
            .host()
            .ok()
            .map(|host| self.edited_route(host.read(cx)));
        let mut page = v_flex()
            .gap_2()
            .child(label("workflow.preset_hint"))
            .when_some(self.preset_extensions.editing, |page, id| {
                page.child(conduit::i18n::format(
                    "workflow.preset_editing",
                    &[("id", id.to_string())],
                ))
                .child(
                    Button::new("preset-sync-route")
                        .small()
                        .ghost()
                        .label(label("workflow.preset_sync_route"))
                        .selected(self.preset_extensions.sync_route)
                        .disabled(!writable)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preset_extensions.sync_route = !this.preset_extensions.sync_route;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("preset-new")
                        .small()
                        .ghost()
                        .label(label("workflow.preset_new"))
                        .disabled(!writable)
                        .on_click(
                            cx.listener(|this, _, window, cx| this.edit_preset(None, window, cx)),
                        ),
                )
            })
            .when_some(route.as_ref(), |page, (provider, model, permission)| {
                page.child(format!(
                    "{} · {} · {}",
                    provider.label(),
                    model.as_deref().unwrap_or(label("workflow.default_model")),
                    permission.label()
                ))
            })
            .child(Input::new(&self.preset_name).disabled(!writable))
            .child(
                Textarea::new(&self.preset_prompt)
                    .h(px(100.))
                    .disabled(!writable),
            )
            .when_some(route, |page, (provider, _, _)| {
                page.child(self.preset_extension_fields(provider, writable, cx))
            })
            .child(
                Button::new("preset-archived-filter")
                    .label(label("workflow.show_archived"))
                    .small()
                    .ghost()
                    .selected(self.show_archived)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_archived = !this.show_archived;
                        this.shown = 30;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("preset-save")
                    .small()
                    .label(label("workflow.save_preset"))
                    .disabled(!writable)
                    .on_click(cx.listener(|this, _, _, cx| this.save_preset(cx))),
            );
        for preset in presets.iter().take(self.shown) {
            let id = preset.id;
            page = page.child(
                v_flex()
                    .id(("project-preset", id))
                    .gap_1()
                    .p_2()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded_md()
                    .child(format!(
                        "{} · {} · {} · {}",
                        preset.name,
                        preset.provider.label(),
                        preset
                            .model
                            .as_deref()
                            .unwrap_or(label("workflow.default_model")),
                        preset.permission.label()
                    ))
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .child(preset.prompt.clone()),
                    )
                    .when(!preset.skills.is_empty(), |card| {
                        card.child(format!(
                            "{} · {}",
                            label("workflow.preset_skills_label"),
                            preset.skills.join(", ")
                        ))
                    })
                    .when(!preset.mcp_servers.is_empty(), |card| {
                        card.child(format!(
                            "{} · {}",
                            label("workflow.preset_mcp_label"),
                            preset.mcp_servers.join(", ")
                        ))
                    })
                    .when_some(self.preset_extension_warning(preset), |card, warning| {
                        card.child(div().text_color(rgb(palette().danger_text)).child(warning))
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new(("preset-use", id))
                                    .small()
                                    .label(label("workflow.prepare_session"))
                                    .disabled(!writable || preset.archived)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.use_preset(id, window, cx)
                                    })),
                            )
                            .when(!preset.archived, |row| {
                                row.child(
                                    Button::new(("preset-edit", id))
                                        .small()
                                        .ghost()
                                        .label(label("workflow.edit"))
                                        .disabled(!writable)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.edit_preset(Some(id), window, cx)
                                        })),
                                )
                            })
                            .child(
                                Button::new(("preset-archive", id))
                                    .small()
                                    .ghost()
                                    .label(label(if preset.archived {
                                        "workflow.restore"
                                    } else {
                                        "workflow.archive"
                                    }))
                                    .disabled(!writable)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let result = this.write(cx, |app, _| {
                                            let preset = app
                                                .store
                                                .workflow
                                                .presets
                                                .iter_mut()
                                                .find(|p| {
                                                    p.id == id && p.workspace == this.workspace
                                                })
                                                .ok_or_else(|| {
                                                    label("workflow.missing").to_owned()
                                                })?;
                                            preset.archived = !preset.archived;
                                            Ok(())
                                        });
                                        this.result(result, cx);
                                    })),
                            ),
                    ),
            );
        }
        if presets.len() > self.shown {
            page = page.child(
                Button::new("preset-more")
                    .small()
                    .label(label("workflow.more"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shown += 30;
                        cx.notify();
                    })),
            );
        }
        page.into_any_element()
    }

    fn handoff_page(&self, writable: bool, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        let changed = self.host().ok().is_some_and(|host| {
            self.source_session
                .and_then(|id| host.read(cx).session(id))
                .is_some_and(|s| {
                    !s.is_subagent
                        && s.handoff.notes.as_str() != self.notes.read(cx).value().as_ref()
                })
        });
        v_flex()
            .gap_2()
            .child(format!(
                "{}: {}",
                label("workflow.source"),
                self.source_session
                    .map_or_else(|| "—".into(), |id| format!("#{id}"))
            ))
            .child(self.native_branch_controls(writable, cx))
            .child(
                div()
                    .mt_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(palette().border))
                    .child(label("workflow.handoff_hint")),
            )
            .child(label("workflow.through"))
            .child(Input::new(&self.through))
            .child(
                h_flex()
                    .justify_between()
                    .gap_2()
                    .flex_wrap()
                    .child(label("workflow.handoff_notes"))
                    .child(
                        Button::new("handoff-save-notes")
                            .small()
                            .label(label("workflow.handoff_save_notes"))
                            .disabled(!writable || !changed)
                            .on_click(cx.listener(|panel, _, _, cx| panel.save_handoff_notes(cx))),
                    ),
            )
            .child(Textarea::new(&self.notes).h(px(80.)))
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .text_color(rgb(palette().muted))
                    .child(label("workflow.handoff_notes_scope")),
            )
            .child(
                Button::new("handoff-prepare")
                    .small()
                    .label(label("workflow.prepare_context"))
                    .on_click(cx.listener(|this, _, window, cx| this.prepare_handoff(window, cx))),
            )
            .when_some(self.handoff.generated.as_ref(), |body, (through, _)| {
                body.when(!through.is_empty(), |body| {
                    body.child(conduit::i18n::format(
                        "workflow.handoff_range",
                        &[("index", through.clone())],
                    ))
                })
            })
            .when(self.handoff.alternate.is_some(), |body| {
                body.child(
                    Button::new("handoff-swap")
                        .small()
                        .label(label("workflow.handoff_swap"))
                        .on_click(cx.listener(|panel, _, w, cx| panel.swap_handoff(w, cx))),
                )
            })
            .child(Textarea::new(&self.context).h(px(220.)))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("handoff-create")
                            .small()
                            .label(label("workflow.branch_session"))
                            .disabled(!writable)
                            .dropdown_menu(move |mut menu, _, _| {
                                for provider in Provider::ALL {
                                    let owner = owner.clone();
                                    menu =
                                        menu.item(PopupMenuItem::new(provider.label()).on_click(
                                            move |_, window, cx| {
                                                let _ = owner.update(cx, |this, cx| {
                                                    this.send_handoff(provider, window, cx)
                                                });
                                            },
                                        ));
                                }
                                menu
                            }),
                    )
                    .child(
                        Button::new("handoff-copy")
                            .small()
                            .ghost()
                            .label(label("workflow.copy_markdown"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    this.context.read(cx).value().to_string(),
                                ));
                            })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for WorkflowPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.host().ok();
        let app = host.as_ref().map(|host| host.read(cx));
        let writable = app.is_some_and(|app| app.writable && !app.closing);
        let workspace_name = app
            .and_then(|app| {
                app.store
                    .workspaces
                    .iter()
                    .find(|w| w.path == self.workspace)
            })
            .map(Workspace::name)
            .unwrap_or_default();
        if self.page == Page::Presets
            && let Some(app) = app
        {
            let mut providers = HashSet::from([self.edited_route(app).0]);
            providers.extend(
                app.store
                    .workflow
                    .presets
                    .iter()
                    .filter(|p| p.workspace == self.workspace && p.archived == self.show_archived)
                    .rev()
                    .take(self.shown)
                    .filter(|p| p.has_extensions())
                    .map(|p| p.provider),
            );
            for provider in providers {
                self.scan_preset_extensions(provider, false, cx);
            }
        }
        let mut body = v_flex()
            .id("project-workflow-content")
            .w_full()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .gap_3()
            .p_3()
            .overflow_y_scroll();
        let mut tabs = h_flex().gap_1().flex_wrap();
        for (id, page, key) in [
            ("tasks", Page::Tasks, "workflow.tasks"),
            ("presets", Page::Presets, "workflow.presets"),
            ("handoff", Page::Handoff, "workflow.handoff"),
            ("lessons", Page::Lessons, "workflow.lesson_tab"),
            ("brainstorm", Page::Brainstorm, "brainstorm.title"),
        ] {
            tabs = tabs.child(
                Button::new(id)
                    .small()
                    .ghost()
                    .flex_shrink_0()
                    .label(label(key))
                    .selected(self.page == page)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        this.error = None;
                        this.shown = 30;
                        cx.notify();
                    })),
            );
        }
        let header = v_flex()
            .w_full()
            .flex_shrink_0()
            .p_3()
            .gap_2()
            .border_b_1()
            .border_color(rgb(palette().border))
            .child(
                h_flex().min_w_0().child(
                    Tag::secondary()
                        .small()
                        .max_w_full()
                        .min_w_0()
                        .text_size(ui_text_size(11.))
                        .child(div().min_w_0().truncate().child(workspace_name)),
                ),
            )
            .child(tabs);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        if let Ok(host) = self.host()
            && let Some(error) = &host.read(cx).persistence.error
        {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        let show_brainstorm_start =
            self.page == Page::Brainstorm && self.brainstorm.setup_visible();
        v_flex()
            .id("project-workflow-panel")
            .debug_selector(|| "project-workflow-panel".into())
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .text_size(ui_text_size(12.))
            .child(header)
            .child(body.child(match self.page {
                Page::Tasks => self.task_page(writable, cx),
                Page::Presets => self.preset_page(writable, cx),
                Page::Handoff => self.handoff_page(writable, cx),
                Page::Lessons => self.lessons_page(writable, cx),
                Page::Brainstorm => self.brainstorm_page(writable, cx),
            }))
            .when(show_brainstorm_start, |panel| {
                panel.child(
                    v_flex()
                        .w_full()
                        .flex_shrink_0()
                        .p_3()
                        .border_t_1()
                        .border_color(rgb(palette().border))
                        .child(
                            Button::new("brainstorm-start")
                                .primary()
                                .w_full()
                                .label(label("brainstorm.start"))
                                .disabled(!writable || !self.brainstorm.has_selected_models())
                                .on_click(cx.listener(|this, _, _, cx| this.start_brainstorm(cx))),
                        ),
                )
            })
    }
}
