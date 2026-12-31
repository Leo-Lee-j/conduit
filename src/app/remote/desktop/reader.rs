use super::*;
use crate::remote::client::commands::{Action, Command, Progress};
use crate::remote::client::page_cursor;
mod controls;
mod diffs;
mod management;
#[cfg(all(test, feature = "ui-tests"))]
mod mirror_tests;
mod models;
mod permissions;
mod realtime;
mod tools;

const MAX_HISTORY_ITEMS: usize = 1200;

pub(super) fn session_state(session: &Value) -> String {
    text(match session["state"].as_str() {
        Some("idle") => "idle",
        Some("running" | "busy" | "pending_save") => "running",
        Some("waiting_approval") => "approval",
        Some("waiting_input") => "input",
        Some("cancelling") => "cancelling",
        Some("external_running") => "external",
        _ => "unknown",
    })
}

struct Page {
    epoch: String,
    system: Value,
    session: Value,
    metadata: Option<Value>,
    models: Option<remote::client::models::Catalog>,
    permissions: Option<remote::client::permissions::Permissions>,
    messages: Value,
    approval: Option<Value>,
    started: Instant,
}

#[derive(Default)]
struct History {
    items: Vec<Value>,
    cursor: Option<usize>,
    state: String,
    expanded_tools: HashSet<String>,
    diff: Option<diffs::Preview>,
    /// Bumped on every change so the desktop mirror copies only new history.
    revision: u64,
}

impl History {
    fn reset(&mut self) {
        let revision = self.revision.wrapping_add(1);
        *self = Self {
            revision,
            ..Self::default()
        };
    }

    fn apply(&mut self, page: Value, before: Option<usize>) -> Result<(), String> {
        self.revision = self.revision.wrapping_add(1);
        let next = page_cursor(&page).map_err(|e| e.to_string())?;
        let items = page["items"]
            .as_array()
            .ok_or_else(|| text("invalid_response"))?;
        let state = page["transcript_state"].as_str().unwrap_or("failed");
        if state != "ready" {
            self.state = state.to_owned();
            return Ok(());
        }
        if items
            .iter()
            .any(|item| item["id"].as_str().is_none() || item["text_preview"].as_str().is_none())
        {
            return Err(text("invalid_response"));
        }
        if let Some(before) = before {
            if self.cursor != Some(before) || next.is_some_and(|next| next >= before) {
                return Err(text("invalid_response"));
            }
            let mut previous = items.clone();
            previous.retain(|item| !self.items.iter().any(|current| current["id"] == item["id"]));
            previous.append(&mut self.items);
            self.items = previous;
            self.cursor = next;
        } else {
            let overlap = items
                .first()
                .and_then(|first| self.items.iter().position(|old| old["id"] == first["id"]));
            if next.is_some()
                && let Some(index) = overlap
            {
                self.items.truncate(index);
                self.items.extend(items.iter().cloned());
            } else {
                self.items = items.clone();
                self.cursor = next;
            }
        }
        let excess = self.items.len().saturating_sub(MAX_HISTORY_ITEMS);
        self.items.drain(..excess);
        self.expanded_tools.retain(|id| {
            self.items
                .iter()
                .any(|item| item["id"].as_str() == Some(id.as_str()) && item["kind"] == "tool")
        });
        self.state = state.to_owned();
        self.prune_diff();
        Ok(())
    }
}

/// Desktop chat rows for a host that serves whole transcript items.
struct MirrorView {
    id: u64,
    timeline: Entity<crate::app::shell::ChatTimeline>,
    source: crate::app::shell::TimelineSource,
    focus: FocusHandle,
}

impl ConduitApp {
    pub(in crate::app) fn remote_timeline_source(
        &self,
        session: u64,
        cx: &App,
    ) -> Option<crate::app::shell::TimelineSource> {
        let reader = self.remote_document_reader(self.active_remote?)?.read(cx);
        let mirror = reader.mirror.as_ref()?;
        (mirror.id == session).then(|| mirror.source.clone())
    }
}

