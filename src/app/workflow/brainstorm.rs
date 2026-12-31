use super::{Page, SessionDraft, WorkflowPanel, label};
use crate::{
    app::{ConduitApp, unix_now},
    domain::Provider,
    workflow::{TaskStatus, WorkItem},
};
use conduit::brainstorm::{
    MAX_CONCURRENT, Phase, RunState, Seat,
    direct::{Handoff, Plan, Reply, Role, TaskRef},
};
use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _,
    Styled as _, Window,
    base::Disableable as _,
    component::{
        Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Textarea, TextareaState},
        menu::{DropdownMenu as _, PopupMenuItem},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use std::path::Path;

type Model = (String, String);

pub(super) struct Fields {
    goal: Entity<TextareaState>,
    material: Entity<TextareaState>,
    models: [Option<Model>; 2],
    selected: Option<u64>,
    task: Option<TaskRef>,
    limits: (u8, [Option<u8>; 2]),
    show_transfer: bool,
}

impl Fields {
    pub(super) fn new(window: &mut Window, cx: &mut Context<WorkflowPanel>) -> Self {
        Self {
            goal: cx.new(|cx| {
                TextareaState::new(window, cx).placeholder(label("brainstorm.goal_hint"))
            }),
            material: cx.new(|cx| {
                TextareaState::new(window, cx).placeholder(label("brainstorm.material_hint"))
            }),
            models: [None, None],
            selected: None,
            task: None,
            limits: (2, [Some(1); 2]),
            show_transfer: false,
        }
    }

    pub(super) fn setup_visible(&self) -> bool {
        self.selected.is_none()
    }

    pub(super) fn has_selected_models(&self) -> bool {
        self.models.iter().all(Option::is_some)
    }
}

impl ConduitApp {
    pub(in crate::app) fn check_brainstorm_handoff(&self, session: u64) -> Result<(), String> {
        for discussion in self.store.brainstorms.values() {
            if let Some(handoff) = discussion.direct_plan().and_then(|plan| plan.handoff)
                && handoff.session == session
            {
                let task = task_at(self, discussion.workspace(), handoff.task)?;
                if !task.sessions.contains(&session) {
                    return Err(label("brainstorm.task_changed").into());
                }
            }
        }
        Ok(())
    }

    pub(in crate::app) fn open_brainstorm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_workflow_at(None, None, window, cx);
        if let Some(panel) = self
            .selected_workspace_path()
            .and_then(|workspace| self.workflow_panels.get(&workspace))
        {
            panel.update(cx, |panel, cx| {
                panel.page = Page::Brainstorm;
                panel.error = None;
                cx.notify();
            });
        }
    }
}

impl WorkflowPanel {
    fn open_linked_brainstorm_draft(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let result = self.host().and_then(|host| {
            host.update(cx, |app, cx| {
                let handoff = app
                    .store
                    .brainstorms
                    .get(&id)
                    .filter(|d| d.workspace() == self.workspace)
                    .and_then(|d| d.direct_plan())
                    .and_then(|p| p.handoff)
                    .ok_or_else(|| label("workflow.missing").to_owned())?;
                app.check_brainstorm_handoff(handoff.session)?;
                let index = app
                    .store
                    .workspaces
                    .iter()
                    .position(|w| {
                        w.path == self.workspace
                            && w.sessions
                                .iter()
                                .any(|s| s.id == handoff.session && !s.archived)
                    })
                    .ok_or_else(|| label("workflow.missing").to_owned())?;
                app.switch(index, Some(handoff.session), window, cx);
                Ok(())
            })
        });
        self.result(result, cx);
    }

    pub(super) fn brainstorm_from_task(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = self.host().ok().and_then(|host| {
            host.read(cx)
                .store
                .workflow
                .tasks
                .iter()
                .find(|task| task.id == id && task.workspace == self.workspace && !task.archived)
                .cloned()
        });
        let Some(task) = task else { return };
        self.brainstorm.selected = None;
        self.brainstorm.task = Some(TaskRef {
            id,
            revision: task.acceptance_revision,
        });
        let goal = format!("{}\n{}", task.title, task.goal);
        let material = task
            .criteria
            .iter()
            .map(|c| format!("- {}", c.text))
            .collect::<Vec<_>>()
            .join("\n");
        self.brainstorm
            .goal
            .update(cx, |state, cx| state.set_value(goal, window, cx));
        self.brainstorm
            .material
            .update(cx, |state, cx| state.set_value(material, window, cx));
        self.page = Page::Brainstorm;
        self.error = None;
        cx.notify();
    }

