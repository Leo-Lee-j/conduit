//! Explicit two-engine attempts. Git writes finish before either CLI is started.
use super::*;
use crate::workflow::trials::{Side, Trial};
mod comparison;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;

fn changed() -> String {
    label("workflow.trial_changed").into()
}

impl WorkflowPanel {
    pub(super) fn trial_controls(
        &self,
        task: &WorkItem,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Ok(host) = self.host() else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let engines: Vec<_> = Provider::ALL
            .into_iter()
            .filter(|p| app.store.cli.enabled(*p))
            .collect();
        let owner = cx.weak_entity();
        let enough_engines = engines.len() >= 2;
        let task_id = task.id;
        let mut row = h_flex().gap_1().flex_wrap();
        if !task.archived {
            row = row.child(
                Button::new(("trial-new", task_id))
                    .small()
                    .ghost()
                    .label(label("workflow.trial_start"))
                    .disabled(!writable || !enough_engines)
                    .dropdown_menu(move |mut menu, _, _| {
                        for (i, &a) in engines.iter().enumerate() {
                            for &b in &engines[i + 1..] {
                                let owner = owner.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{} + {}", a.label(), b.label()))
                                        .on_click(move |_, window, cx| {
                                            let _ = owner.update(cx, |panel, cx| {
                                                let result = panel.host().and_then(|host| {
                                                    host.update(cx, |app, cx| {
                                                        let plan = app.plan_trial(
                                                            task_id,
                                                            &panel.workspace,
                                                            [a, b],
                                                        )?;
                                                        app.confirm_trial(plan, window, cx);
                                                        Ok(())
                                                    })
                                                });
                                                panel.result(result, cx);
                                            });
                                        }),
                                );
                            }
                        }
                        menu
                    }),
            );
            if !enough_engines {
                row = row.child(label("workflow.trial_engines"));
            }
        }
        for trial in app
            .store
            .workflow
            .trials
            .iter()
            .rev()
            .filter(|p| p.task == task_id && p.workspace == task.workspace)
        {
            let id = trial.id;
            row = row.child(
                Button::new(("trial-view", id))
                    .small()
                    .label(format!(
                        "{} #{} · {} / {}",
                        label("workflow.trial_compare"),
                        id,
                        trial.sides[0].engine.label(),
                        trial.sides[1].engine.label()
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Ok(host) = this.host() {
                            host.update(cx, |app, cx| app.open_trial(id, window, cx));
                        }
                    })),
            );
        }
        row.into_any_element()
    }
}

fn heading(trial: &Trial) -> String {
    format!(
        "#{} · v{} · {} · {}",
        trial.task,
        trial.revision,
        trial
            .base
            .current_ref
            .as_deref()
            .unwrap_or_default()
            .trim_start_matches("refs/heads/"),
        trial
            .base
            .head
            .as_deref()
            .unwrap_or_default()
            .chars()
            .take(12)
            .collect::<String>()
    )
}

impl ConduitApp {
    fn plan_trial(
        &self,
        task: u64,
        workspace: &Path,
        engines: [Provider; 2],
    ) -> Result<Trial, String> {
        if let Some(reason) = self.branch_operation_blocked(workspace) {
            return Err(reason.into());
        }
        if self.selected_workspace_path().as_deref() != Some(workspace)
            || self.updater.preparing()
            || engines.iter().any(|p| !self.store.cli.enabled(*p))
        {
            return Err(label("workflow.unavailable").into());
        }
        if git::worktree_root(workspace) != workspace || !workspace.join(".git").exists() {
            return Err(label("workflow.trial_root").into());
        }
        let source = self
            .store
            .workflow
            .tasks
            .iter()
            .find(|t| t.id == task && t.workspace == workspace)
            .ok_or_else(changed)?;
        let repo = self
            .git
            .repository
            .as_ref()
            .filter(|r| {
                self.git.workspace.as_deref() == Some(workspace)
                    && r.integration.is_none()
                    && r.context.head.is_some()
                    && r.context.current_ref.is_some()
            })
            .ok_or_else(|| label("workflow.refresh_git").to_string())?;
        Trial::plan(
            self.store.workflow.next_trial_id()?,
            source,
            repo.context.clone(),
            engines,
        )
    }

