use super::*;
use crate::design::media::{self, Job, Outcome, Stage};
use std::time::Duration;

fn status(stage: Stage) -> &'static str {
    label(match stage {
        Stage::Approval => "media.approval",
        Stage::Submitting => "media.submitting",
        Stage::Polling => "media.polling",
        Stage::Ready => "media.ready",
        Stage::Published => "media.published",
        Stage::Rejected => "media.rejected",
        Stage::Failed => "media.failed",
        Stage::Uncertain => "media.uncertain",
        Stage::Paused => "media.paused",
    })
}

pub(super) struct MediaRequest {
    pub session: u64,
    pub turn: String,
    pub kind: Kind,
    pub prompt: String,
}

impl ConduitApp {
    pub(in crate::app::design_mode) fn media_summary(
        &self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let job = self
            .store
            .media
            .jobs
            .iter()
            .rev()
            .filter(|j| j.session == id)
            .max_by_key(|j| (j.stage == Stage::Approval, j.id))?;
        let title = format!("{} #{} · {}", job.kind.label(), job.id, status(job.stage));
        Some(
            Button::new("design-media-summary")
                .small()
                .ghost()
                .label(title)
                .tooltip(label("media.tasks"))
                .on_click(
                    cx.listener(move |app, _, window, cx| app.open_design_media(id, window, cx)),
                )
                .into_any_element(),
        )
    }

    pub(super) fn media_jobs(
        &self,
        id: u64,
        view: Entity<Self>,
        prompt: Entity<TextareaState>,
    ) -> AnyElement {
        let mut body = v_flex()
            .gap_2()
            .child(div().text_sm().child(label("media.tasks")));
        let mut row = h_flex().gap_2().flex_wrap();
        let mut any = false;
        for (i, kind) in Kind::ALL.into_iter().enumerate() {
            if !self.store.media.policy(id).allows(kind) || self.store.media.route(kind).is_none() {
                continue;
            }
            any = true;
            let view = view.clone();
            let prompt = prompt.clone();
            row = row.child(
                Button::new(("media-request", i))
                    .small()
                    .label(kind.label())
                    .disabled(!self.media_writable())
                    .on_click(move |_, window, cx| {
                        view.update(cx, |app, cx| {
                            let text = prompt.read(cx).value().to_string();
                            if app.selected_session == Some(id)
                                && app
                                    .request_media(
                                        MediaRequest {
                                            session: id,
                                            turn: String::new(),
                                            kind,
                                            prompt: text,
                                        },
                                        window,
                                        cx,
                                        |_, _| {},
                                    )
                                    .is_none()
                            {
                                app.design_ui.media.error = Some(label("media.unavailable").into());
                                cx.notify();
                            }
                        })
                    }),
            );
        }
        if any {
            body = body.child(Textarea::new(&prompt).h(px(74.))).child(row);
        }
        for job in self
            .store
            .media
            .jobs
            .iter()
            .rev()
            .filter(|j| j.session == id)
        {
            let jid = job.id;
            let route = self
                .store
                .media
                .route(job.kind)
                .filter(|r| r.revision == job.route_revision);
            let mut item = v_flex()
                .gap_1()
                .border_t_1()
                .border_color(rgb(palette().border))
                .pt_2()
                .child(div().text_sm().child(format!(
                    "#{} · {} · {}",
                    jid,
                    job.kind.label(),
                    status(job.stage)
                )))
                .child(div().text_xs().child(format!(
                    "{} · {} · {}",
                    job.service,
                    job.model,
                    if job.kind == Kind::Video {
                        "1280:720 · 5s"
                    } else {
                        "× 1"
                    }
                )))
                .child(div().text_sm().child(job.prompt.clone()));
            if let Some(code) = job.http_status {
                item = item.child(div().text_xs().child(format!("HTTP {code}")));
            }
            if let Some(name) = job.filename() {
                item = item.child(div().text_xs().child(name));
            }
            let mut actions = h_flex().gap_2().flex_wrap();
            if job.stage == Stage::Polling {
                let host = view.clone();
                let waiting = self
                    .design_ui
                    .media
                    .pending_poll
                    .as_ref()
                    .is_some_and(|(id, _)| *id == jid);
                actions = actions.child(
                    Button::new(("media-pause", jid))
                        .small()
                        .label(label("media.pause"))
                        .disabled(!waiting || !self.writable || self.closing)
                        .on_click(move |_, window, cx| {
                            host.update(cx, |app, cx| app.pause_media(jid, window, cx))
                        }),
                );
            }
            if job.stage == Stage::Approval {
                let host = view.clone();
                item = item.child(div().text_xs().child(
                    route.map_or_else(|| label("media.changed").into(), |r| r.base.clone()),
                ));
                actions = actions.child(
                    Button::new(("media-reject", jid))
                        .small()
                        .label(label("media.reject"))
                        .disabled(!self.media_writable())
                        .on_click(move |_, window, cx| {
                            host.update(cx, |app, cx| app.reject_media(jid, window, cx))
                        }),
                );
            }
            if let Some(key) = match job.stage {
                Stage::Approval => Some("media.approve"),
                Stage::Paused => Some("media.resume"),
                Stage::Ready => Some("media.apply"),
                _ => None,
            } {
                let host = view.clone();
                let expected = job.stage;
                let allowed =
                    self.media_action_allowed(job) && (expected == Stage::Ready || route.is_some());
                actions = actions.child(
                    Button::new(("media-action", jid))
                        .small()
                        .primary()
                        .label(label(key))
                        .disabled(!allowed)
                        .on_click(move |_, window, cx| {
                            host.update(cx, |app, cx| app.start_media(jid, expected, window, cx))
                        }),
                );
            }
            if let Some(path) = job.filename().and_then(|file| {
                self.media_root(job)?
                    .parent()
                    .map(|root| root.join("media").join(file))
            }) {
                actions = actions.child(
                    Button::new(("media-open", jid))
                        .small()
                        .label(label("media.open"))
                        .on_click(move |_, _, cx| cx.reveal_path(&path)),
                );
            }
            body = body.child(item.child(actions));
        }
        body.into_any_element()
    }