    pub(super) fn start_brainstorm(&mut self, cx: &mut Context<Self>) {
        let goal = self.brainstorm.goal.read(cx).value().trim().to_owned();
        let material = self.brainstorm.material.read(cx).value().trim().to_owned();
        let (limits, source) = (self.brainstorm.limits, self.brainstorm.task);
        let result = self.write(cx, |app, _| {
            if let Some(source) = source {
                task_at(app, &self.workspace, source)?;
            }
            let route = |seat: usize| {
                let (provider, model) = self.brainstorm.models[seat]
                    .as_ref()
                    .ok_or_else(|| label("brainstorm.select_models").to_owned())?;
                app.discussion_route(provider, model)
            };
            let routes = [route(0)?, route(1)?];
            let helpers = limits
                .1
                .map(|count| count.unwrap_or(limits.0).min(limits.0));
            app.add_discussion(
                self.workspace.clone(),
                goal,
                Plan::new(routes, material, helpers, source),
                limits,
            )
        });
        if let Ok(id) = result.as_ref() {
            self.brainstorm.selected = Some(*id);
            self.brainstorm.show_transfer = false;
        }
        self.result(result, cx);
    }

    fn update_brainstorm(
        &mut self,
        id: u64,
        action: impl FnOnce(&mut conduit::brainstorm::Discussion) -> bool,
        cx: &mut Context<Self>,
    ) {
        let result = self.write(cx, |app, _| {
            let discussion = app
                .store
                .brainstorms
                .get_mut(&id)
                .filter(|d| d.workspace() == self.workspace)
                .ok_or_else(|| label("workflow.missing").to_owned())?;
            action(discussion)
                .then_some(())
                .ok_or_else(|| label("brainstorm.action_unavailable").into())
        });
        self.result(result, cx);
    }

    fn transfer_brainstorm(
        &mut self,
        id: u64,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.host().is_ok_and(|host| {
            host.read(cx)
                .store
                .brainstorms
                .get(&id)
                .and_then(|d| d.direct_plan())
                .is_some_and(|p| p.handoff.is_some())
        }) {
            self.open_linked_brainstorm_draft(id, window, cx);
            return;
        }
        let result = self.write(cx, |app, cx| {
            let discussion = app
                .store
                .brainstorms
                .get(&id)
                .filter(|d| d.workspace() == self.workspace)
                .ok_or_else(|| label("workflow.missing").to_owned())?;
            let plan = discussion
                .direct_plan()
                .ok_or_else(|| label("workflow.missing").to_owned())?;
            let prompt = transfer_prompt(discussion)
                .ok_or_else(|| label("brainstorm.action_unavailable").to_owned())?;
            let task = plan.task;
            if let Some(task) = task {
                task_at(app, &self.workspace, task)?;
            }
            let title: String = discussion
                .goal()
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(60)
                .collect();
            let goal = discussion.goal().to_owned();
            let workflow_before = app.store.workflow.clone();
            let task = match task {
                Some(task) => task,
                None => {
                    let id = app.store.workflow.save_task(WorkItem {
                        id: 0,
                        workspace: self.workspace.clone(),
                        title: title.clone(),
                        goal,
                        branch: None,
                        sessions: vec![],
                        criteria: vec![],
                        status: TaskStatus::Planned,
                        archived: false,
                        created_at: unix_now(),
                        origin: None,
                        check_source: None,
                        acceptance_revision: 0,
                        acceptance_history: vec![],
                    })?;
                    TaskRef { id, revision: 1 }
                }
            };
            let session = match app.workflow_session(
                SessionDraft {
                    workspace: &self.workspace,
                    provider,
                    title: &title,
                    prompt: &prompt,
                    preset: None,
                },
                window,
                cx,
            ) {
                Ok(session) => session,
                Err(error) => {
                    app.store.workflow = workflow_before;
                    return Err(error);
                }
            };
            app.store
                .workflow
                .tasks
                .iter_mut()
                .find(|entry| entry.id == task.id)
                .unwrap()
                .sessions
                .push(session);
            app.store
                .brainstorms
                .get_mut(&id)
                .unwrap()
                .record_handoff(Handoff { task, session });
            Ok(())
        });
        self.result(result, cx);
    }

