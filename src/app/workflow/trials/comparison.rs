use super::*;
use git::parallel::Comparison;
mod files;

struct Compare {
    host: WeakEntity<ConduitApp>,
    _subscription: Subscription,
    id: u64,
    data: [Option<Result<Comparison, String>>; 2],
    chosen: Option<usize>,
    error: Option<String>,
    cancel: Arc<AtomicBool>,
}

impl Drop for Compare {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl ConduitApp {
    pub(super) fn open_trial(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let host = cx.weak_entity();
        let app = cx.entity();
        let view = cx.new(|cx| Compare {
            _subscription: cx.observe(&app, |_, _, cx| cx.notify()),
            host,
            id,
            data: [None, None],
            chosen: None,
            error: None,
            cancel: Default::default(),
        });
        if let Some(plan) = self.store.workflow.trials.iter().find(|p| p.id == id) {
            view.update(cx, |view, cx| view.refresh(plan, cx));
            window.open_dialog(cx, move |dialog, window, _| {
                let view = view.clone();
                dialog
                    .title(label("workflow.trial_compare"))
                    .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(1060.)))
                    .content(move |body, _, _| body.child(view.clone()))
            });
        }
    }
}

struct History<'a> {
    check: Option<&'a crate::review::verification::Record>,
    review: Option<&'a crate::review::ai::Review>,
}
fn history_for<'a>(app: &'a ConduitApp, side: &Side, session: &SessionRecord) -> History<'a> {
    let reviews = &app.store.reviews;
    let verification = reviews.verifications.records().iter().rev().find(|r| {
        r.workspace == side.path
            && r.requirements.as_ref().is_some_and(|req| {
                req.session.as_ref().is_some_and(|s| {
                    s.id == session.id
                        && s.created_at == session.created_at
                        && s.provider == side.engine
                }) && req.tasks.iter().any(|t| Some(t.identity.task) == side.task)
            })
    });
    let review = reviews.ai.iter().rev().find(|r| {
        r.target.workspace == side.path
            && r.evidence
                .as_ref()
                .and_then(|e| e.binding.source.as_ref())
                .is_some_and(|s| {
                    s.session == session.id
                        && s.created_at == session.created_at
                        && s.provider == side.engine
                })
    });
    History {
        check: verification,
        review,
    }
}

fn summary_text(history: &History, session: &SessionRecord) -> String {
    let verification = history.check.map(|r| {
        format!(
            "{} · {}",
            r.name,
            r.result
                .as_ref()
                .map(|result| result.outcome.label())
                .unwrap_or_else(|| label("review.controlled_pending").into())
        )
    });
    let review = history
        .review
        .map(|r| format!("{} · {}", r.target.path, r.state.label()));
    let none = || label("workflow.trial_none").to_string();
    let usage = session.usage.session_output_tokens;
    format!(
        "{}: {}\n{}: {}\n{}: {}",
        label("workflow.trial_usage"),
        if usage > 0 { usage.to_string() } else { none() },
        label("workflow.trial_checks"),
        verification.unwrap_or_else(none),
        label("workflow.trial_review"),
        review.unwrap_or_else(none)
    )
}

