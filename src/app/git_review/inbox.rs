//! Saved feedback remains reachable after a file is renamed, committed or removed.
use super::*;
mod controlled;
mod execution;
mod follow_up;
mod remote;

struct ReviewInbox {
    host: WeakEntity<ConduitApp>,
    workspace: PathBuf,
    error: Option<String>,
    shown: usize,
    reports_shown: usize,
    remote_shown: usize,
    expanded_commands: std::collections::HashSet<String>,
    _subscription: Subscription,
}

impl ConduitApp {
    pub(in crate::app) fn review_inbox_button(
        &self,
        cx: &mut Context<Self>,
        popover: Option<WeakEntity<gpui_kit::component::popover::PopoverState>>,
    ) -> Button {
        let workspace = self.selected_workspace_path();
        let pending = self
            .store
            .reviews
            .comments
            .iter()
            .filter(|comment| {
                workspace.as_ref() == Some(&comment.target.workspace)
                    && matches!(
                        comment.status,
                        review::Status::Open | review::Status::NeedsReview
                    )
            })
            .count();
        let description =
            conduit::i18n::format("review.inbox_pending", &[("count", pending.to_string())]);
        Button::new("review-inbox")
            .cursor_pointer()
            .small()
            .ghost()
            .compact()
            .icon(FullIconName::MessageSquare)
            .when(pending > 0, |button| button.label(pending.to_string()))
            .accessibility_label(description.clone())
            .tooltip(description)
            .disabled(workspace.is_none())
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(popover) = &popover {
                    let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                }
                this.open_review_inbox(window, cx);
            }))
    }

    pub(in crate::app) fn open_review_inbox(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.selected_workspace_path() else {
            return;
        };
        let keys: Vec<_> = self
            .store
            .reviews
            .ai
            .iter()
            .rev()
            .filter(|r| r.target.workspace == workspace)
            .take(10)
            .map(|r| r.key.clone())
            .collect();
        for key in keys {
            self.recheck_review_evidence(&key, cx);
        }
        let host = cx.entity();
        let view = cx.new(|cx| ReviewInbox {
            host: host.downgrade(),
            workspace,
            error: None,
            shown: 30,
            reports_shown: 10,
            remote_shown: 10,
            expanded_commands: Default::default(),
            _subscription: cx.observe(&host, |_, _, cx| cx.notify()),
        });
        window.open_dialog(cx, move |dialog, window, _| {
            let size = window.viewport_size();
            let view = view.clone();
            dialog
                .title(label("review.inbox"))
                .w(px((f32::from(size.width) - 48.).clamp(280., 850.)))
                .content(move |content, _, _| content.child(view.clone()))
        });
    }
}