    pub(super) fn request_media(
        &mut self,
        request: MediaRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
        saved: impl FnOnce(&Self, u64) + 'static,
    ) -> Option<u64> {
        if !self.media_writable()
            || self.design_save_pending()
            || self.session(request.session)?.archived
        {
            return None;
        }
        let project = self.store.design.conversation_owner(request.session)?;
        let before = self.store.media.clone();
        let id = self.store.media.request(
            project,
            Store::path().parent()?,
            request.session,
            &request.turn,
            request.kind,
            &request.prompt,
        )?;
        if before.job(id).is_none() {
            self.save_media(before, window, cx, move |app, _, _, ok| {
                if ok {
                    saved(app, id);
                }
            });
        } else {
            saved(self, id);
        }
        Some(id)
    }

    fn media_root(&self, job: &Job) -> Option<PathBuf> {
        let project = self.store.design.conversation_owner(job.session)?;
        if project.id != job.project {
            return None;
        }
        project.working_directory(Store::path().parent()?).ok()
    }
    fn media_action_allowed(&self, job: &Job) -> bool {
        self.media_writable()
            && self.design_ui.media.active.is_none()
            && !self.design_ui.busy
            && !self.design_save_pending()
            && self.selected_session == Some(job.session)
            && self.session(job.session).is_some_and(|s| !s.archived)
            && self.store.media.policy(job.session).allows(job.kind)
            && self
                .store
                .design
                .conversation_owner(job.session)
                .is_some_and(|p| job.matches_board(p, Store::path().parent().unwrap()))
    }
    fn reject_media(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.media_writable() {
            return;
        }
        let before = self.store.media.clone();
        let Some(job) = self.store.media.jobs.iter_mut().find(|j| {
            j.id == id && j.stage == Stage::Approval && self.selected_session == Some(j.session)
        }) else {
            return;
        };
        job.stage = Stage::Rejected;
        self.save_media(before, window, cx, |_, _, _, _| {});
    }

    fn start_media(
        &mut self,
        id: u64,
        expected: Stage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(job) = self
            .store
            .media
            .job(id)
            .filter(|j| j.stage == expected && self.media_action_allowed(j))
            .cloned()
        else {
            return;
        };
        let Some(working) = self.media_root(&job) else {
            return;
        };
        if expected == Stage::Ready {
            self.design_ui.media.active = Some(id);
            self.design_ui.media.error = None;
            let worker = cx
                .background_executor()
                .spawn(async move { media::publish(&working, &job) });
            cx.spawn_in(window, async move |this, cx| {
                let result = worker.await;
                let _ = this.update_in(cx, |app, _, cx| {
                    app.design_ui.media.active = None;
                    if result.is_some() {
                        if let Some(j) = app.store.media.jobs.iter_mut().find(|j| j.id == id) {
                            j.stage = Stage::Published;
                        }
                        app.persist();
                    } else {
                        app.design_ui.media.error = Some(label("media.apply_error").into());
                    }
                    cx.notify();
                });
            })
            .detach();
            cx.notify();
            return;
        }
        if !matches!(expected, Stage::Approval | Stage::Paused)
            || self
                .store
                .media
                .route(job.kind)
                .is_none_or(|r| r.revision != job.route_revision)
        {
            return;
        }
        let before = self.store.media.clone();
        let job = self
            .store
            .media
            .jobs
            .iter_mut()
            .find(|j| j.id == id)
            .unwrap();
        job.stage = if expected == Stage::Approval {
            Stage::Submitting
        } else {
            Stage::Polling
        };
        job.http_status = None;
        self.design_ui.media.active = Some(id);
        self.save_media(before, window, cx, move |app, window, cx, ok| {
            if ok {
                app.media_step(id, 0, window, cx);
            } else {
                app.design_ui.media.active = None;
            }
        });
    }

