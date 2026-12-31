use super::*;
use crate::{
    branching,
    commands::{RequestIntent, TurnInput},
};

impl ConduitApp {
    pub(in crate::app) fn branch_from_message(
        &mut self,
        source: u64,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let point = self.check_native_branch(source).and_then(|_| {
            self.session(source)
                .ok_or_else(|| label("workflow.missing").to_owned())
                .and_then(|session| branching::point_for_reply(session, index).cloned())
        });
        let point = match point {
            Ok(point) => point,
            Err(error) => {
                self.notify_branch_error(source, error, cx);
                return;
            }
        };
        if let Some((workspace, id)) = self.pending_native_fork(source, &point.request) {
            self.switch(workspace, Some(id), window, cx);
            return;
        }
        let preview = point_label(self.session(source).unwrap(), point.through);
        let host = cx.weak_entity();
        let confirmed = std::rc::Rc::new(std::cell::Cell::new(false));
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let host = host.clone();
            let point = point.clone();
            let confirmed = confirmed.clone();
            dialog
                .confirm()
                .title(label("branching.confirm_title"))
                .description(
                    v_flex()
                        .gap_2()
                        .child(preview.clone())
                        .child(label("branching.confirm_hint")),
                )
                .ok_text(label("branching.create"))
                .cancel_text(label("git_branches.cancel"))
                .on_ok(move |_, window, cx| {
                    if confirmed.replace(true) {
                        return true;
                    }
                    let _ = host.update(cx, |this, cx| {
                        // A recorded boundary may be replaced while confirmation is open.
                        let unchanged = this.session(source).is_some_and(|session| {
                            branching::point_for_reply(session, index).is_ok_and(|current| {
                                current.through == point.through
                                    && current.request == point.request
                                    && current.fingerprint == point.fingerprint
                                    && current.last_key == point.last_key
                            })
                        });
                        let result = if unchanged {
                            this.create_native_fork(source, point.through, window, cx)
                        } else {
                            Err(label("branching.changed").to_owned())
                        };
                        if let Err(error) = result {
                            this.notify_branch_error(source, error, cx);
                        }
                    });
                    true
                })
        });
    }

    fn notify_branch_error(&mut self, id: u64, error: String, cx: &mut Context<Self>) {
        let mut notice = Notice::new(
            NoticeSource::Session,
            NoticeLevel::Error,
            label("branching.failed"),
            error,
        );
        if let Some(target) = self.session_notice_target(id) {
            notice = notice.target(target);
        }
        self.notify_user(notice, cx);
    }

    pub(in crate::app) fn branch_status(
        &self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.session(id)
            .filter(|session| branching::pending(session))?;
        let busy = self.session_busy(id);
        Some(
            h_flex()
                .debug_selector(|| "branch-status".into())
                .w_full()
                .min_w_0()
                .gap_2()
                .flex_wrap()
                .child(
                    div()
                        .flex_1()
                        .text_size(ui_text_size(12.))
                        .child(label(if busy {
                            "branching.creating"
                        } else {
                            "branching.pending"
                        })),
                )
                .when(busy, |row| row.child(Spinner::new().small()))
                .when(!busy, |row| {
                    row.child(
                        Button::new("branch-retry")
                            .debug_selector(|| "branch-retry".into())
                            .small()
                            .label(label("branching.retry"))
                            .disabled(
                                !self.writable || self.closing || self.composer_save_pending(),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Err(error) = this.retry_native_fork(id, cx) {
                                    this.notify_branch_error(id, error, cx);
                                }
                            })),
                    )
                })
                .into_any_element(),
        )
    }

    pub(in crate::app) fn session_fork_pending(&self, id: u64) -> bool {
        self.session(id).is_some_and(branching::pending)
            || self
                .session_control
                .runs
                .get(&id)
                .is_some_and(|run| matches!(run.intent, RequestIntent::Fork(_)))
    }

    fn check_native_branch(&self, source: u64) -> Result<(), String> {
        if source >= crate::app::REMOTE_MIRROR_BASE
            || !self.writable
            || self.closing
            || self.composer_save_pending()
            || !self.store.cli.enabled(Provider::Codex)
        {
            return Err(label("workflow.unavailable").into());
        }
        if self.session_busy(source) {
            return Err(label("branching.wait").into());
        }
        Ok(())
    }

    fn pending_native_fork(
        &self,
        source: u64,
        request: &branching::ForkRequest,
    ) -> Option<(usize, u64)> {
        self.store
            .workspaces
            .iter()
            .enumerate()
            .find_map(|(workspace, record)| {
                record.sessions.iter().find(|candidate| {
                candidate.branching.origin.as_ref().is_some_and(|origin| origin.session == source)
                    && self.session_control.runs.get(&candidate.id).is_some_and(|run| {
                        matches!(&run.intent, RequestIntent::Fork(pending) if pending == request)
                    })
            }).map(|session| (workspace, session.id))
            })
    }

    pub(in crate::app) fn create_native_fork(
        &mut self,
        source: u64,
        through: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<u64, String> {
        self.check_native_branch(source)?;
        let index = self
            .store
            .workspaces
            .iter()
            .position(|w| w.sessions.iter().any(|s| s.id == source))
            .ok_or_else(|| label("workflow.missing").to_owned())?;
        let session = self
            .session(source)
            .ok_or_else(|| label("workflow.missing").to_owned())?;
        let id = self.next_id;
        let fork = branching::prepare(session, through, id, unix_now())?;
        let request = branching::request(&fork)?;
        // A second click while the same fork is running opens its progress.
        if let Some((workspace, existing)) = self.pending_native_fork(source, &request) {
            self.switch(workspace, Some(existing), window, cx);
            return Ok(existing);
        }
        self.next_id = id
            .checked_add(1)
            .ok_or_else(|| label("workflow.limit").to_owned())?;
        self.store.workspaces[index].sessions.insert(0, fork);
        if let Err(error) = self.start_turn(
            index,
            Some(id),
            Provider::Codex,
            TurnInput {
                images: Vec::new(),
                text: label("branching.creating").into(),
                intent: RequestIntent::Fork(request),
            },
            true,
            cx,
        ) {
            self.store.workspaces[index]
                .sessions
                .retain(|session| session.id != id);
            return Err(error);
        }
        self.switch(index, Some(id), window, cx);
        self.sidebar
            .invalidate_workspace(&self.store.workspaces[index].path);
        cx.notify();
        Ok(id)
    }

    pub(in crate::app) fn retry_native_fork(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let session = self
            .session(id)
            .ok_or_else(|| label("workflow.missing").to_owned())?;
        let request = branching::request(session)?;
        let index = self
            .store
            .workspaces
            .iter()
            .position(|w| w.sessions.iter().any(|s| s.id == id))
            .ok_or_else(|| label("workflow.missing").to_owned())?;
        self.start_turn(
            index,
            Some(id),
            Provider::Codex,
            TurnInput {
                images: Vec::new(),
                text: label("branching.creating").into(),
                intent: RequestIntent::Fork(request),
            },
            true,
            cx,
        )?;
        cx.notify();
        Ok(())
    }
}