fn summary(value: &str) -> String {
    if value.trim().is_empty() {
        return label("workflow.trial_clean").into();
    }
    let mut lines = value.lines();
    let mut text = lines
        .by_ref()
        .take(50)
        .map(|line| line.chars().take(250).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n");
    if lines.next().is_some() {
        text.push_str("\n…");
    }
    text
}

impl Compare {
    fn refresh(&mut self, plan: &Trial, cx: &mut Context<Self>) {
        self.data = [None, None];
        self.chosen = None;
        self.error = None;
        self.cancel.store(true, Ordering::Release);
        self.cancel = Default::default();
        for (i, side) in plan.sides.iter().cloned().enumerate() {
            if side.task.is_none() {
                self.data[i] = Some(Err(side
                    .issue
                    .clone()
                    .unwrap_or_else(|| label("workflow.trial_not_started").into())));
                continue;
            }
            let cancel = self.cancel.clone();
            let source = plan.workspace.clone();
            let base = plan.base.clone();
            cx.spawn(async move |this, cx| {
                let token = cancel.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        git::parallel::compare(&source, &base, &side.path, &side.branch, &token)
                            .map_err(|e| format!("{e:#}"))
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if !cancel.load(Ordering::Acquire) {
                        view.data[i] = Some(result);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn open(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = self.host.upgrade() {
            host.update(cx, |app, cx| {
                let Some(side) = app
                    .store
                    .workflow
                    .trials
                    .iter()
                    .find(|t| t.id == self.id)
                    .map(|t| &t.sides[i])
                else {
                    return;
                };
                let Some((id, _)) = side.session else { return };
                if let Some(index) =
                    app.store.workspaces.iter().position(|w| {
                        w.path == side.path && w.sessions.iter().any(|s| side.matches(s))
                    })
                {
                    window.close_dialog(cx);
                    app.switch(index, Some(id), window, cx);
                }
            });
        }
    }

    fn merge(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(diff)) = &self.data[i] else {
            return;
        };
        if !diff.mergeable {
            return;
        }
        if self.chosen != Some(i) {
            self.chosen = Some(i);
            cx.notify();
            return;
        }
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let result = host.update(cx, |app, cx| {
            let plan = app
                .store
                .workflow
                .trials
                .iter()
                .find(|t| t.id == self.id)
                .ok_or_else(changed)?;
            if plan.source(&app.store.workflow).is_none()
                || app.selected_workspace_path().as_ref() != Some(&plan.workspace)
                || app.branch_operation_blocked(&plan.workspace).is_some()
                || plan.sides[i].branch != diff.branch.name
                || !app.store.workspaces.iter().any(|w| {
                    w.path == plan.sides[i].path
                        && w.sessions.iter().any(|s| plan.sides[i].matches(s))
                })
            {
                return Err(changed());
            }
            let request = git::BranchRequest {
                expected: plan.base.clone(),
                selected: Some(diff.branch.clone()),
                action: git::BranchAction::MergeTrial {
                    path: plan.sides[i].path.clone(),
                },
            };
            app.start_branch_operation(plan.workspace.clone(), request, cx)
                .then_some(())
                .ok_or_else(changed)
        });
        if let Err(e) = result {
            self.error = Some(e);
            self.chosen = None;
            cx.notify();
        } else {
            window.close_dialog(cx);
        }
    }

    fn actions(
        &self,
        app: &ConduitApp,
        plan: &Trial,
        session: &SessionRecord,
        i: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let history = history_for(app, &plan.sides[i], session);
        let mut row = h_flex().flex_wrap().gap_1();
        for (key, available) in [
            ("workflow.trial_check_details", history.check.is_some()),
            ("workflow.trial_review_details", history.review.is_some()),
        ] {
            if !available {
                continue;
            }
            let trial = self.id;
            let host = self.host.clone();
            row =
                row.child(
                    Button::new((key, i))
                        .small()
                        .ghost()
                        .label(label(key))
                        .on_click(move |_, window, cx| {
                            let Some(host) = host.upgrade() else { return };
                            let app = host.read(cx);
                            let Some(side) = app
                                .store
                                .workflow
                                .trials
                                .iter()
                                .find(|p| p.id == trial)
                                .map(|p| &p.sides[i])
                            else {
                                return;
                            };
                            let Some(session) = app
                                .store
                                .workspaces
                                .iter()
                                .find(|w| w.path == side.path)
                                .and_then(|w| w.sessions.iter().find(|s| side.matches(s)))
                            else {
                                return;
                            };
                            let history = history_for(app, side, session);
                            let text = if key == "workflow.trial_check_details" {
                                let Some(check) = history.check else { return };
                                crate::app::git_review::verification::details(check)
                            } else {
                                let Some(report) = history.review else { return };
                                let mut text = format!(
                                    "{} · {}\n{}",
                                    report.target.path,
                                    report.state.label(),
                                    report.fingerprint
                                );
                                for note in app.store.reviews.comments.iter().filter(|n| {
                                    n.target.workspace == side.path
                                        && n.ai.as_ref().is_some_and(|o| o.review == report.key)
                                }) {
                                    text.push_str(&format!(
                                        "\n\nL{}–{} · {}\n{}",
                                        note.anchor.start,
                                        note.anchor.end,
                                        note.status.label(),
                                        note.display_text()
                                    ));
                                }
                                text
                            };
                            let title = format!("{} · {}", side.engine.label(), label(key));
                            window.open_dialog(cx, move |dialog, window, _| {
                                let text = text.clone();
                                dialog
                                    .title(title.clone())
                                    .w((window.viewport_size().width - px(48.))
                                        .clamp(px(0.), px(820.)))
                                    .content(move |body, window, _| {
                                        body.child(
                                            div()
                                                .id("trial-history")
                                                .max_h(
                                                    (window.viewport_size().height - px(190.))
                                                        .max(px(120.)),
                                                )
                                                .overflow_y_scroll()
                                                .text_size(ui_text_size(12.))
                                                .child(text.clone()),
                                        )
                                    })
                            });
                        }),
                );
        }
        let configs: Vec<_> = app
            .store
            .workflow
            .run_configs
            .iter()
            .filter(|c| c.workspace == plan.workspace && c.id != 0)
            .map(|c| (c.id, c.name.clone()))
            .collect();
        if !configs.is_empty() {
            let owner = cx.weak_entity();
            row = row.child(
                Button::new(("trial-check", i))
                    .small()
                    .label(label("workflow.trial_check"))
                    .disabled(
                        !app.writable
                            || app.session_busy(session.id)
                            || session.archived
                            || plan.source(&app.store.workflow).is_none(),
                    )
                    .dropdown_menu(move |mut menu, _, _| {
                        for (id, name) in &configs {
                            let id = *id;
                            let owner = owner.clone();
                            menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                                move |_, window, cx| {
                                    let _ = owner.update(cx, |view, cx| {
                                        if let Some(host) = view.host.upgrade() {
                                            view.error = host
                                                .update(cx, |app, cx| {
                                                    app.open_trial_verification(
                                                        view.id, i, id, window, cx,
                                                    )
                                                })
                                                .err();
                                            cx.notify();
                                        }
                                    });
                                },
                            ));
                        }
                        menu
                    }),
            );
        }
        row.into_any_element()
    }

    fn column(&self, app: &ConduitApp, plan: &Trial, i: usize, cx: &Context<Self>) -> AnyElement {
        let side = &plan.sides[i];
        let session = app
            .store
            .workspaces
            .iter()
            .find(|w| w.path == side.path)
            .and_then(|w| w.sessions.iter().find(|s| side.matches(s)));
        let mut col = v_flex()
            .min_w_0()
            .flex_1()
            .gap_2()
            .border_1()
            .border_color(rgb(palette().border))
            .rounded_md()
            .p_3()
            .child(div().font_semibold().child(format!(
                "{} · {}",
                side.engine.label(),
                side.branch
            )))
            .child(display_path(&side.path));
        if let Some(session) = session {
            let state = if app.session_busy(session.id) {
                "workflow.trial_busy"
            } else if session.interrupted || session.exit_code.is_some_and(|c| c != 0) {
                "workflow.trial_unknown"
            } else {
                "workflow.trial_idle"
            };
            col = col
                .child(
                    h_flex().flex_wrap().gap_2().child(label(state)).child(
                        Button::new(("trial-session", i))
                            .small()
                            .label(label("workflow.trial_open"))
                            .on_click(cx.listener(move |this, _, w, cx| this.open(i, w, cx))),
                    ),
                )
                .child(summary_text(&history_for(app, side, session), session))
                .child(self.actions(app, plan, session, i, cx));
        }
        if side.task.is_some()
            && let Some(issue) = &side.issue
        {
            col = col.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(issue.clone()),
            );
        }
        match &self.data[i] {
            None => col.child(label("workflow.trial_loading")),
            Some(Err(error)) => col.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            ),
            Some(Ok(diff)) => {
                let chosen = self.chosen == Some(i);
                let ready = session.is_some()
                    && diff.mergeable
                    && plan.source(&app.store.workflow).is_some()
                    && app.branch_operation_blocked(&plan.workspace).is_none();
                col.child(diff.branch.oid.clone())
                    .child(div().font_medium().child(label("workflow.trial_pending")))
                    .child(summary(&diff.pending))
                    .child(div().font_medium().child(label("workflow.trial_committed")))
                    .child(summary(&diff.committed))
                    .when(chosen, |c| c.child(label("workflow.trial_merge_hint")))
                    .child(
                        Button::new(("trial-merge", i))
                            .small()
                            .disabled(!ready)
                            .label(label(if chosen {
                                "workflow.trial_confirm"
                            } else {
                                "workflow.trial_merge"
                            }))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.merge(i, window, cx)),
                            ),
                    )
            }
        }
        .into_any_element()
    }
}