    pub(super) fn brainstorm_page(&self, writable: bool, cx: &mut Context<Self>) -> AnyElement {
        let Ok(host) = self.host() else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let mut discussions: Vec<_> = app
            .store
            .brainstorms
            .iter()
            .filter(|(_, d)| d.workspace() == self.workspace)
            .map(|(&id, _)| id)
            .collect();
        discussions.sort_unstable();
        let owner = cx.weak_entity();
        let history = Button::new("brainstorm-history")
            .small()
            .ghost()
            .label(label("brainstorm.history"))
            .dropdown_menu(move |mut menu, _, cx| {
                for id in discussions.iter().copied().rev() {
                    let title = host
                        .read(cx)
                        .store
                        .brainstorms
                        .get(&id)
                        .map(|d| {
                            d.goal()
                                .lines()
                                .next()
                                .unwrap_or_default()
                                .chars()
                                .take(70)
                                .collect::<String>()
                        })
                        .unwrap_or_default();
                    let owner = owner.clone();
                    menu = menu.item(PopupMenuItem::new(format!("#{id} · {title}")).on_click(
                        move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.brainstorm.selected = Some(id);
                                this.brainstorm.show_transfer = false;
                                this.error = None;
                                cx.notify();
                            });
                        },
                    ));
                }
                menu
            });
        let page = v_flex().gap_2().min_w_0().child(
            h_flex().gap_2().flex_wrap().child(history).child(
                Button::new("brainstorm-new")
                    .small()
                    .ghost()
                    .label(label("brainstorm.new"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.brainstorm.selected = None;
                        this.brainstorm.task = None;
                        this.brainstorm
                            .goal
                            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
                        this.brainstorm
                            .material
                            .update(cx, |state, cx| state.set_value(String::new(), window, cx));
                        this.error = None;
                        cx.notify();
                    })),
            ),
        );
        let app = self.host().unwrap();
        let app = app.read(cx);
        if let Some(id) = self.brainstorm.selected
            && let Some(d) = app.store.brainstorms.get(&id).cloned()
        {
            let engines: Vec<_> = Provider::ALL
                .into_iter()
                .filter(|p| app.store.cli.enabled(*p))
                .collect();
            let (total, children) = d.usage();
            let phase = d.phase();
            let (limit, _) = d.child_limits();
            let rows: Vec<_> = d
                .direct_rows()
                .map(|(id, role, state, reply)| (id, role, state, reply.cloned()))
                .collect();
            let has_unknown = rows
                .iter()
                .any(|(_, _, state, _)| *state == RunState::Unknown);
            let mut page = page
                .child(div().font_semibold().child(d.goal().to_owned()))
                .child(conduit::i18n::format(
                    "brainstorm.usage",
                    &[
                        ("total", total.to_string()),
                        ("max", MAX_CONCURRENT.to_string()),
                        ("children", children.to_string()),
                        ("limit", limit.to_string()),
                    ],
                ));
            if let Some(plan) = d.direct_plan() {
                for (seat, route) in plan.routes.iter().enumerate() {
                    let title = label(if seat == 0 {
                        "brainstorm.seat_a"
                    } else {
                        "brainstorm.seat_b"
                    });
                    page = page.child(
                        div().child(format!("{title} · {} · {}", route.model, route.destination)),
                    );
                }
            }
            let active = phase != Phase::Paused && phase != Phase::Complete;
            if active {
                page = page.child(
                    Button::new("brainstorm-stop")
                        .small()
                        .label(label("brainstorm.stop"))
                        .disabled(!writable)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_brainstorm(
                                id,
                                |d| {
                                    d.stop_direct();
                                    true
                                },
                                cx,
                            )
                        })),
                );
                page = page.child(self.limit_button(Some(id), 0, Some(limit), writable, cx));
                let (_, seats) = d.child_limits();
                for (index, count) in seats.into_iter().enumerate() {
                    page = page.child(self.limit_button(Some(id), index + 1, count, writable, cx));
                }
            } else if phase == Phase::Paused {
                page = page.child(label(if has_unknown {
                    "brainstorm.unknown"
                } else {
                    "brainstorm.paused"
                }));
                page = page.child(
                    Button::new("brainstorm-resume")
                        .small()
                        .label(label("brainstorm.resume"))
                        .disabled(!writable || total > 0)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.update_brainstorm(id, |d| d.resume(), cx)
                        })),
                );
            }
            for (run, role, state, reply) in rows {
                let title = match role {
                    Role::Proposal(Seat::First) => label("brainstorm.seat_a"),
                    Role::Proposal(_) => label("brainstorm.seat_b"),
                    Role::Helper(Seat::First, _) => label("brainstorm.helper_a"),
                    Role::Helper(..) => label("brainstorm.helper_b"),
                    Role::Host => label("brainstorm.host"),
                };
                let badge = label(match state {
                    RunState::Reserved => "brainstorm.saving",
                    RunState::Running | RunState::AwaitingApproval => "brainstorm.running",
                    RunState::Stopping => "brainstorm.stopping",
                    RunState::Unknown => "brainstorm.unknown_short",
                    RunState::Finished => "brainstorm.finished",
                });
                page = page.child(div().font_semibold().child(format!("{title} · {badge}")));
                let can_retry = d.direct_needs_retry(run, role);
                if let Some(reply) = reply {
                    page = page.child(div().child(match reply {
                        Reply::Text(text) => text.to_string(),
                        Reply::Failed(error) | Reply::Unknown(error) => error,
                    }));
                }
                if active && can_retry {
                    page = page.child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new(("brainstorm-retry", run))
                                    .small()
                                    .ghost()
                                    .label(label("brainstorm.retry"))
                                    .disabled(!writable)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.update_brainstorm(id, |d| d.retry_direct(role), cx)
                                    })),
                            )
                            .when_some(
                                match role {
                                    Role::Proposal(seat) => Some(seat),
                                    _ => None,
                                },
                                |row, seat| {
                                    row.child(
                                        Button::new(("brainstorm-skip", run))
                                            .small()
                                            .ghost()
                                            .label(label("brainstorm.skip"))
                                            .disabled(!writable)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.update_brainstorm(
                                                    id,
                                                    |d| d.skip_proposal(seat),
                                                    cx,
                                                )
                                            })),
                                    )
                                },
                            ),
                    );
                }
            }
            if phase == Phase::Complete {
                let linked = d.direct_plan().and_then(|p| p.handoff).is_some();
                page = page.child(
                    Button::new("brainstorm-transfer-preview")
                        .small()
                        .label(label(if linked {
                            "brainstorm.open_draft"
                        } else {
                            "brainstorm.preview"
                        }))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if linked {
                                this.open_linked_brainstorm_draft(id, window, cx);
                            } else {
                                this.brainstorm.show_transfer = !this.brainstorm.show_transfer;
                                cx.notify();
                            }
                        })),
                );
                if !linked && self.brainstorm.show_transfer {
                    let owner = cx.weak_entity();
                    page = page
                        .child(div().child(transfer_prompt(&d).unwrap_or_default()))
                        .child(
                            Button::new("brainstorm-draft")
                                .small()
                                .label(label("brainstorm.create_draft"))
                                .disabled(!writable || engines.is_empty())
                                .dropdown_menu(move |mut menu, _, _| {
                                    for provider in engines.iter().copied() {
                                        let owner = owner.clone();
                                        menu = menu.item(
                                            PopupMenuItem::new(provider.label()).on_click(
                                                move |_, window, cx| {
                                                    let _ = owner.update(cx, |this, cx| {
                                                        this.transfer_brainstorm(
                                                            id, provider, window, cx,
                                                        )
                                                    });
                                                },
                                            ),
                                        );
                                    }
                                    menu
                                }),
                        );
                }
            }
            return page.into_any_element();
        }
        let models: Vec<_> = app
            .store
            .providers
            .iter()
            .flat_map(|entry| {
                crate::app::encourager::encourager_model_ids(entry)
                    .into_iter()
                    .map(|model| (entry.id.clone(), entry.name.clone(), model))
            })
            .collect();
        let mut page = page
            .child(label("brainstorm.intro"))
            .child(label("brainstorm.concurrency_hint"))
            .child(div().font_semibold().child(label("brainstorm.goal")))
            .child(
                Textarea::new(&self.brainstorm.goal)
                    .h(px(95.))
                    .w_full()
                    .min_w_0(),
            )
            .child(div().font_semibold().child(label("brainstorm.material")))
            .child(
                Textarea::new(&self.brainstorm.material)
                    .h(px(85.))
                    .w_full()
                    .min_w_0(),
            );
        if models.is_empty() {
            page = page.child(label("brainstorm.no_models"));
        }
        for seat in 0..2 {
            let owner = cx.weak_entity();
            let options = models.clone();
            let chosen = self.brainstorm.models[seat]
                .as_ref()
                .and_then(|(provider, model)| {
                    models
                        .iter()
                        .find(|(id, _, candidate)| id == provider && candidate == model)
                });
            let line = chosen
                .map(|(_, name, model)| format!("{name} · {model}"))
                .unwrap_or_else(|| label("brainstorm.select_models").into());
            let endpoint = chosen
                .and_then(|(id, _, model)| app.discussion_route(id, model).ok())
                .map(|route| route.destination);
            page = page
                .child(div().font_semibold().child(label(if seat == 0 {
                    "brainstorm.seat_a"
                } else {
                    "brainstorm.seat_b"
                })))
                .child(
                    Button::new(("brainstorm-model", seat))
                        .small()
                        .label(line)
                        .disabled(options.is_empty())
                        .dropdown_menu(move |mut menu, _, _| {
                            for (id, name, model) in &options {
                                let owner = owner.clone();
                                let model = (id.clone(), model.clone());
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{name} · {}", model.1)).on_click(
                                        move |_, _, cx| {
                                            let _ = owner.update(cx, |this, cx| {
                                                this.brainstorm.models[seat] = Some(model.clone());
                                                cx.notify();
                                            });
                                        },
                                    ),
                                );
                            }
                            menu
                        }),
                )
                .when_some(endpoint, |page, endpoint| page.child(div().child(endpoint)))
                .child(self.limit_button(
                    None,
                    seat + 1,
                    self.brainstorm.limits.1[seat],
                    writable,
                    cx,
                ));
        }
        page.child(self.limit_button(None, 0, Some(self.brainstorm.limits.0), writable, cx))
            .into_any_element()
    }

    fn limit_button(
        &self,
        discussion: Option<u64>,
        scope: usize,
        value: Option<u8>,
        writable: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let owner = cx.weak_entity();
        let key = [
            "brainstorm.total_limit",
            "brainstorm.limit_a",
            "brainstorm.limit_b",
        ][scope];
        Button::new(("brainstorm-limit", scope))
            .small()
            .ghost()
            .disabled(!writable)
            .label(format!(
                "{} · {}",
                label(key),
                value
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| label("brainstorm.inherit").into())
            ))
            .dropdown_menu(move |mut menu, _, _| {
                let choices = (0..=3).map(Some).chain((scope != 0).then_some(None));
                for choice in choices {
                    let owner = owner.clone();
                    menu = menu.item(
                        PopupMenuItem::new(
                            choice
                                .map(|n| n.to_string())
                                .unwrap_or_else(|| label("brainstorm.inherit").into()),
                        )
                        .on_click(move |_, _, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                let change = |limits: &mut (u8, [Option<u8>; 2])| {
                                    if scope == 0 {
                                        limits.0 = choice.unwrap_or_default();
                                    } else {
                                        limits.1[scope - 1] = choice;
                                    }
                                };
                                if let Some(id) = discussion {
                                    this.update_brainstorm(
                                        id,
                                        |d| {
                                            let mut limits = d.child_limits();
                                            change(&mut limits);
                                            d.set_child_limits(limits.0, limits.1);
                                            true
                                        },
                                        cx,
                                    );
                                } else {
                                    change(&mut this.brainstorm.limits);
                                    cx.notify();
                                }
                            });
                        }),
                    );
                }
                menu
            })
            .into_any_element()
    }
}

fn task_at<'a>(
    app: &'a ConduitApp,
    workspace: &Path,
    source: TaskRef,
) -> Result<&'a WorkItem, String> {
    app.store
        .workflow
        .tasks
        .iter()
        .find(|t| {
            t.id == source.id
                && t.workspace == workspace
                && !t.archived
                && t.acceptance_revision == source.revision
        })
        .ok_or_else(|| label("brainstorm.task_changed").into())
}

fn transfer_prompt(d: &conduit::brainstorm::Discussion) -> Option<String> {
    Some(conduit::i18n::format(
        "brainstorm.execution_prompt",
        &[
            ("goal", d.goal().to_owned()),
            ("proposal", d.direct_host_output()?.to_owned()),
        ],
    ))
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