fn point_label(source: &SessionRecord, through: usize) -> String {
    let text = source.messages[..through]
        .iter()
        .rev()
        .take_while(|message| message.kind != ItemKind::User)
        .find(|message| message.kind == ItemKind::Assistant && !message.text.trim().is_empty())
        .map_or("", |message| message.text.as_str());
    let mut chars = text
        .split_whitespace()
        .flat_map(|word| word.chars().chain(std::iter::once(' ')));
    let preview: String = chars.by_ref().take(80).collect();
    let preview = format!(
        "{}{}",
        preview.trim_end(),
        if chars.next().is_some() { "…" } else { "" }
    );
    conduit::i18n::format(
        "branching.point",
        &[("count", through.to_string()), ("preview", preview)],
    )
}

impl WorkflowPanel {
    pub(super) fn native_branch_controls(
        &self,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(host) = self.host.upgrade() else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let source = self.source_session.and_then(|id| {
            app.store
                .workspaces
                .iter()
                .find(|w| w.path == self.workspace)?
                .sessions
                .iter()
                .find(|s| s.id == id)
        });
        let Some(source) = source else {
            return div().into_any_element();
        };
        let id = source.id;
        if branching::pending(source) {
            let busy = app.session_busy(id);
            return v_flex()
                .gap_2()
                .child(label(if busy {
                    "branching.creating"
                } else {
                    "branching.pending"
                }))
                .when(!busy, |panel| {
                    panel.child(
                        Button::new("native-fork-retry")
                            .small()
                            .label(label("branching.retry"))
                            .disabled(!writable || app.session_busy(id))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let result = this.host().and_then(|host| {
                                    host.update(cx, |app, cx| app.retry_native_fork(id, cx))
                                });
                                this.result(result, cx);
                            })),
                    )
                })
                .into_any_element();
        }
        let through = self.through.read(cx).value().parse::<usize>().unwrap_or(0);
        let availability = if app.session_busy(id) {
            Err(label("branching.wait").to_owned())
        } else {
            branching::point_at(source, through).map(|_| ())
        };
        let points: Vec<_> = source
            .branching
            .points
            .iter()
            .rev()
            .filter(|point| branching::point_at(source, point.through).is_ok())
            .map(|point| (point.through, point_label(source, point.through)))
            .collect();
        let selected = points
            .iter()
            .find(|(count, _)| *count == through)
            .map(|(_, label)| label.clone());
        let owner = cx.weak_entity();
        let mut panel = v_flex().gap_2().child(label("branching.hint")).child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    ChoicePicker::new("native-fork-points")
                        .small()
                        .ghost()
                        .label(label("branching.points"))
                        .disabled(points.is_empty())
                        .choices(move |mut menu, _, _| {
                            for (count, preview) in &points {
                                let count = *count;
                                let owner = owner.clone();
                                menu = menu.item(
                                    ChoiceItem::new(preview.clone())
                                        .value(count.to_string())
                                        .checked(count == through)
                                        .on_select(move |window, cx| {
                                            let _ = owner.update(cx, |this, cx| {
                                                this.through.update(cx, |input, cx| {
                                                    input.set_value(count.to_string(), window, cx)
                                                });
                                                cx.notify();
                                            });
                                        }),
                                );
                            }
                            menu
                        }),
                )
                .child(
                    Button::new("native-fork-create")
                        .small()
                        .label(label("branching.create"))
                        .disabled(!writable || availability.is_err())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let result = this.host().and_then(|host| {
                                host.update(cx, |app, cx| {
                                    app.create_native_fork(id, through, window, cx)
                                })
                            });
                            this.result(result, cx);
                        })),
                ),
        );
        if let Some(selected) = selected {
            panel = panel.child(div().text_size(ui_text_size(12.)).child(selected));
        }
        if let Err(reason) = availability {
            panel = panel.child(div().text_size(ui_text_size(11.)).child(reason));
        }
        panel.into_any_element()
    }
}
