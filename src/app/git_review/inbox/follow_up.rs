use super::*;
use crate::review::{ai::Review, follow_up::FollowUp};

impl ReviewInbox {
    fn finish_draft(
        &mut self,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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

    fn cross_review(
        &mut self,
        key: &str,
        provider: Provider,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let result = host.update(cx, |app, cx| {
            app.prepare_cross_review(&self.workspace, key, provider, window, cx)
        });
        self.finish_draft(result, window, cx);
    }

    fn repair(
        &mut self,
        id: u64,
        session: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let result = host.update(cx, |app, cx| {
            app.prepare_repair(&self.workspace, id, session, window, cx)
        });
        self.finish_draft(result, window, cx);
    }

    fn repaired(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        self.error = host
            .update(cx, |app, cx| app.report_repair(&self.workspace, id, cx))
            .err();
        cx.notify();
    }

    pub(super) fn report_follow_up(&self, report: &Review, cx: &Context<Self>) -> AnyElement {
        let Some(host) = self.host.upgrade() else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let owner = cx.weak_entity();
        let key = report.key.clone();
        let engines: Vec<_> = Provider::ALL
            .into_iter()
            .filter(|p| {
                app.store.cli.enabled(*p)
                    && report.reviewer.as_ref().is_some_and(|r| r.provider != *p)
            })
            .collect();
        let disabled = !app.writable
            || app.closing
            || !report.state.complete()
            || report.brief.is_none()
            || report.evidence.is_none()
            || engines.is_empty()
            || matches!(report.follow_up, Some(FollowUp::Verify(_)));
        v_flex()
            .gap_1()
            .children(report.reviewer.as_ref().map(|r| {
                div()
                    .text_size(ui_text_size(11.))
                    .child(conduit::i18n::format(
                        "review.reviewer_config",
                        &[("reviewer", r.label())],
                    ))
            }))
            .children(report.follow_up.as_ref().map(|follow_up| {
                let text = match follow_up {
                    FollowUp::CrossCheck(parent) => conduit::i18n::format(
                        "review.cross_source",
                        &[
                            ("session", parent.session.to_string()),
                            ("reviewer", parent.reviewer.label()),
                        ],
                    ),
                    FollowUp::Verify(findings) => conduit::i18n::format(
                        "review.verify_subjects",
                        &[(
                            "ids",
                            findings
                                .iter()
                                .map(|f| format!("#{}", f.id))
                                .collect::<Vec<_>>()
                                .join(", "),
                        )],
                    ),
                };
                div().text_size(ui_text_size(11.)).child(text)
            }))
            .children(report.follow_up.as_ref().and_then(|follow_up| {
                let FollowUp::CrossCheck(parent) = follow_up else {
                    return None;
                };
                let session = parent.session;
                let created_at = parent.created_at;
                Some(
                    Button::new(SharedString::from(format!("review-cross-source-{key}")))
                        .small()
                        .ghost()
                        .label(label("review.cross_open"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_source(session, created_at, window, cx)
                        })),
                )
            }))
            .child(
                Button::new(SharedString::from(format!("review-cross-{key}")))
                    .small()
                    .ghost()
                    .label(label("review.cross_prepare"))
                    .tooltip(label("review.cross_hint"))
                    .disabled(disabled)
                    .dropdown_menu(move |mut menu, _, _| {
                        for provider in &engines {
                            let provider = *provider;
                            let owner = owner.clone();
                            let key = key.clone();
                            menu = menu.item(PopupMenuItem::new(provider.label()).on_click(
                                move |_, window, cx| {
                                    let _ = owner.update(cx, |this, cx| {
                                        this.cross_review(&key, provider, window, cx)
                                    });
                                },
                            ));
                        }
                        menu
                    }),
            )
            .into_any_element()
    }

