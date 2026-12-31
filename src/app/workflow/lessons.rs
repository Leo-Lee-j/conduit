use super::*;
use crate::workflow::lessons::{self, Lesson, Origin, Suggestion};

#[cfg(all(test, feature = "ui-tests"))]
mod tests;

pub(super) struct Fields {
    pub(super) task: Option<u64>,
    editor: Entity<TextareaState>,
    candidate: Option<Suggestion>,
    drafts: BTreeMap<u64, (Suggestion, String)>,
    selected: HashSet<u64>,
    removed: Option<Lesson>,
    reviewer: Option<Provider>,
}
impl Fields {
    pub(super) fn select_task(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<WorkflowPanel>,
    ) {
        if self.task == Some(id) {
            return;
        }
        if let Some(previous) = self.candidate.take() {
            self.drafts.insert(
                previous.origin.task,
                (previous, self.editor.read(cx).value().to_string()),
            );
        }
        self.task = Some(id);
        let text = if let Some((candidate, text)) = self.drafts.remove(&id) {
            self.candidate = Some(candidate);
            text
        } else {
            String::new()
        };
        self.editor
            .update(cx, |editor, cx| editor.set_value(text, window, cx));
    }

    pub(super) fn new(window: &mut Window, cx: &mut Context<WorkflowPanel>) -> Self {
        Self {
            task: None,
            editor: cx.new(|cx| TextareaState::new(window, cx)),
            candidate: None,
            drafts: BTreeMap::new(),
            selected: HashSet::new(),
            removed: None,
            reviewer: None,
        }
    }
}
fn origin_label(origin: &Origin) -> String {
    let mut text = format!("#{} · v{}", origin.task, origin.revision);
    if let Some(id) = origin.criterion {
        text.push_str(&format!(" · {} #{id}", label("workflow.lesson_criterion")));
    }
    if let Some(id) = &origin.verification {
        text.push_str(&format!(" · {} {id}", label("workflow.check_previous")));
    }
    text
}
impl WorkflowPanel {
    fn set_review_rule(
        &mut self,
        provider: Option<Provider>,
        expected: Option<(Provider, u64)>,
        cx: &mut Context<Self>,
    ) {
        let result = self.write(cx, |app, _| {
            if app.selected_workspace_path().as_ref() != Some(&self.workspace)
                || app
                    .store
                    .workflow
                    .review_rules
                    .get(&self.workspace)
                    .copied()
                    != expected
            {
                return Err(label("workflow.unavailable").into());
            }
            if provider.is_some_and(|p| !app.store.cli.enabled(p)) {
                return Err(label("automation.engine_disabled").into());
            }
            app.store.workflow.set_reviewer(&self.workspace, provider)
        });
        self.result(result, cx);
    }
    fn save_lesson(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(candidate) = &self.lessons.candidate else {
            return;
        };
        if Some(candidate.origin.task) != self.lessons.task {
            return;
        }
        let text = self.lessons.editor.read(cx).value().to_string();
        let result = self.write(cx, |app, _| {
            let workflow = &mut app.store.workflow;
            let task = workflow
                .tasks
                .iter()
                .find(|t| t.workspace == self.workspace && t.id == candidate.origin.task)
                .ok_or_else(|| label("workflow.missing").to_owned())?;
            if !lessons::suggest(task, &app.store.reviews.verifications).contains(candidate) {
                return Err(label("review.preparation_changed").into());
            }
            workflow.keep_lesson(&self.workspace, candidate.origin.clone(), &text)
        });
        if let Ok(id) = &result {
            self.lessons.selected.insert(*id);
            self.lessons.candidate = None;
            self.lessons
                .editor
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.result(result, cx);
    }
    fn remove_lesson(&mut self, id: u64, cx: &mut Context<Self>) {
        let result = self.write(cx, |app, _| {
            let lessons = &mut app.store.workflow.lessons;
            let index = lessons
                .iter()
                .position(|l| l.workspace == self.workspace && l.id == id)
                .ok_or_else(|| label("workflow.missing").to_owned())?;
            Ok(lessons.remove(index))
        });
        if let Ok(lesson) = &result {
            self.lessons.removed = Some(lesson.clone());
            self.lessons.selected.remove(&id);
        }
        self.result(result, cx);
    }
    fn restore_lesson(&mut self, cx: &mut Context<Self>) {
        let Some(lesson) = &self.lessons.removed else {
            return;
        };
        let result = self.write(cx, |app, _| {
            app.store
                .workflow
                .keep_lesson(&self.workspace, lesson.origin.clone(), &lesson.text)
        });
        if result.is_ok() {
            self.lessons.removed = None;
        }
        self.result(result, cx);
    }
    fn use_lessons(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.write(cx, |app, cx| {
            let prompt = app
                .store
                .workflow
                .lesson_prompt(&self.workspace, &self.lessons.selected)?;
            app.workflow_session(
                SessionDraft {
                    workspace: &self.workspace,
                    provider,
                    title: label("workflow.lesson_library"),
                    prompt: &prompt,
                    preset: None,
                },
                window,
                cx,
            )
        });
        self.result(result, cx);
    }
    pub(super) fn lessons_page(&self, writable: bool, cx: &mut Context<Self>) -> AnyElement {
        let Ok(host) = self.host() else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let workflow = &app.store.workflow;
        let rule = workflow.review_rules.get(&self.workspace).copied();
        let enabled: Vec<_> = Provider::ALL
            .into_iter()
            .filter(|p| app.store.cli.enabled(*p))
            .collect();
        let owner = cx.weak_entity();
        let mut controls = h_flex().flex_wrap().items_center().gap_2();
        if let Some((engine, _)) = rule {
            let status = if enabled.contains(&engine) {
                "workflow.auto_active"
            } else {
                "workflow.auto_paused"
            };
            controls = controls
                .child(conduit::i18n::format(
                    status,
                    &[("engine", engine.label().to_string())],
                ))
                .child(
                    Button::new("auto-review-disable")
                        .small()
                        .disabled(!writable)
                        .label(label("workflow.auto_disable"))
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            panel.set_review_rule(None, rule, cx)
                        })),
                );
        } else {
            let selected = self.lessons.reviewer.filter(|p| enabled.contains(p));
            let engines = enabled.clone();
            controls = controls
                .child(
                    ChoicePicker::new("auto-review-engine")
                        .small()
                        .disabled(!writable || engines.is_empty())
                        .label(selected.map_or(label("workflow.auto_select"), |p| p.label()))
                        .choices(move |mut menu, _, _| {
                            for &engine in &engines {
                                let owner = owner.clone();
                                menu = menu.item(
                                    ChoiceItem::new(engine.label())
                                        .checked(selected == Some(engine))
                                        .on_select(move |_, cx| {
                                            let _ = owner.update(cx, |panel, cx| {
                                                panel.lessons.reviewer = Some(engine);
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                )
                .child(
                    Button::new("auto-review-enable")
                        .small()
                        .disabled(!writable || selected.is_none())
                        .label(label("workflow.auto_enable"))
                        .on_click(cx.listener(move |panel, _, window, cx| {
                            let Some(engine) = selected else { return };
                            let owner = cx.weak_entity();
                            let workspace = display_path(&panel.workspace);
                            window.open_alert_dialog(cx, move |dialog, window, _| {
                                let owner = owner.clone();
                                dialog
                                    .confirm()
                                    .title(format!(
                                        "{} · {}",
                                        label("workflow.auto_review"),
                                        engine.label()
                                    ))
                                    .description(
                                        v_flex()
                                            .id("auto-review-preview")
                                            .gap_2()
                                            .max_h(
                                                (window.viewport_size().height - px(210.))
                                                    .max(px(120.)),
                                            )
                                            .overflow_y_scroll()
                                            .child(div().font_semibold().child(workspace.clone()))
                                            .child(label("workflow.auto_hint")),
                                    )
                                    .ok_text(label("workflow.auto_confirm"))
                                    .cancel_text(label("catalog.cancel"))
                                    .on_ok(move |_, _, cx| {
                                        let _ = owner.update(cx, |panel, cx| {
                                            panel.set_review_rule(Some(engine), rule, cx)
                                        });
                                        true
                                    })
                            });
                        })),
                );
        }
        let mut body = v_flex()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(div().font_semibold().child(label("workflow.auto_review")))
            .child(label(if rule.is_some() {
                "workflow.auto_running_hint"
            } else if enabled.is_empty() {
                "workflow.auto_no_engine"
            } else {
                "workflow.auto_off_hint"
            }))
            .child(controls)
            .child(
                div()
                    .pt_2()
                    .font_semibold()
                    .child(label("workflow.lesson_library")),
            )
            .child(label("workflow.lesson_hint"));
        if let Some(task) = self.lessons.task.and_then(|id| {
            workflow
                .tasks
                .iter()
                .find(|t| t.workspace == self.workspace && t.id == id)
        }) {
            let suggestions = lessons::suggest(task, &app.store.reviews.verifications);
            body = body.child(
                div()
                    .font_medium()
                    .child(format!("#{} · {}", task.id, task.title)),
            );
            if suggestions.is_empty() {
                body = body.child(label("workflow.lesson_empty"));
            }
            for (index, candidate) in suggestions.into_iter().enumerate() {
                let saved = workflow
                    .lessons
                    .iter()
                    .any(|l| l.workspace == self.workspace && l.text == candidate.text);
                body = body.child(
                    v_flex()
                        .gap_1()
                        .child(origin_label(&candidate.origin))
                        .child(candidate.text.clone())
                        .child(
                            Button::new(("lesson-choose", index))
                                .small()
                                .ghost()
                                .disabled(!writable || saved || self.lessons.candidate.is_some())
                                .label(label(if saved {
                                    "workflow.lesson_saved"
                                } else {
                                    "workflow.lesson_edit"
                                }))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.lessons.editor.update(cx, |input, cx| {
                                        input.set_value(candidate.text.clone(), window, cx)
                                    });
                                    this.lessons.candidate = Some(candidate.clone());
                                    this.error = None;
                                    cx.notify();
                                })),
                        ),
                );
            }
        }
        if let Some(candidate) = &self.lessons.candidate {
            body = body
                .child(origin_label(&candidate.origin))
                .child(Textarea::new(&self.lessons.editor).h(px(94.)))
                .child(
                    h_flex()
                        .gap_1()
                        .flex_wrap()
                        .child(
                            Button::new("lesson-save")
                                .small()
                                .disabled(!writable)
                                .label(label("workflow.lesson_save"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.save_lesson(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("lesson-cancel")
                                .small()
                                .ghost()
                                .label(label("catalog.cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.lessons.candidate = None;
                                    this.error = None;
                                    cx.notify();
                                })),
                        ),
                );
        }
        let owner = cx.weak_entity();
        body = body.child(
            Button::new("lesson-use")
                .small()
                .disabled(!writable || self.lessons.selected.is_empty() || enabled.is_empty())
                .label(conduit::i18n::format(
                    "workflow.lesson_use",
                    &[("count", self.lessons.selected.len().to_string())],
                ))
                .dropdown_menu(move |mut menu, _, _| {
                    for provider in enabled.iter().copied() {
                        let owner = owner.clone();
                        menu = menu.item(PopupMenuItem::new(provider.label()).on_click(
                            move |_, window, cx| {
                                let _ = owner.update(cx, |panel, cx| {
                                    panel.use_lessons(provider, window, cx)
                                });
                            },
                        ));
                    }
                    menu
                }),
        );
        if self.lessons.removed.is_some() {
            body = body.child(
                Button::new("lesson-undo")
                    .small()
                    .ghost()
                    .label(label("workflow.lesson_undo"))
                    .disabled(!writable)
                    .on_click(cx.listener(|this, _, _, cx| this.restore_lesson(cx))),
            );
        }
        for lesson in workflow
            .lessons
            .iter()
            .rev()
            .filter(|l| l.workspace == self.workspace)
        {
            let id = lesson.id;
            let task = lesson.origin.task;
            let created = lesson.origin.created_at;
            let selected = self.lessons.selected.contains(&id);
            body = body.child(
                v_flex()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(rgb(palette().border))
                    .child(origin_label(&lesson.origin))
                    .child(lesson.text.clone())
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                Button::new(("lesson-select", id))
                                    .small()
                                    .ghost()
                                    .selected(selected)
                                    .label(label(if selected {
                                        "workflow.lesson_selected"
                                    } else {
                                        "workflow.lesson_select"
                                    }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.lessons.selected.remove(&id) {
                                            this.lessons.selected.insert(id);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("lesson-source", id))
                                    .small()
                                    .ghost()
                                    .label(label("workflow.trace_source"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Ok(host) = this.host() {
                                            host.update(cx, |app, cx| {
                                                if app.store.workflow.tasks.iter().any(|t| {
                                                    t.id == task
                                                        && t.workspace == this.workspace
                                                        && t.created_at == created
                                                }) {
                                                    let weak = cx.weak_entity();
                                                    window.defer(cx, move |window, cx| {
                                                        let _ = weak.update(cx, |app, cx| {
                                                            app.open_workflow_task(task, window, cx)
                                                        });
                                                    });
                                                }
                                            });
                                        }
                                    })),
                            )
                            .child(
                                Button::new(("lesson-delete", id))
                                    .small()
                                    .ghost()
                                    .disabled(!writable)
                                    .label(label("workflow.lesson_delete"))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_lesson(id, cx)
                                    })),
                            ),
                    ),
            );
        }
        body.into_any_element()
    }
}