    fn confirm_trial(&self, trial: Trial, window: &mut Window, cx: &mut Context<Self>) {
        let host = cx.weak_entity();
        let task = trial.source(&self.store.workflow).unwrap().clone();
        window.open_alert_dialog(cx, move |dialog, window, _| {
            let host = host.clone();
            let plan = trial.clone();
            let trial = trial.clone();
            let task = task.clone();
            dialog
                .confirm()
                .title(label("workflow.trial_start"))
                .width((window.viewport_size().width - px(48.)).clamp(px(0.), px(740.)))
                // A bare Enter in the preview must not dispatch two paid runs.
                .on_ok(|_, _, _| false)
                .footer(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .flex_wrap()
                        .child(
                            Button::new("cancel")
                                .label(label("catalog.cancel"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(
                            Button::new("ok")
                                .primary()
                                .label(label("workflow.trial_launch"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let _ = host.update(cx, |app, cx| {
                                        if let Err(error) = app.begin_trial(plan.clone(), cx) {
                                            app.git_feedback(
                                                plan.workspace.clone(),
                                                error,
                                                true,
                                                cx,
                                            );
                                        }
                                    });
                                }),
                        ),
                )
                .description({
                    let mut preview = v_flex()
                        .id("trial-preview")
                        .gap_2()
                        .max_h((window.viewport_size().height - px(210.)).max(px(120.)))
                        .overflow_y_scroll()
                        .child(heading(&trial))
                        .child(label("workflow.trial_hint"));
                    for side in &trial.sides {
                        preview = preview
                            .child(div().font_semibold().child(format!(
                                "{} · {}",
                                side.engine.label(),
                                side.branch
                            )))
                            .child(display_path(&side.path));
                    }
                    preview = preview
                        .child(trial.sides[0].fork_task(&task, 0).prompt())
                        .child(label("workflow.trial_prompt"));
                    preview
                })
        });
    }

    fn begin_trial(&mut self, plan: Trial, cx: &mut Context<Self>) -> Result<(), String> {
        let fresh = self.plan_trial(
            plan.task,
            &plan.workspace,
            plan.sides.each_ref().map(|s| s.engine),
        )?;
        if fresh.id != plan.id
            || fresh.base != plan.base
            || plan.source(&self.store.workflow).is_none()
        {
            return Err(changed());
        }
        let selected = self
            .git
            .repository
            .as_ref()
            .and_then(|r| {
                r.branch_info.iter().find(|b| {
                    !b.remote
                        && Some(&b.full_ref) == plan.base.current_ref.as_ref()
                        && Some(&b.oid) == plan.base.head.as_ref()
                })
            })
            .ok_or_else(changed)?;
        let requests = plan.sides.each_ref().map(|side| git::BranchRequest {
            expected: plan.base.clone(),
            selected: Some(selected.clone()),
            action: git::BranchAction::Worktree {
                path: side.path.clone(),
                new_branch: Some(side.branch.clone()),
            },
        });
        let path = plan.workspace.clone();
        let id = plan.id;
        self.store.workflow.trials.push(plan);
        self.persist();
        self.git.operation = Some(GitOperation {
            worktree: path.clone(),
            probe: git::OperationProbe::start_parallel(path.clone(), id, requests),
            draft: String::new(),
            commit_push: None,
            automatic_stage: false,
            incoming_fetch: false,
        });
        self.git_operation_started_feedback(path, label("workflow.trial_creating"), cx);
        cx.notify();
        Ok(())
    }

    pub(in crate::app) fn finish_trial(
        &mut self,
        created: git::parallel::Created,
        cancelled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .store
            .workflow
            .trials
            .iter()
            .position(|p| p.id == created.id)
        else {
            return;
        };
        let plan = self.store.workflow.trials[index].clone();
        let source = plan.source(&self.store.workflow).cloned();
        for (i, result) in created.paths.into_iter().enumerate() {
            let mut side = plan.sides[i].clone();
            let launch = result.and_then(|path| {
                if self.store.workspaces.iter().any(|w| w.path == path) {
                    return Err(changed());
                }
                side.path = path.clone();
                let workspace = self.store.workspaces.len();
                self.store.workspaces.push(Workspace {
                    path,
                    sessions: vec![],
                });
                let source = source.as_ref().ok_or_else(changed)?;
                let child = side.fork_task(source, unix_now());
                let prompt = format!("{}\n\n{}", child.prompt(), label("workflow.trial_prompt"));
                let child_id = self.store.workflow.save_task(child)?;
                side.task = Some(child_id);
                if cancelled
                    || !self.writable
                    || self.closing
                    || self.updater.preparing()
                    || !self.store.cli.enabled(side.engine)
                    || !self
                        .store
                        .workspaces
                        .iter()
                        .any(|w| w.path == plan.workspace)
                    || git::repository_scope(&side.path) != git::repository_scope(&plan.workspace)
                    || git::worktree_branch(&side.path)
                        != Some(format!("refs/heads/{}", side.branch))
                {
                    return Err(changed());
                }
                let mut session = self.prepare_session_with_defaults(side.engine, false);
                ComposerSelection::new(side.engine).apply(&mut session);
                session.permission = PermissionLevel::WorkspaceWrite;
                let id = session.id;
                self.next_id += 1;
                side.session = Some((id, session.created_at));
                self.store.workspaces[workspace].sessions.push(session);
                self.store
                    .workflow
                    .tasks
                    .iter_mut()
                    .find(|task| task.id == child_id)
                    .ok_or_else(changed)?
                    .sessions
                    .push(id);
                // Persist the association in the same save barrier as the outgoing message.
                self.store.workflow.trials[index].sides[i] = side.clone();
                self.start_turn(workspace, Some(id), side.engine, prompt, true, cx)?;
                Ok(())
            });
            if let Err(error) = launch {
                self.notify_feedback(
                    NoticeSource::Git,
                    NoticeLevel::Error,
                    format!("{} · {}", side.engine.label(), error),
                    Some(NoticeTarget::Workspace(plan.workspace.clone())),
                    cx,
                );
                side.issue = Some(error.chars().take(1024).collect());
            }
            self.store.workflow.trials[index].sides[i] = side;
        }
        self.persist();
        cx.notify();
    }
}