    pub(super) fn finding_follow_up(&self, note: &Comment, cx: &Context<Self>) -> AnyElement {
        let Some(host) = self.host.upgrade() else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let writable = app.writable
            && !app.closing
            && !matches!(note.status, Status::Resolved | Status::Dismissed);
        let sessions: Vec<_> = app
            .store
            .workspaces
            .iter()
            .find(|w| w.path == self.workspace)
            .map(|w| {
                w.sessions
                    .iter()
                    .filter(|s| !s.archived && s.permission != PermissionLevel::ReadOnly)
                    .map(|s| (s.id, s.created_at, s.title.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let owner = cx.weak_entity();
        let id = note.id;
        let mut body = v_flex().gap_1();
        if let Some(origin) = &note.ai {
            if let Some(reviewer) = &origin.reviewer {
                body = body.child(
                    div()
                        .text_size(ui_text_size(11.))
                        .child(conduit::i18n::format(
                            "review.reviewer_config",
                            &[("reviewer", reviewer.label())],
                        )),
                );
            }
            if let Some(parent) = &origin.parent {
                body = body.child(
                    div()
                        .text_size(ui_text_size(11.))
                        .child(conduit::i18n::format(
                            "review.cross_source",
                            &[
                                ("session", parent.session.to_string()),
                                ("reviewer", parent.reviewer.label()),
                            ],
                        )),
                );
            }
        }
        if let Some(repair) = &note.repair {
            body = body.child(
                div()
                    .text_size(ui_text_size(11.))
                    .child(conduit::i18n::format(
                        if repair.reported_at.is_some() {
                            "review.repair_reported"
                        } else {
                            "review.repair_prepared"
                        },
                        &[
                            ("session", repair.session.to_string()),
                            ("revision", repair.revision.to_string()),
                        ],
                    )),
            );
            let session = repair.session;
            let created_at = repair.session_created_at;
            body = body.child(
                Button::new(("review-repair-source", id))
                    .small()
                    .ghost()
                    .label(label("review.repair_open"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_source(session, created_at, window, cx)
                    })),
            );
        }
        for record in note.verifications.iter().rev().take(3) {
            let evidence_status = app.review_evidence_label(
                Some(&record.evidence),
                app.store.reviews.ai.iter().find(|r| r.key == record.review),
                None,
            );
            let status = if note.verification_current(record) {
                "review.verify_opinion"
            } else {
                "review.verify_old_repair"
            };
            let session = record.session;
            let created_at = record.session_created_at;
            body = body
                .child(
                    div()
                        .text_size(ui_text_size(11.))
                        .child(conduit::i18n::format(
                            status,
                            &[
                                ("verdict", record.verdict.label().to_owned()),
                                ("reason", record.rationale.clone()),
                                ("revision", record.repair.revision.to_string()),
                                (
                                    "time",
                                    chrono::DateTime::from_timestamp(record.recorded_at as i64, 0)
                                        .map(|time| {
                                            time.format("%Y-%m-%d %H:%M:%S UTC").to_string()
                                        })
                                        .unwrap_or_default(),
                                ),
                                (
                                    "reviewer",
                                    record
                                        .reviewer
                                        .as_ref()
                                        .map_or_else(|| "?".into(), |r| r.label()),
                                ),
                            ],
                        )),
                )
                .child(div().text_size(ui_text_size(11.)).child(evidence_status))
                .child(self.command_evidence(
                    &format!("verification-{id}-{}", record.review),
                    Some(record.evidence.as_ref()),
                    cx,
                ))
                .child(
                    Button::new(SharedString::from(format!(
                        "review-verification-source-{id}-{}",
                        record.review
                    )))
                    .small()
                    .ghost()
                    .label(label("review.verify_open"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_source(session, created_at, window, cx)
                    })),
                );
        }
        body.child(
            h_flex()
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new(("review-repair", id))
                        .small()
                        .ghost()
                        .label(label("review.repair_prepare"))
                        .disabled(!writable)
                        .dropdown_menu(move |mut menu, _, _| {
                            let fresh = owner.clone();
                            menu = menu.item(
                                PopupMenuItem::new(label("review.new_session")).on_click(
                                    move |_, window, cx| {
                                        let _ = fresh.update(cx, |this, cx| {
                                            this.repair(id, None, window, cx)
                                        });
                                    },
                                ),
                            );
                            for (session, created_at, title) in &sessions {
                                let session = *session;
                                let created_at = *created_at;
                                let owner = owner.clone();
                                menu = menu.item(
                                    PopupMenuItem::new(format!("{title} · #{session}")).on_click(
                                        move |_, window, cx| {
                                            let _ = owner.update(cx, |this, cx| {
                                                let valid =
                                                    this.host.upgrade().is_some_and(|host| {
                                                        host.read(cx)
                                                            .store
                                                            .workspaces
                                                            .iter()
                                                            .find(|w| w.path == this.workspace)
                                                            .is_some_and(|w| {
                                                                w.sessions.iter().any(|s| {
                                                                    s.id == session
                                                                        && s.created_at
                                                                            == created_at
                                                                        && !s.archived
                                                                })
                                                            })
                                                    });
                                                if valid {
                                                    this.repair(id, Some(session), window, cx);
                                                } else {
                                                    this.error =
                                                        Some(label("review.target_missing").into());
                                                    cx.notify();
                                                }
                                            });
                                        },
                                    ),
                                );
                            }
                            menu
                        }),
                )
                .child(
                    Button::new(("review-repaired", id))
                        .small()
                        .ghost()
                        .label(label("review.repair_mark"))
                        .tooltip(label("review.verify_hint"))
                        .disabled(!writable || note.repair.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| this.repaired(id, cx))),
                ),
        )
        .into_any_element()
    }
}
