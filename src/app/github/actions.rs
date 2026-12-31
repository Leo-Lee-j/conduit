//! Explicit, snapshot-bound merge and CI dialogs for the Checks tab.
use super::*;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;
use crate::github::{
    actions::{Choice, Kind, Outcome, Plan, Subject},
    forge::Forge,
    write::WriteError,
};

fn title(kind: Kind, forge: Forge) -> &'static str {
    label(match (forge, kind) {
        (Forge::Github, Kind::Merge) => "github.action_merge_pr",
        (Forge::Gitlab, Kind::Merge) => "github.action_merge_mr",
        (Forge::Github, Kind::Run) => "github.action_run_workflow",
        (Forge::Gitlab, Kind::Run) => "github.action_run_pipeline",
    })
}

fn choice_label(choice: &Choice) -> String {
    match choice {
        Choice::Merge("merge") => label("github.action_commit").into(),
        Choice::Merge("squash") => label("github.action_squash").into(),
        Choice::Merge(_) => label("github.action_rebase").into(),
        Choice::ProjectDefault => label("github.action_default").into(),
        Choice::Workflow { name, path, .. } => format!("{name} · {path}"),
        Choice::Pipeline => label("github.action_run_pipeline").into(),
    }
}

impl PullRequestPanel {
    fn action_allowed(&self, s: &Subject, cx: &App) -> bool {
        !self.loading
            && self.error.is_none()
            && self.tab == 0
            && self.snapshot.as_ref().and_then(Subject::from_pr).as_ref() == Some(s)
            && self.host.upgrade().is_some_and(|host| {
                let app = host.read(cx);
                app.writable
                    && !app.closing
                    && app.selected_workspace_path().as_ref() == Some(&self.workspace)
                    && app
                        .store
                        .workspaces
                        .iter()
                        .any(|w| w.path == self.workspace)
            })
    }

    pub(super) fn request_actions(
        &self,
        pr: &crate::github::PullRequest,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let subject = Subject::from_pr(pr)?;
        let mut row = h_flex().gap_2().flex_wrap().items_center();
        for (id, kind) in [("request-run", Kind::Run), ("request-merge", Kind::Merge)] {
            let s = subject.clone();
            row = row.child(
                Button::new(id)
                    .small()
                    .debug_selector(move || id.into())
                    .label(title(kind, pr.forge))
                    .disabled(!writable || !self.action_allowed(&s, cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.action_allowed(&s, cx) {
                            return;
                        }
                        let Some(host) = this.host.upgrade() else {
                            return;
                        };
                        let parent = cx.weak_entity();
                        let token = this.cancel.clone();
                        let workspace = this.workspace.clone();
                        let title = title(kind, s.target.forge);
                        let form = cx.new(|cx| {
                            let mut form = ActionForm {
                                parent,
                                workspace,
                                token,
                                kind,
                                subject: s.clone(),
                                plan: None,
                                selected: None,
                                inputs: Default::default(),
                                error: None,
                                outcome: None,
                                uncertain: false,
                                loading: false,
                                sending: false,
                                cancel: Arc::new(AtomicBool::new(false)),
                                _task: Task::ready(()),
                                _subscription: cx.observe(&host, |_, _, cx| cx.notify()),
                            };
                            form.load(cx);
                            form
                        });
                        window.open_dialog(cx, move |dialog, window, cx| {
                            let view = form.clone();
                            let close = form.clone();
                            let idle = !form.read(cx).sending;
                            dialog
                                .title(title)
                                .overlay_closable(false)
                                .keyboard(idle)
                                .close_button(idle)
                                .on_cancel(move |_, _, cx| !close.read(cx).sending)
                                .w(px(
                                    (f32::from(window.viewport_size().width) - 48.).clamp(0., 620.)
                                ))
                                .content(move |body, _, _| body.child(view.clone()))
                        });
                    })),
            );
        }
        Some(row.into_any_element())
    }
}

struct ActionForm {
    parent: WeakEntity<PullRequestPanel>,
    workspace: PathBuf,
    token: Arc<AtomicBool>,
    kind: Kind,
    subject: Subject,
    plan: Option<Plan>,
    selected: Option<Choice>,
    inputs: std::collections::HashMap<u64, Entity<TextareaState>>,
    error: Option<String>,
    outcome: Option<Outcome>,
    uncertain: bool,
    loading: bool,
    sending: bool,
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
    _subscription: Subscription,
}

impl Drop for ActionForm {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl ActionForm {
    fn current(&self, cx: &App) -> bool {
        !self.token.load(Ordering::Acquire)
            && self.parent.upgrade().is_some_and(|parent| {
                let panel = parent.read(cx);
                panel.workspace == self.workspace
                    && Arc::ptr_eq(&panel.cancel, &self.token)
                    && panel.action_allowed(&self.subject, cx)
            })
    }