impl Render for Compare {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(host) = self.host.upgrade() else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let Some(plan) = app
            .store
            .workflow
            .trials
            .iter()
            .find(|p| p.id == self.id)
            .cloned()
        else {
            return div().into_any_element();
        };
        let stale = plan.source(&app.store.workflow).is_none();
        let columns = if window.viewport_size().width < px(740.) {
            v_flex()
        } else {
            h_flex().items_start()
        };
        let columns = columns
            .w_full()
            .gap_2()
            .child(self.column(app, &plan, 0, cx))
            .child(self.column(app, &plan, 1, cx));
        v_flex()
            .id("trial-results")
            .min_w_0()
            .gap_2()
            .text_size(ui_text_size(12.))
            .max_h((window.viewport_size().height - px(190.)).max(px(150.)))
            .overflow_y_scroll()
            .child(heading(&plan))
            .child(label("workflow.trial_history"))
            .when(stale, |body| body.child(label("workflow.trial_stale")))
            .when_some(self.error.clone(), |body, error| body.child(error))
            .child(
                Button::new("trial-refresh")
                    .small()
                    .label(label("workflow.trial_refresh"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(latest) = host
                            .read(cx)
                            .store
                            .workflow
                            .trials
                            .iter()
                            .find(|p| p.id == this.id)
                            .cloned()
                        {
                            this.refresh(&latest, cx);
                        }
                    })),
            )
            .child(
                h_flex().gap_2().flex_wrap().children(
                    [
                        ("workflow.trial_files", git::ComparisonKind::WorkingTree),
                        ("workflow.trial_commits", git::ComparisonKind::Branches),
                    ]
                    .into_iter()
                    .map(|(key, kind)| {
                        Button::new(key)
                            .small()
                            .label(label(key))
                            .disabled(!self.data.iter().any(|d| matches!(d, Some(Ok(_)))))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_files(kind, window, cx)
                            }))
                    }),
                ),
            )
            .child(columns)
            .child(label("workflow.trial_blocked"))
            .into_any_element()
    }
}