pub(super) struct RemoteReader {
    /// Present when opened from the desktop; needed for mirrored chat rows.
    app: Option<WeakEntity<ConduitApp>>,
    mirror: Option<MirrorView>,
    saved: SavedHost,
    id: String,
    epoch: Option<String>,
    session: Option<Value>,
    metadata: Option<Value>,
    title_edit: Option<management::TitleEdit>,
    preparing_metadata: bool,
    models: Option<remote::client::models::Catalog>,
    model_edit: Option<models::ModelEdit>,
    model_edit_revision: u64,
    permissions: Option<remote::client::permissions::Permissions>,
    permission_edit: Option<permissions::PermissionEdit>,
    permission_edit_revision: u64,
    history: History,
    error: Option<String>,
    busy: bool,
    system: Value,
    fresh: Option<Instant>,
    detached: bool,
    generation: u64,
    last_render: Instant,
    open: bool,
    realtime: realtime::Realtime,
    input: Entity<TextareaState>,
    action_glyph: crate::app::glyph_swap::GlyphSwap<bool>,
    permission_glyph: crate::app::glyph_swap::GlyphSwap<crate::domain::PermissionLevel>,
    draft_revision: u64,
    clear_draft: Option<(String, u64)>,
    pending: Option<Pending>,
    command_busy: bool,
    notice: Option<String>,
    approval: Option<Value>,
    form: Option<controls::ApprovalForm>,
    _input_subscription: Subscription,
    _command: Task<()>,
    scroll: ScrollHandle,
    _request: Task<()>,
    _diff_request: Task<()>,
    diff_sequence: u64,
    _timer: Task<()>,
}

struct Pending {
    command: Command,
    draft_revision: u64,
    progress: Progress,
}