impl ReviewInbox {
    fn open_source(
        &mut self,
        id: u64,
        created_at: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        match host.update(cx, |app, cx| {
            app.open_ai_review_session(&self.workspace, id, created_at, window, cx)
        }) {
            Ok(()) => {
                window.close_dialog(cx);
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn remove_report(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        host.update(cx, |app, cx| {
            if !app.writable || app.closing {
                return;
            }
            let Some(index) = app
                .store
                .reviews
                .ai
                .iter()
                .position(|r| r.key == key && r.target.workspace == self.workspace)
            else {
                return;
            };
            if app.session_busy(app.store.reviews.ai[index].session) {
                return;
            }
            app.store.reviews.ai.remove(index);
            app.persist();
            cx.notify();
        });
    }

    fn attach(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let result = host.update(cx, |app, cx| {
            let comment = app
                .store
                .reviews
                .comments
                .iter()
                .find(|c| c.id == id && c.target.workspace == self.workspace)
                .ok_or_else(|| label("review.target_missing").to_owned())?;
            let feedback = app.store.reviews.feedback(&comment.target, &[id], "")?;
            // Use the selected conversation only when it belongs to this workspace.
            let session = (app.selected_workspace_path().as_ref() == Some(&self.workspace))
                .then_some(app.selected_session)
                .flatten();
            app.append_review_draft(&self.workspace, session, None, &feedback, window, cx)
        });
        match result {
            Ok(()) => {
                window.close_dialog(cx);
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn set_status(&mut self, id: u64, status: Status, cx: &mut Context<Self>) {
        if let Some(host) = self.host.upgrade() {
            host.update(cx, |app, cx| {
                if !app.writable || app.closing {
                    return;
                }
                if let Some(note) = app
                    .store
                    .reviews
                    .comments
                    .iter_mut()
                    .find(|c| c.id == id && c.target.workspace == self.workspace)
                {
                    note.status = status;
                    app.persist();
                    cx.notify();
                }
            });
        }
    }
}

impl Render for ReviewInbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(host) = self.host.upgrade() else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let writable = app.writable && !app.closing;
        let notes: Vec<_> = app
            .store
            .reviews
            .comments
            .iter()
            .filter(|c| c.target.workspace == self.workspace)
            .rev()
            .collect();
        let mut body = v_flex()
            .id("review-inbox-body")
            .w_full()
            .gap_2()
            .max_h(px(
                (f32::from(window.viewport_size().height) - 200.).max(160.)
            ))
            .overflow_y_scroll()
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .child(self.workspace.display().to_string()),
            )
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .text_color(rgb(palette().muted))
                    .child(label("review.inbox_hint")),
            );
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        if let Some(error) = &app.persistence.error {
            body = body.child(div().text_color(rgb(palette().danger_text)).child(
                conduit::i18n::format("review.save_failed", &[("error", error.clone())]),
            ));
        }
        body = body.child(self.controlled_records(&app.store.reviews.verifications, writable, cx));
        let reports: Vec<_> = app
            .store
            .reviews
            .ai
            .iter()
            .filter(|r| r.target.workspace == self.workspace)
            .rev()
            .collect();
        if !reports.is_empty() {
            body = body.child(
                div()
                    .text_size(ui_text_size(12.))
                    .child(label("review.ai_reports")),
            );
        }
        for report in reports.iter().take(self.reports_shown) {
            let key = report.key.clone();
            let check_key = key.clone();
            let id = report.session;
            let created_at = report.session_created_at;
            body = body.child(
                v_flex()
                    .id(SharedString::from(format!("ai-review-{key}")))
                    .gap_1()
                    .p_2()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded_md()
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .child(format!("{} · {}", report.target.path, report.target.source)),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(11.))
                            .child(report.state.label()),
                    )
                    .child(self.report_follow_up(report, cx))
                    .child(self.command_evidence(
                        &format!("report-{key}"),
                        report.evidence.as_deref(),
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(ui_text_size(11.))
                            .child(app.review_evidence_label(
                                report.evidence.as_deref(),
                                Some(report),
                                None,
                            )),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_1()
                            .child(
                                Button::new(SharedString::from(format!("ai-review-check-{key}")))
                                    .small()
                                    .ghost()
                                    .label(label(if report.check.running {
                                        "review.evidence_checking"
                                    } else {
                                        "review.evidence_recheck"
                                    }))
                                    .disabled(
                                        report.check.running
                                            || app.closing
                                            || report.evidence.as_ref().is_none_or(|e| {
                                                e.binding.query.is_none()
                                                    && e.binding
                                                        .controlled
                                                        .as_ref()
                                                        .is_none_or(|r| r.records.is_empty())
                                            }),
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(host) = this.host.upgrade() {
                                            host.update(cx, |app, cx| {
                                                app.recheck_review_evidence(&check_key, cx)
                                            });
                                        }
                                    })),
                            )
                            .children(
                                report
                                    .evidence
                                    .as_ref()
                                    .and_then(|e| e.binding.source.as_ref())
                                    .map(|source| {
                                        let id = source.session;
                                        let created_at = source.created_at;
                                        Button::new(SharedString::from(format!(
                                            "ai-review-development-{key}"
                                        )))
                                        .small()
                                        .ghost()
                                        .label(label("review.evidence_open_development"))
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.open_source(id, created_at, window, cx)
                                            }),
                                        )
                                    }),
                            )
                            .child(
                                Button::new(SharedString::from(format!("ai-review-source-{key}")))
                                    .small()
                                    .ghost()
                                    .label(label("review.ai_open_source"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_source(id, created_at, window, cx)
                                    })),
                            )
                            .child(
                                Button::new(SharedString::from(format!("ai-review-remove-{key}")))
                                    .small()
                                    .ghost()
                                    .label(label("review.ai_remove"))
                                    .tooltip(label("review.ai_remove_hint"))
                                    .disabled(!writable || app.session_busy(id))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.remove_report(&key, cx)
                                    })),
                            ),
                    ),
            );
        }
        if reports.len() > self.reports_shown {
            body = body.child(
                Button::new("ai-review-more")
                    .small()
                    .label(label("review.more"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.reports_shown += 10;
                        cx.notify();
                    })),
            );
        }
        if notes.is_empty() {
            body = body.child(label("review.no_comments"));
        }
        for note in notes.iter().take(self.shown) {
            let id = note.id;
            let owner = cx.weak_entity();
            body = body.child(
                v_flex()
                    .id(("saved-review", id))
                    .gap_1()
                    .p_2()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded_md()
                    .child(div().text_size(ui_text_size(12.)).child(format!(
                        "#{} · {} · {}",
                        id,
                        note.target.path,
                        location(&note.anchor)
                    )))
                    .child(
                        div()
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(palette().muted))
                            .child(note.target.source.clone()),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .child(note.display_text()),
                    )
                    .children(note.ai.as_ref().map(|origin| {
                        div()
                            .text_size(ui_text_size(11.))
                            .child(app.review_evidence_label(
                                origin.evidence.as_deref(),
                                app.store.reviews.ai.iter().find(|r| r.key == origin.review),
                                None,
                            ))
                    }))
                    .child(
                        div()
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(palette().muted))
                            .child(note.anchor.snippet.clone()),
                    )
                    .child(self.finding_follow_up(note, cx))
                    .child(self.command_evidence(
                        &format!("finding-{id}"),
                        note.ai.as_ref().and_then(|o| o.evidence.as_deref()),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .children(note.ai.as_ref().map(|origin| {
                                let session = origin.session;
                                let created_at = origin.session_created_at;
                                Button::new(("saved-review-source", id))
                                    .small()
                                    .ghost()
                                    .label(label("review.ai_open_source"))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_source(session, created_at, window, cx)
                                    }))
                            }))
                            .child(
                                ChoicePicker::new(("saved-review-status", id))
                                    .small()
                                    .ghost()
                                    .label(note.status.label())
                                    .disabled(!writable)
                                    .choices(move |mut menu, _, _| {
                                        for status in Status::ALL {
                                            let owner = owner.clone();
                                            menu = menu.item(
                                                ChoiceItem::new(status.label()).on_select(
                                                    move |_, cx| {
                                                        let _ = owner.update(cx, |this, cx| {
                                                            this.set_status(id, status, cx)
                                                        });
                                                    },
                                                ),
                                            );
                                        }
                                        menu
                                    }),
                            )
                            .child(
                                Button::new(("saved-review-attach", id))
                                    .small()
                                    .ghost()
                                    .label(label("review.attach_note"))
                                    .disabled(!writable)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.attach(id, window, cx)
                                    })),
                            ),
                    ),
            );
        }
        if notes.len() > self.shown {
            body = body.child(
                Button::new("saved-review-more")
                    .small()
                    .label(label("review.more"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shown += 30;
                        cx.notify();
                    })),
            );
        }
        body.child(self.remote_threads(cx)).into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{ElementId, Event, SharedString, Status, Target, px, review};
    use crate::app::queue::tests::{fixture, running};
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    fn click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
        let id = id.into();
        let bounds = cx.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &id)
                .expect("review button is rendered")
                .bounds()
        });
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        draw(cx);
    }

    #[gpui_kit::test]
    fn inbox_repair_claim_is_explicit_and_never_resolves_a_finding(cx: &mut TestAppContext) {
        let _locale = crate::test_support::scoped("en");
        let (app, cx, root) = fixture(cx, "review-repair-claim");
        cx.simulate_resize(gpui_kit::size(px(1000.), px(850.)));
        let id = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                let patch =
                    "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n";
                let id = app
                    .store
                    .reviews
                    .add(
                        Target {
                            workspace: root.clone(),
                            path: "a.rs".into(),
                            source: "working-tree:All".into(),
                        },
                        review::Anchor::capture(patch, review::Side::Modified, 1, 1).unwrap(),
                        "Handle an empty input",
                    )
                    .unwrap();
                app.prepare_repair(&root, id, Some(1), window, cx).unwrap();
                app.open_review_inbox(window, cx);
                id
            })
        });
        draw(cx);
        click(cx, ("review-repaired", id));
        cx.update(|_, cx| {
            let app = app.read(cx);
            let note = &app.store.reviews.comments[0];
            assert_eq!(note.status, Status::Open);
            assert!(note.repair.as_ref().unwrap().reported_at.is_some());
            assert!(note.verifications.is_empty());
            assert!(app.session_control.runs.is_empty());
            assert!(app.store.reviews.viewed.is_empty());
        });
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.writable = false;
                cx.notify();
            })
        });
        draw(cx);
        click(cx, ("review-repaired", id));
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(
                app.store.reviews.comments[0]
                    .repair
                    .as_ref()
                    .unwrap()
                    .revision,
                2
            );
        });
    }

    #[gpui_kit::test]
    fn review_commands_expand_and_navigate_only_to_unchanged_source_records(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::scoped("en");
        let (app, cx, root) = fixture(cx, "review-command-evidence");
        cx.simulate_resize(gpui_kit::size(px(1000.), px(1100.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                let mut source = crate::review::execution::tests::source();
                let ticket = source
                    .command_observations
                    .reserve(&source.messages[3], source.provider)
                    .unwrap();
                let unavailable = ticket.capture(&root, None);
                assert!(source.command_observations.finish(&ticket, unavailable));
                let session = app.session_mut(1).unwrap();
                session.provider = source.provider;
                session.messages = source.messages;
                session.command_observations = source.command_observations;
                app.store.reviews.verifications =
                    review::verification::evidence::tests::ledger(&root);
                let review = review::ai::Review::capture(
                    Target {
                        workspace: root.clone(),
                        path: "a.rs".into(),
                        source: "working-tree:All".into(),
                    },
                    "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n",
                )
                .unwrap();
                app.prepare_structured_review(
                    review,
                    crate::domain::Provider::Claude,
                    "Review patch",
                    None,
                    window,
                    cx,
                )
                .unwrap();
            })
        });
        cx.run_until_parked();
        let key = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let review = &app.store.reviews.ai[0];
                let key = review.key.clone();
                assert!(app.input.read(cx).value().contains("cargo test"));
                assert!(app.input.read(cx).value().contains("failure output"));
                assert_eq!(
                    review
                        .evidence
                        .as_ref()
                        .unwrap()
                        .binding
                        .controlled
                        .as_ref()
                        .unwrap()
                        .records
                        .len(),
                    1
                );
                assert!(
                    app.input
                        .read(cx)
                        .value()
                        .contains(conduit::i18n::text_static("review.commands_hint"))
                );
                assert!(
                    review
                        .evidence
                        .as_ref()
                        .unwrap()
                        .binding
                        .commands
                        .as_ref()
                        .unwrap()
                        .records[0]
                        .observation
                        .is_some()
                );
                assert!(app.session_control.runs.is_empty());
                app.open_review_inbox(window, cx);
                key
            })
        });
        draw(cx);
        click(
            cx,
            SharedString::from(format!("bound-controlled-report-{key}")),
        );
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                assert!(
                    app.store
                        .reviews
                        .verifications
                        .remove(&root, "controlled-check")
                );
                let evidence = app.store.reviews.ai[0].evidence.as_ref().unwrap();
                assert_eq!(
                    evidence.binding.controlled.as_ref().unwrap().records[0]
                        .record
                        .result
                        .as_ref()
                        .unwrap()
                        .outcome,
                    review::verification::Outcome::Exited(1)
                );
                cx.notify();
            })
        });
        draw(cx);
        click(
            cx,
            SharedString::from(format!("bound-controlled-report-{key}")),
        );
        click(
            cx,
            SharedString::from(format!("review-commands-report-{key}")),
        );
        let open = SharedString::from(format!("review-command-source-report-{key}-0"));
        // Changing the result after capture prevents a stale link from navigating.
        cx.update(|_, cx| {
            app.update(cx, |app, _| {
                app.session_mut(1).unwrap().messages[3].detail.push(' ');
            })
        });
        click(cx, open.clone());
        cx.update(|_, cx| assert_ne!(app.read(cx).selected_session, Some(1)));
        cx.update(|_, cx| {
            app.update(cx, |app, _| {
                app.session_mut(1).unwrap().messages[3].detail.pop();
            })
        });
        click(cx, open);
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(
                app.message_focus.as_ref().map(|(_, key, _)| key.as_str()),
                Some("user")
            );
            assert!(app.store.reviews.comments.is_empty());
            assert!(app.store.reviews.viewed.is_empty());
            assert!(app.session_control.runs.is_empty());
        });
    }

    #[gpui_kit::test]
    fn review_inbox_removes_only_idle_reports_and_keeps_comment_source_navigation(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, root) = fixture(cx, "review-inbox-ai");
        cx.simulate_resize(gpui_kit::size(px(1000.), px(850.)));
        let (key, sender) = cx.update(|window, cx| app.update(cx, |app, cx| {
            app.persistence = crate::persistence::Persistence::new(root.join("inbox-state.json"));
            let patch = "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n";
            let mut request = review::ai::Review::capture(Target { workspace:root.clone(), path:"a.rs".into(), source:"unstaged".into() }, patch).unwrap();
            request.session = 1;
            request.session_created_at = app.session(1).unwrap().created_at;
            let text = serde_json::json!({"version":1,"review_id":request.key,"fingerprint":request.fingerprint,"findings":[
                {"path":"a.rs","side":"new","start_line":1,"end_line":1,"priority":"P1","title":"Check input","body":"Verify empty input"}
            ]}).to_string();
            let key = request.key.clone();
            app.store.reviews.ai.push(request);
            app.store.reviews.accept_ai(&key, Some("turn-reply".into()), Ok(&text));
            let sender = running(app, 1);
            app.open_review_inbox(window, cx);
            (key, sender)
        }));
        draw(cx);
        let remove = SharedString::from(format!("ai-review-remove-{key}"));
        click(cx, remove.clone());
        cx.update(|_, cx| assert_eq!(app.read(cx).store.reviews.ai.len(), 1));
        sender
            .send(Event::Finished {
                error: None,
                cancelled: false,
            })
            .unwrap();
        cx.update(|window, cx| app.update(cx, |app, cx| app.poll_streams(window, cx)));
        draw(cx);
        click(cx, remove);
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert!(app.store.reviews.ai.is_empty());
            assert_eq!(app.store.reviews.comments.len(), 1);
            assert_eq!(app.store.reviews.comments[0].status, Status::NeedsReview);
        });
        // A saved AI note retains navigation even after its patch record is removed.
        cx.update(|window, cx| app.update(cx, |app, cx| app.switch(1, Some(2), window, cx)));
        draw(cx);
        click(cx, ("saved-review-source", 1_u64));
        cx.update(|_, cx| {
            app.update(cx, |app, _| {
                assert_eq!(app.selected_session, Some(1));
                app.persistence.flush();
                app.writable = false;
            })
        });
    }
}
