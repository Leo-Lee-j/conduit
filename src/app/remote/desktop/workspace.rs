//! Workspace-scoped session creation and archived history, independent of local navigation.
use super::*;
use crate::remote::client::commands::{Command, Progress};
use gpui_kit::WeakEntity;

struct Snapshot {
    system: Value,
    sessions: Vec<Value>,
    started: Instant,
}

pub(super) struct WorkspaceView {
    owner: WeakEntity<ConduitApp>,
    saved: SavedHost,
    workspace: String,
    system: Value,
    sessions: Vec<Value>,
    archived: bool,
    engine: Option<String>,
    fresh: Option<Instant>,
    error: Option<String>,
    notice: Option<String>,
    busy: bool,
    detached: bool,
    open: bool,
    last_render: Instant,
    last_fetch: Instant,
    last_command_poll: Instant,
    generation: u64,
    pending: Option<(Command, Progress)>,
    command_busy: bool,
    visible: usize,
    _request: Task<()>,
    _command: Task<()>,
    _timer: Task<()>,
}

impl WorkspaceView {
    pub(super) fn new(
        owner: WeakEntity<ConduitApp>,
        saved: SavedHost,
        workspace: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            owner,
            saved,
            workspace,
            system: Value::Null,
            sessions: vec![],
            archived: false,
            engine: None,
            fresh: None,
            error: None,
            notice: None,
            busy: false,
            detached: false,
            open: true,
            last_render: Instant::now(),
            last_fetch: Instant::now(),
            last_command_poll: Instant::now(),
            generation: 0,
            pending: None,
            command_busy: false,
            visible: 100,
            _request: Task::ready(()),
            _command: Task::ready(()),
            _timer: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    if this
                        .update(cx, |view: &mut Self, cx| {
                            view.tick(cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }),
        };
        view.fetch(cx);
        view
    }

    pub(super) fn matches_hosts(&self, hosts: &[SavedHost]) -> bool {
        hosts.iter().any(|host| {
            host.profile == self.saved.profile && host.protected_token == self.saved.protected_token
        })
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() && self.last_command_poll.elapsed() >= Duration::from_secs(3) {
            self.last_command_poll = Instant::now();
            self.check_command(false, cx);
        }
        if !self.open {
            return;
        }
        // Allow a still-open minimized dialog to resume when it paints again.
        // This threshold must exceed the normal three-second refresh interval.
        if self.last_render.elapsed() >= Duration::from_secs(10) && !self.busy {
            if self.fresh.is_some() {
                self.suspend(cx);
                self.open = true;
            }
            return;
        }
        if self.last_fetch.elapsed() >= Duration::from_secs(3) {
            self.fetch(cx);
        }
    }