impl RemoteReader {
    pub(super) fn focus_composer(&self, window: &mut Window, cx: &mut App) {
        if !self.detached {
            self.input.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn set_test_draft(
        &mut self,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.input
            .update(cx, |input, cx| input.set_value(value, window, cx));
    }

    #[cfg(all(test, feature = "ui-tests"))]
    pub(super) fn test_draft(&self, cx: &App) -> String {
        self.input.read(cx).value().to_string()
    }

    /// The remote session's title once its metadata has loaded.
    pub(super) fn title(&self) -> Option<String> {
        self.session
            .as_ref()?
            .get("title")?
            .as_str()
            .filter(|title| !title.trim().is_empty())
            .map(str::to_owned)
    }

    pub(super) fn with_app(mut self, app: WeakEntity<ConduitApp>) -> Self {
        self.app = Some(app);
        self
    }

    /// Hosts that serve whole items render with the desktop chat rows through
    /// an in-memory mirror session. Older hosts keep the preview list.
    fn render_mirror(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.system["transcript"]["version"] != 1
            || self.history.state != "ready"
            || self.history.items.is_empty()
        {
            return None;
        }
        let weak = self.app.clone()?;
        let app = weak.upgrade()?;
        let session = self.session.clone()?;
        if self.mirror.is_none() {
            let target = RemoteSessionId {
                host: self.saved.profile.id.clone(),
                session: self.id.clone(),
            };
            let id = app.update(cx, |app, _| app.remote_mirror_id(&target));
            let scroll = gpui_kit::ListState::new(0, gpui_kit::ListAlignment::Top, px(240.));
            let source = crate::app::shell::TimelineSource::session(id, scroll.clone());
            let timeline_source = source.clone();
            let timeline = cx.new(|_| {
                crate::app::shell::ChatTimeline::for_session(weak, scroll, timeline_source)
            });
            self.mirror = Some(MirrorView {
                id,
                timeline,
                source,
                focus: cx.focus_handle(),
            });
        }
        let mirror = self.mirror.as_ref()?;
        let (id, revision, items) = (mirror.id, self.history.revision, &self.history.items);
        app.update(cx, |app, _| {
            app.sync_remote_mirror(id, revision, &session, items)
        });
        mirror.source.refresh(app.read(cx));
        let (timeline, focus) = (mirror.timeline.clone(), mirror.focus.clone());
        Some(
            div()
                .id("remote-reader-chat")
                .debug_selector(|| "remote-reader-chat".into())
                .flex_1()
                .min_h_0()
                .min_w_0()
                .flex()
                .flex_col()
                .child(app.update(cx, |app, cx| {
                    app.render_chat_messages_for(
                        timeline,
                        focus,
                        crate::app::chat::ChatLayout::Coding,
                        cx,
                    )
                }))
                .into_any_element(),
        )
    }

    pub(super) fn new(
        saved: SavedHost,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(text("draft"))
                .auto_grow(3, 8)
        });
        let subscription = cx.subscribe(&input, |reader, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                reader.draft_revision = reader.draft_revision.wrapping_add(1);
                cx.notify();
            }
        });
        Self {
            app: None,
            mirror: None,
            saved,
            id,
            epoch: None,
            session: None,
            metadata: None,
            preparing_metadata: false,
            title_edit: None,
            models: None,
            model_edit: None,
            model_edit_revision: 0,
            permissions: None,
            permission_edit: None,
            permission_edit_revision: 0,
            history: History::default(),
            error: None,
            busy: false,
            system: Value::Null,
            fresh: None,
            detached: false,
            generation: 0,
            last_render: Instant::now(),
            open: false,
            realtime: realtime::Realtime::default(),
            input,
            action_glyph: Default::default(),
            permission_glyph: Default::default(),
            draft_revision: 0,
            clear_draft: None,
            pending: None,
            command_busy: false,
            notice: None,
            approval: None,
            form: None,
            _input_subscription: subscription,
            _command: Task::ready(()),
            scroll: ScrollHandle::new(),
            _request: Task::ready(()),
            _diff_request: Task::ready(()),
            diff_sequence: 0,
            _timer: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(500))
                        .await;
                    if this
                        .update(cx, |reader: &mut Self, cx| {
                            reader.tick_realtime(cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }),
        }
    }

    fn fetch(&mut self, before: Option<usize>, cx: &mut Context<Self>) {
        if self.busy || self.detached {
            return;
        }
        self.busy = true;
        self.realtime.refresh_requested = false;
        self.realtime.last_fetch = Instant::now();
        let live_sequence = self.realtime.tail.sequence;
        let (saved, id) = (self.saved.clone(), self.id.clone());
        let generation = self.generation;
        self._request = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    (|| -> Result<Page, String> {
                        let started = Instant::now();
                        let client = saved.client().map_err(|e| e.to_string())?;
                        let token = saved.token()?;
                        let system = client
                            .get_json("/system", &token)
                            .map_err(|e| e.to_string())?;
                        let epoch = system["host_epoch"]
                            .as_str()
                            .ok_or_else(|| text("invalid_response"))?
                            .to_owned();
                        let session = client.session(&id, &token).map_err(|e| e.to_string())?;
                        if session["id"].as_str() != Some(id.as_str()) {
                            return Err(text("invalid_response"));
                        }
                        let full = system["transcript"]["version"] == 1;
                        let messages = client
                            .messages(&id, &token, before, full)
                            .map_err(|e| e.to_string())?;
                        let approvals = client
                            .get_json(&format!("/sessions/{id}/approvals"), &token)
                            .map_err(|e| e.to_string())?;
                        if approvals["session_id"] != id || !approvals["items"].is_array() {
                            return Err(text("invalid_response"));
                        }
                        let models = match client.models(&id, &token) {
                            Ok(value) => Some(value),
                            Err(remote::client::Error::Http(404 | 405)) => None,
                            Err(error) => return Err(error.to_string()),
                        };
                        let permissions = match client.permissions(&id, &token) {
                            Ok(value) => Some(value),
                            Err(remote::client::Error::Http(404 | 405)) => None,
                            Err(error) => return Err(error.to_string()),
                        };
                        let latest = client.session(&id, &token).map_err(|e| e.to_string())?;
                        if latest["run_id"] != session["run_id"]
                            || latest["version"] != session["version"]
                        {
                            return Err(text("stale"));
                        }
                        let metadata = match client.metadata(&id, &token) {
                            Ok(value) => Some(value),
                            Err(remote::client::Error::Http(404 | 405)) => None,
                            Err(error) => return Err(error.to_string()),
                        };
                        let system = client
                            .get_json("/system", &token)
                            .map_err(|e| e.to_string())?;
                        if system["host_epoch"].as_str() != Some(epoch.as_str()) {
                            return Err(text("stale"));
                        }
                        Ok(Page {
                            epoch,
                            system,
                            session: latest,
                            metadata,
                            models,
                            permissions,
                            messages,
                            approval: approvals["items"]
                                .as_array()
                                .and_then(|items| items.first())
                                .cloned(),
                            started,
                        })
                    })()
                })
                .await;
            let _ = this.update(cx, |reader, cx| {
                reader.busy = false;
                if generation != reader.generation {
                    reader.fetch(None, cx);
                    return;
                }
                match result {
                    Ok(page) => {
                        let restarted = reader.epoch.as_deref() != Some(page.epoch.as_str());
                        if restarted {
                            reader.history.reset();
                        }
                        if reader
                            .realtime
                            .epoch
                            .as_deref()
                            .is_some_and(|epoch| epoch != page.epoch)
                        {
                            reader.realtime.stop();
                        }
                        reader.epoch = Some(page.epoch);
                        reader.system = page.system;
                        reader.session = Some(page.session);
                        reader.metadata = page.metadata;
                        reader.models = page.models;
                        reader.permissions = page.permissions;
                        reader.approval = page.approval;
                        if restarted {
                            reader.form = None;
                        }
                        reader.error = if restarted && before.is_some() {
                            Some(text("stale"))
                        } else {
                            reader.history.apply(page.messages, before).err()
                        };
                        if reader.error.is_none() {
                            reader.realtime.tail.reconcile(
                                &mut reader.history,
                                reader.epoch.as_deref().unwrap_or_default(),
                                reader.session.as_ref().and_then(|s| s["run_id"].as_str()),
                                live_sequence,
                                before.is_none(),
                            );
                        }
                        reader.fresh = (reader.error.is_none()
                            && !reader.realtime.refresh_requested)
                            .then_some(page.started);
                    }
                    Err(error) => {
                        reader.error = Some(error);
                        reader.fresh = None;
                    }
                }
                cx.notify();
            });
        });
        cx.notify();
    }
}