    fn media_step(&mut self, id: u64, poll: u32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(job) = self.store.media.job(id).cloned() else {
            self.design_ui.media.active = None;
            return;
        };
        let route = self.store.media.route(job.kind).cloned();
        let working = self.media_root(&job);
        if !self.writable
            || self.closing
            || !self.store.media.policy(job.session).allows(job.kind)
            || route
                .as_ref()
                .is_none_or(|r| r.revision != job.route_revision)
            || working.is_none()
        {
            self.finish_media(id, Outcome::Unknown(None), poll, window, cx);
            return;
        }
        let worker = cx
            .background_executor()
            .spawn(async move { media::execute(&route.unwrap(), &job, &working.unwrap()) });
        cx.spawn_in(window, async move |this, cx| {
            let result = worker.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.finish_media(id, result, poll, window, cx)
            });
        })
        .detach();
    }
    fn finish_media(
        &mut self,
        id: u64,
        result: Outcome,
        poll: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.design_ui.media.active != Some(id) {
            return;
        }
        let before = self.store.media.clone();
        let Some(job) = self.store.media.jobs.iter_mut().find(|j| j.id == id) else {
            self.design_ui.media.active = None;
            return;
        };
        let save_id = matches!(result, Outcome::Submitted(_));
        job.stage = match result {
            Outcome::Submitted(external) => {
                job.external_id = Some(external);
                Stage::Polling
            }
            Outcome::Pending if poll < 90 => Stage::Polling,
            Outcome::Pending => Stage::Paused,
            Outcome::Ready(asset) => {
                job.asset = Some(asset);
                Stage::Ready
            }
            Outcome::Failed(code) => {
                job.http_status = code;
                if code.is_some() && job.external_id.is_some() {
                    Stage::Paused
                } else {
                    Stage::Failed
                }
            }
            Outcome::Unknown(code) => {
                job.http_status = code;
                if job.external_id.is_some() {
                    Stage::Paused
                } else {
                    Stage::Uncertain
                }
            }
        };
        if job.stage != Stage::Polling {
            self.design_ui.media.active = None;
            self.persist();
            cx.notify();
            return;
        }
        if save_id {
            self.save_media(before, window, cx, move |app, window, cx, ok| {
                if ok {
                    app.schedule_media(id, poll, window, cx);
                } else {
                    app.design_ui.media.active = None;
                    if let Some(job) = app.store.media.jobs.iter_mut().find(|j| j.id == id) {
                        job.stage = Stage::Uncertain;
                    }
                    app.persist();
                }
            });
        } else {
            self.schedule_media(id, poll, window, cx);
        }
    }
    fn pause_media(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if !self.writable
            || self.closing
            || self.design_ui.media.active != Some(id)
            || self
                .design_ui
                .media
                .pending_poll
                .as_ref()
                .is_none_or(|(job, _)| *job != id)
        {
            return;
        }
        self.design_ui.media.pending_poll = None;
        self.finish_media(id, Outcome::Pending, 90, window, cx);
    }
    fn schedule_media(&mut self, id: u64, poll: u32, window: &mut Window, cx: &mut Context<Self>) {
        // A pause followed by immediate resume must not wake an older timer.
        let ticket = std::sync::Arc::new(());
        self.design_ui.media.pending_poll = Some((id, ticket.clone()));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(5 + u64::from(poll.min(15))))
                .await;
            let _ = this.update_in(cx, |app, window, cx| {
                if app.design_ui.media.active == Some(id)
                    && app
                        .design_ui
                        .media
                        .pending_poll
                        .as_ref()
                        .is_some_and(|(_, current)| std::sync::Arc::ptr_eq(current, &ticket))
                {
                    app.design_ui.media.pending_poll = None;
                    cx.notify();
                    app.media_step(id, poll + 1, window, cx);
                }
            });
        })
        .detach();
    }
}