    pub(super) fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.detached = true;
        self.suspend(cx);
        self._timer = Task::ready(());
        self._command = Task::ready(());
        self.error = Some(text("disconnected"));
    }

    pub(super) fn suspend(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.fresh = None;
        self.generation = self.generation.wrapping_add(1);
        self._request = Task::ready(());
        self.busy = false;
        cx.notify();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.last_render = Instant::now();
        self.fetch(cx);
    }

    fn select_archive(&mut self, archived: bool, cx: &mut Context<Self>) {
        if self.archived == archived {
            return;
        }
        self.archived = archived;
        self.visible = 100;
        self.sessions.clear();
        self.fresh = None;
        self.generation = self.generation.wrapping_add(1);
        self.fetch(cx);
        cx.notify();
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.detached || !self.open {
            return;
        }
        self.busy = true;
        self.last_fetch = Instant::now();
        let (saved, workspace, archived, generation) = (
            self.saved.clone(),
            self.workspace.clone(),
            self.archived,
            self.generation,
        );
        self._request = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    (|| -> Result<Snapshot, String> {
                        let started = Instant::now();
                        let client = saved.client().map_err(|e| e.to_string())?;
                        let token = saved.token()?;
                        let system = client
                            .get_json("/system", &token)
                            .map_err(|e| e.to_string())?;
                        if system["api_version"] != "v1" || system["host_epoch"].as_str().is_none()
                        {
                            return Err(text("invalid_response"));
                        }
                        let sessions = client
                            .sessions(&workspace, archived, &token)
                            .map_err(|e| e.to_string())?;
                        let latest = client
                            .get_json("/system", &token)
                            .map_err(|e| e.to_string())?;
                        if latest["host_epoch"] != system["host_epoch"] {
                            return Err(text("stale"));
                        }
                        Ok(Snapshot {
                            system: latest,
                            sessions,
                            started,
                        })
                    })()
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                if !view.apply_snapshot(generation, result) {
                    view.fetch(cx);
                    return;
                }
                cx.notify();
            });
        });
    }

    fn apply_snapshot(&mut self, generation: u64, result: Result<Snapshot, String>) -> bool {
        if self.generation != generation {
            return false;
        }
        match result {
            Ok(snapshot) => {
                self.system = snapshot.system;
                self.sessions = snapshot.sessions;
                if !self.system["engines"].as_array().is_some_and(|items| {
                    items
                        .iter()
                        .any(|item| item["id"].as_str() == self.engine.as_deref())
                }) {
                    self.engine = self.system["engines"]
                        .as_array()
                        .and_then(|items| items.first())
                        .and_then(|item| item["id"].as_str())
                        .map(str::to_owned);
                }
                self.error = None;
                self.fresh = Some(snapshot.started);
            }
            Err(error) => {
                self.error = Some(error);
                self.fresh = None;
            }
        }
        true
    }

    fn can_create(&self) -> bool {
        !self.detached
            && self.open
            && self.error.is_none()
            && self.pending.is_none()
            && self.system["writable"] == true
            && self.system["session_management"]["version"] == 1
            && self
                .fresh
                .is_some_and(|when| when.elapsed() < Duration::from_secs(10))
            && self.engine.is_some()
    }

    fn create(&mut self, epoch: &Value, engine: &str, cx: &mut Context<Self>) {
        if !self.can_create()
            || &self.system["host_epoch"] != epoch
            || self.engine.as_deref() != Some(engine)
        {
            return;
        }
        match Command::create(&self.system, &self.workspace, engine) {
            Ok(command) => {
                self.pending = Some((command, Progress::Queued));
                self.notice = None;
                self.check_command(true, cx);
            }
            Err(error) => self.notice = Some(error.to_string()),
        }
        cx.notify();
    }

    fn check_command(&mut self, first: bool, cx: &mut Context<Self>) {
        if self.detached || self.command_busy {
            return;
        }
        let Some((command, progress)) = &self.pending else {
            return;
        };
        if *progress == Progress::NeedsReview {
            return;
        }
        let command = command.clone();
        let saved = self.saved.clone();
        self.command_busy = true;
        self._command = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let client = saved.client().map_err(|e| e.to_string())?;
                    command
                        .advance(&client, &saved.token()?, first)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.command_busy = false;
                view.finish_command(result, cx);
            });
        });
    }

    fn finish_command(&mut self, result: Result<Progress, String>, cx: &mut Context<Self>) {
        let Some((_, progress)) = self.pending.as_mut() else {
            return;
        };
        match result {
            Ok(Progress::Succeeded) => {
                self.pending = None;
                self.notice = Some(text("session_created"));
                self.archived = false;
                self.sessions.clear();
                self.visible = 100;
            }
            Ok(Progress::Failed(error)) => {
                self.pending = None;
                self.notice = Some(error);
            }
            Ok(next) => {
                *progress = next;
                self.notice = None;
            }
            Err(error) => self.notice = Some(format!("{} · {error}", text("confirming"))),
        }
        if self.pending.is_none() {
            self.generation = self.generation.wrapping_add(1);
            self.fresh = None;
            self.fetch(cx);
        }
        cx.notify();
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_render = Instant::now();
        let epoch = self.system["host_epoch"].clone();
        let engine = self.engine.clone().unwrap_or_default();
        let mut choices = h_flex().gap_2().flex_wrap();
        for item in self.system["engines"]
            .as_array()
            .into_iter()
            .flatten()
            .take(32)
        {
            let Some(id) = item["id"].as_str() else {
                continue;
            };
            let id = id.to_owned();
            let selected = self.engine.as_ref() == Some(&id);
            choices = choices.child(
                Button::new(SharedString::from(format!("remote-create-engine-{id}")))
                    .small()
                    .ghost()
                    .label(item["name"].as_str().unwrap_or(&id).to_owned())
                    .selected(selected)
                    .disabled(self.pending.is_some() || self.detached)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.engine = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        let mut body = v_flex()
            .gap_2()
            .text_sm()
            .min_w_0()
            .h((window.viewport_size().height - px(200.)).clamp(px(160.), px(600.)))
            .child(div().text_xs().child(text("create_help")))
            .when(
                self.system["device_permissions"]["control"] == false,
                |body| {
                    body.child(
                        div()
                            .text_xs()
                            .whitespace_normal()
                            .child(conduit::i18n::text("remote.device_read_only_hint")),
                    )
                },
            )
            .child(choices)
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new("remote-create-session")
                            .small()
                            .primary()
                            .label(text("create_session"))
                            .disabled(!self.can_create())
                            .on_click(
                                cx.listener(move |view, _, _, cx| view.create(&epoch, &engine, cx)),
                            ),
                    )
                    .child(
                        Button::new("remote-workspace-active")
                            .small()
                            .ghost()
                            .label(text("active_sessions"))
                            .selected(!self.archived)
                            .on_click(cx.listener(|view, _, _, cx| view.select_archive(false, cx))),
                    )
                    .child(
                        Button::new("remote-workspace-archived")
                            .small()
                            .ghost()
                            .label(text("archived_sessions"))
                            .selected(self.archived)
                            .on_click(cx.listener(|view, _, _, cx| view.select_archive(true, cx))),
                    )
                    .child(
                        Button::new("remote-workspace-refresh")
                            .small()
                            .ghost()
                            .label(text("refresh"))
                            .disabled(self.busy || self.detached)
                            .on_click(cx.listener(|view, _, _, cx| view.fetch(cx))),
                    ),
            );
        if self.system["session_management"]["version"] != 1 && self.fresh.is_some() {
            body = body.child(div().text_xs().child(text("create_unsupported")));
        }
        if let Some((_, progress)) = &self.pending {
            body = body.child(div().text_xs().child(text(match progress {
                Progress::NeedsReview => "review_command",
                Progress::Saving => "saving_command",
                _ => "confirming",
            })));
            if *progress == Progress::NeedsReview {
                body = body.child(
                    Button::new("remote-create-checked")
                        .small()
                        .label(text("checked_result"))
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.pending = None;
                            view.fresh = None;
                            view.generation = view.generation.wrapping_add(1);
                            view.fetch(cx);
                            cx.notify();
                        })),
                );
            }
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        if let Some(notice) = &self.notice {
            body = body.child(div().child(notice.clone()));
        }
        let mut list = v_flex()
            .id("remote-workspace-sessions")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1();
        if self.sessions.is_empty() {
            list = list.child(text(if self.busy { "syncing" } else { "no_sessions" }));
        }
        for session in self.sessions.iter().take(self.visible) {
            let Some(id) = session["id"].as_str() else {
                continue;
            };
            let target = RemoteSessionId {
                host: self.saved.profile.id.clone(),
                session: id.to_owned(),
            };
            let owner = self.owner.clone();
            let title = session["title"].as_str().unwrap_or(id);
            let pin = if session["pinned"] == true {
                format!(" · {}", text("pinned"))
            } else {
                String::new()
            };
            list = list.child(
                Button::new(SharedString::from(format!("remote-workspace-session-{id}")))
                    .debug_selector({
                        let id = id.to_owned();
                        move || format!("remote-workspace-session-{id}")
                    })
                    .ghost()
                    .w_full()
                    .min_w_0()
                    .accessibility_label(title.to_owned())
                    .tooltip(title.to_owned())
                    .child(
                        div()
                            .w_full()
                            .text_left()
                            .truncate()
                            .child(format!("{title}{pin} · {}", reader::session_state(session))),
                    )
                    .disabled(self.detached)
                    .on_click(move |_, window, cx| {
                        let owner = owner.clone();
                        let target = target.clone();
                        window.defer(cx, move |window, cx| {
                            if let Some(owner) = owner.upgrade() {
                                window.close_dialog(cx);
                                owner.update(cx, |app, cx| {
                                    app.open_remote_session(&target, window, cx)
                                });
                            }
                        });
                    }),
            );
        }
        if self.sessions.len() > self.visible {
            list = list.child(
                Button::new("remote-workspace-more")
                    .small()
                    .label(text("more_sessions"))
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.visible += 100;
                        cx.notify();
                    })),
            );
        }
        body.child(list)
    }
}

impl ConduitApp {
    pub(super) fn open_remote_workspace(
        &mut self,
        host: &HostId,
        workspace: String,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self
            .remote
            .desktop
            .store
            .hosts
            .iter()
            .find(|saved| &saved.profile.id == host)
            .cloned()
        else {
            return;
        };
        let owner = cx.entity().downgrade();
        let key = (host.clone(), workspace.clone());
        for reader in self.remote.desktop.readers.values() {
            reader.update(cx, |reader, cx| reader.suspend(cx));
        }
        for (id, view) in &self.remote.desktop.workspaces {
            if id != &key {
                view.update(cx, |view, cx| view.suspend(cx));
            }
        }
        let view = self
            .remote
            .desktop
            .workspaces
            .entry(key)
            .or_insert_with(|| cx.new(|cx| WorkspaceView::new(owner, saved, workspace, cx)))
            .clone();
        view.update(cx, |view, cx| view.refresh(cx));
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let closing = view.clone();
            dialog
                .title(format!("{} · {name}", text("manage_sessions")))
                .w(px(720.))
                .on_close(move |_, _, cx| closing.update(cx, |view, cx| view.suspend(cx)))
                .content(move |content, _, _| content.child(view.clone()))
        });
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