impl Render for RemoteReader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_render = Instant::now();
        self.apply_draft_clear(window, cx);
        self.sync_form(window, cx);
        self.history.prune_diff();
        let activity = self
            .session
            .as_ref()
            .filter(|s| s["state"] != "idle")
            .map(|s| {
                let state = session_state(s);
                match s["activity"].as_str().filter(|a| !a.is_empty()) {
                    Some(label) => format!("{state} · {label}"),
                    None => state,
                }
            });
        let mut body = v_flex()
            .id("remote-session-reader")
            .debug_selector(|| "remote-session-reader".into())
            // Fills the main area like a local conversation document.
            .size_full()
            .min_h_0()
            .min_w_0()
            .p_4()
            .gap_2()
            .text_sm()
            .child(
                h_flex()
                    .id("remote-reader-host")
                    .debug_selector(|| "remote-reader-host".into())
                    .items_center()
                    .flex_shrink_0()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(palette().muted))
                    .child(Icon::new(FullIconName::Network).small())
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(self.saved.profile.name.clone()),
                    )
                    .child(div().flex_1().min_w_0().truncate().children(activity))
                    .child(
                        Button::new("remote-reader-refresh")
                            .small()
                            .compact()
                            .ghost()
                            .icon(FullIconName::RefreshCw)
                            .accessibility_label(text("refresh"))
                            .tooltip(format!(
                                "{} · {}",
                                text("refresh"),
                                text(if self.realtime.connected {
                                    "live_help"
                                } else {
                                    "control_help"
                                })
                            ))
                            .disabled(self.busy || self.detached)
                            .on_click(cx.listener(|reader, _, _, cx| reader.fetch(None, cx))),
                    ),
            )
            .children(self.restore_archived(cx));
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(format!("{} · {error}", text("stale"))),
            );
        }
        let mirrored = self.render_mirror(cx);
        let legacy = if mirrored.is_some() {
            &[][..]
        } else {
            &self.history.items[..]
        };
        let mut messages = v_flex()
            .id("remote-reader-messages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .gap_4()
            .pr_2();
        if let Some(cursor) = self.history.cursor {
            messages = messages.child(
                Button::new("remote-reader-older")
                    .small()
                    .ghost()
                    .label(text("older"))
                    .disabled(self.busy || self.history.items.len() >= MAX_HISTORY_ITEMS)
                    .on_click(cx.listener(move |reader, _, _, cx| reader.fetch(Some(cursor), cx))),
            );
        }
        if self.history.items.len() >= MAX_HISTORY_ITEMS {
            messages = messages.child(text("history_limit"));
        }
        for item in legacy {
            if item["kind"] == "tool" {
                messages = messages.child(self.render_tool(item, cx));
                continue;
            }
            let kind = match item["kind"].as_str() {
                Some("user") => "user",
                Some("error") => "error",
                _ => "assistant",
            };
            let mut message = v_flex()
                .gap_1()
                .min_w_0()
                .child(
                    div()
                        .text_xs()
                        .font_semibold()
                        .text_color(rgb(palette().muted))
                        .child(text(kind)),
                )
                .child(div().whitespace_normal().cursor_text().child(
                    gpui_kit::base::SelectableText::new(
                        SharedString::from(format!(
                            "remote-message-{}",
                            item["id"].as_str().unwrap_or_default()
                        )),
                        item["text_preview"].as_str().unwrap_or_default().to_owned(),
                    ),
                ));
            if item["content_truncated"] == true {
                message = message.child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette().muted))
                        .child(text("truncated")),
                );
            }
            if let Some(summary) = item["error"]["summary"].as_str() {
                message = message.child(
                    div()
                        .text_color(rgb(palette().danger_text))
                        .child(summary.to_owned()),
                );
            }
            messages = messages.child(message);
        }
        if self.history.state == "failed" {
            messages = messages.child(text("history_failed"));
        } else if self.history.items.is_empty() {
            messages = messages.child(text(if self.busy || self.history.state == "loading" {
                "syncing"
            } else {
                "no_messages"
            }));
        }
        body = match mirrored {
            Some(chat) => {
                // The legacy list owns this button; keep paging older history.
                if let Some(cursor) = self.history.cursor {
                    body = body.child(
                        Button::new("remote-reader-older")
                            .small()
                            .ghost()
                            .label(text("older"))
                            .disabled(self.busy || self.history.items.len() >= MAX_HISTORY_ITEMS)
                            .on_click(
                                cx.listener(move |reader, _, _, cx| reader.fetch(Some(cursor), cx)),
                            ),
                    );
                }
                body.child(chat)
            }
            None => body.child(messages),
        };
        if let Some(approval) = self.render_approval(cx) {
            body = body.child(
                div()
                    .id("remote-approval-panel")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .child(approval),
            );
        }
        body.child(self.render_controls(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::History;
    use serde_json::{Value, json};
    fn page(ids: &[&str], cursor: Option<&str>, suffix: &str) -> Value {
        json!({"items": ids.iter().map(|id| json!({"id": id, "text_preview": format!("{id}{suffix}")})).collect::<Vec<_>>(),
            "next_cursor": cursor, "transcript_state": "ready"})
    }
    #[test]
    fn refresh_preserves_older_history_but_replaces_live_tail_and_resets_after_truncation() {
        let mut history = History::default();
        history
            .apply(page(&["3", "4"], Some("2"), ""), None)
            .unwrap();
        history.apply(page(&["1", "2"], None, ""), Some(2)).unwrap();
        history
            .apply(page(&["3", "4", "5"], Some("2"), "new"), None)
            .unwrap();
        assert_eq!(history.items.len(), 5);
        assert_eq!(history.items[3]["text_preview"], "4new");
        assert_eq!(history.cursor, None);
        history.apply(page(&["9"], None, ""), None).unwrap();
        assert_eq!(history.items.len(), 1);
        assert_eq!(history.items[0]["id"], "9");
    }
}