    // Each workflow owns its editor (including undo history) only for this dialog.
    fn select_choice(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready(cx) || self.selected.as_ref() == Some(&choice) {
            return;
        }
        if let Choice::Workflow { id, .. } = &choice {
            self.inputs
                .entry(*id)
                .or_insert_with(|| cx.new(|cx| TextareaState::new(window, cx).placeholder("{}")));
        }
        self.selected = Some(choice);
        self.error = None;
        cx.notify();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        self.plan = None;
        self.selected = None;
        let subject = self.subject.clone();
        let workspace = self.workspace.clone();
        let cancel = self.cancel.clone();
        let kind = self.kind;
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { subject.load(&workspace, kind, &cancel) })
                .await;
            let _ = this.update(cx, |form, cx| {
                form.loading = false;
                match result {
                    Ok(plan) => {
                        if plan.choices.len() == 1
                            && !matches!(plan.choices[0], Choice::Workflow { .. })
                        {
                            form.selected = Some(plan.choices[0].clone());
                        }
                        form.plan = Some(plan);
                    }
                    Err(error) => form.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn ready(&self, cx: &App) -> bool {
        !self.sending
            && !self.loading
            && !self.uncertain
            && self.outcome.is_none()
            && self.current(cx)
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let (Some(plan), Some(choice)) = (self.plan.clone(), self.selected.clone()) else {
            return;
        };
        if !plan.choices.contains(&choice) {
            return;
        }
        let workspace = self.workspace.clone();
        let cancel = self.cancel.clone();
        let raw = match &choice {
            Choice::Workflow { id, .. } => {
                let Some(input) = self.inputs.get(id) else {
                    return;
                };
                input.read(cx).value().to_string()
            }
            _ => String::new(),
        };
        self.sending = true;
        self.error = None;
        self._task = cx.spawn(async move |this, cx| {
            let root = workspace.clone();
            let ticket = cancel.clone();
            let prepared = cx
                .background_executor()
                .spawn(async move { plan.prepare(&root, &choice, &raw, &ticket) })
                .await;
            let result = match prepared {
                Ok(prepared) => {
                    let allowed = this
                        .update(cx, |form, cx| form.sending && form.current(cx))
                        .unwrap_or(false);
                    if allowed {
                        cx.background_executor()
                            .spawn(async move { prepared.perform(&workspace, &cancel) })
                            .await
                    } else {
                        Err(WriteError {
                            message: label("github.write_unavailable").into(),
                            uncertain: false,
                        })
                    }
                }
                Err(error) => Err(WriteError {
                    message: format!("{error:#}"),
                    uncertain: false,
                }),
            };
            let _ = this.update(cx, |form, cx| form.finish(result, cx));
        });
        cx.notify();
    }

    fn finish(&mut self, result: Result<Outcome, WriteError>, cx: &mut Context<Self>) {
        self.sending = false;
        match result {
            Err(error) => {
                self.error = Some(error.message);
                self.uncertain = error.uncertain;
            }
            Ok(outcome) => {
                self.outcome = Some(outcome);
                let _ = self.parent.update(cx, |panel, cx| {
                    if Arc::ptr_eq(&self.token, &panel.cancel)
                        && panel.snapshot.as_ref().and_then(Subject::from_pr).as_ref()
                            == Some(&self.subject)
                    {
                        panel.reload(cx);
                        if let Some(host) = panel.host.upgrade() {
                            let sidebar = host
                                .read(cx)
                                .github_ui
                                .sidebars
                                .get(&panel.workspace)
                                .cloned();
                            if let Some(sidebar) = sidebar {
                                sidebar.update(cx, |sidebar, cx| sidebar.refresh(cx));
                            }
                        }
                    }
                });
            }
        }
        cx.notify();
    }
}

impl Render for ActionForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.subject;
        let github = s.target.forge == Forge::Github;
        let merge = self.kind == Kind::Merge;
        let mut body = v_flex()
            .id("request-action-form")
            .debug_selector(|| "request-action-form".into())
            .w_full()
            .min_w_0()
            .gap_2()
            .text_size(ui_text_size(13.))
            .max_h(px(
                (f32::from(window.viewport_size().height) - 238.).max(100.)
            ))
            .overflow_y_scroll()
            .child(format!(
                "{}/{} · {}",
                s.target.host,
                s.target.project,
                s.target.forge.request_name(s.number)
            ))
            .child(format!("{} · {} → {}", s.branch, &s.head[..12], s.base));
        let done = self.outcome.is_some() || self.uncertain;
        let ready = self.ready(cx);
        if let Some(outcome) = &self.outcome {
            body = body.child(label(if matches!(outcome, Outcome::Merged) {
                "github.action_merged"
            } else {
                "github.action_accepted"
            }));
            if let Outcome::Run(url) = outcome {
                let url = url.clone();
                body = body.child(
                    Button::new("request-open-run")
                        .small()
                        .label(label("github.action_open_run"))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
        } else if self.uncertain {
            body = body.child(
                div()
                    .text_color(rgb(palette().warning_text))
                    .child(label("github.action_uncertain")),
            );
        } else if self.loading {
            body = body.child(label("github.loading"));
        } else if let Some(plan) = &self.plan {
            body = body.child(format!(
                "{} · {}",
                label("github.action_base"),
                &plan.base_sha[..12]
            ));
            if merge {
                if !plan.status.is_empty() {
                    body = body.child(format!(
                        "{} · {}",
                        label("github.action_status"),
                        plan.status
                    ));
                }
                if let Some(parent) = self.parent.upgrade()
                    && let Some(pr) = &parent.read(cx).snapshot
                    && (plan.status == "unstable"
                        || pr.limited
                        || pr.checks_error.is_some()
                        || pr.checks.iter().any(|c| {
                            !matches!(c.state.as_str(), "SUCCESS" | "NEUTRAL" | "SKIPPED")
                        }))
                {
                    body = body.child(
                        div()
                            .text_color(rgb(palette().warning_text))
                            .child(label("github.action_checks")),
                    );
                }
            }
            if plan.choices.len() == 1
                && self.selected.is_some()
                && !matches!(plan.choices[0], Choice::Workflow { .. })
            {
                body = body.child(choice_label(&plan.choices[0]));
            } else {
                let choices = plan.choices.clone();
                let selected = self.selected.clone();
                let form = cx.weak_entity();
                body = body.child(
                    ChoicePicker::new("request-action-choice")
                        .small()
                        .w_full()
                        .disabled(!ready)
                        .label(selected.as_ref().map(choice_label).unwrap_or_else(|| {
                            label(if merge {
                                "github.action_method"
                            } else {
                                "github.action_workflow"
                            })
                            .into()
                        }))
                        .choices(move |mut menu, _, _| {
                            for choice in &choices {
                                let form = form.clone();
                                let choice = choice.clone();
                                menu = menu.item(
                                    ChoiceItem::new(choice_label(&choice))
                                        .checked(selected.as_ref() == Some(&choice))
                                        .on_select(move |window, cx| {
                                            let _ = form.update(cx, |form, cx| {
                                                form.select_choice(choice.clone(), window, cx);
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                );
            }
            if github && !merge {
                if plan.limited {
                    body = body.child(label("github.action_limited"));
                }
                if let Some(Choice::Workflow { path, id, .. }) = &self.selected {
                    body = body
                        .child(format!("{path} · #{id}"))
                        .child(label("github.action_inputs"))
                        .child(
                            Textarea::new(&self.inputs[id])
                                .aria_label(label("github.action_inputs"))
                                .readonly(!ready)
                                .h(px(85.)),
                        );
                }
            }
            body = body.child(div().text_color(rgb(palette().muted)).child(label(
                match (github, merge) {
                    (true, true) => "github.action_gh_merge_hint",
                    (false, true) => "github.action_gl_merge_hint",
                    (true, false) => "github.action_gh_run_hint",
                    (false, false) => "github.action_gl_run_hint",
                },
            )));
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        if !done && !self.sending && !self.current(cx) {
            body = body.child(label("github.action_changed"));
        }
        let mut row = h_flex().gap_2().flex_wrap().justify_end().child(
            Button::new("request-action-close")
                .small()
                .ghost()
                .disabled(self.sending)
                .label(label(if done {
                    "git_ui.close"
                } else {
                    "github.cancel"
                }))
                .on_click(cx.listener(|this, _, window, cx| {
                    if !this.sending {
                        window.close_dialog(cx);
                    }
                })),
        );
        if !done && !self.loading {
            if self.error.is_some() {
                row = row.child(
                    Button::new("request-action-refresh")
                        .small()
                        .label(label("github.refresh"))
                        .disabled(!ready)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.ready(cx) {
                                this.load(cx);
                            }
                        })),
                );
            }
            if self.plan.is_some() {
                row = row.child(
                    Button::new("request-action-confirm")
                        .debug_selector(|| "request-action-confirm".into())
                        .primary()
                        .small()
                        .disabled(!ready || self.selected.is_none())
                        .label(label(if self.sending {
                            "github.sending"
                        } else if merge {
                            "github.action_confirm_merge"
                        } else {
                            "github.action_confirm_run"
                        }))
                        .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                );
            }
        }
        v_flex().gap_3().child(body).child(row)
    }
}
