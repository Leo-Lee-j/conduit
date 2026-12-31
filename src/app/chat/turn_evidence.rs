//! Latest-turn evidence is local. Reading a patch and preparing a draft are separate actions.
use super::*;
use crate::{
    message_status::ToolStatus,
    review::{
        self,
        verification::{candidates, requirements::Requirements},
    },
};
use conduit::i18n::text_static as label;
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_ROWS: usize = 80;

mod diagnosis;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;

struct Trace {
    host: WeakEntity<ConduitApp>,
    session: u64,
    created_at: u64,
    provider: Provider,
    workspace: PathBuf,
    start: usize,
    messages: Vec<ChatItem>,
    entries: Vec<Entry>,
    suspects: Vec<diagnosis::Candidate>,
    files: Vec<String>,
    omitted: usize,
    selected: Option<(String, git::FileDiff)>,
    error: Option<String>,
    reading: Option<Arc<AtomicBool>>,
}
struct Entry {
    time: u64,
    title: String,
    failed: bool,
    source: Source,
}
#[derive(Clone)]
enum Source {
    Message(usize),
    Agent(String, String),
    Task(u64, crate::github::checks::CheckSource),
    Check(String),
}
fn short(value: &str) -> String {
    value
        .chars()
        .take(130)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
fn timestamp(time: u64) -> String {
    if time == 0 {
        return "—".into();
    }
    chrono::DateTime::from_timestamp_millis(time as i64)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "—".into())
}
impl ConduitApp {
    pub(in crate::app) fn turn_evidence_button(
        &self,
        id: u64,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.composer_is_main()
            || self.selected_session != Some(id)
            || self.session_busy(id)
            || self.viewing_subagent()
            || self.closing
        {
            return None;
        }
        let session = self.session(id)?;
        if session.archived || !session.transcript.loaded || session.is_subagent {
            return None;
        }
        let start = session
            .messages
            .iter()
            .rposition(|m| m.kind == ItemKind::User)?;
        let user = &session.messages[start];
        if user.key.is_empty() {
            return None;
        }
        let workspace = self.selected_workspace_path()?;
        let has_trace = session.messages[start + 1..]
            .iter()
            .any(|m| matches!(m.kind, ItemKind::Tool | ItemKind::Error))
            || session
                .subagents
                .iter()
                .any(|a| Some(a.run.as_str()) == user.key.strip_suffix("-user"))
            || self.store.workflow.tasks.iter().any(|t| {
                t.check_source.is_some()
                    && !t.archived
                    && t.workspace == workspace
                    && t.sessions.contains(&id)
            })
            || self.store.reviews.verifications.records().iter().any(|r| {
                r.workspace == workspace
                    && r.requirements
                        .as_ref()
                        .and_then(|r| r.session.as_ref())
                        .is_some_and(|s| s.id == id)
            });
        if !has_trace {
            return None;
        }
        let identity = user.identity();
        Some(
            Button::new("turn-evidence")
                .small()
                .ghost()
                .label(label("workflow.trace_open"))
                .debug_selector(|| "turn-evidence".into())
                .on_click(cx.listener(move |app, _, window, cx| {
                    if app.selected_session != Some(id)
                        || app.session_busy(id)
                        || app.selected_workspace_path().as_ref() != Some(&workspace)
                        || app.viewing_subagent()
                    {
                        return;
                    }
                    let Some(session) = app
                        .session(id)
                        .filter(|s| s.transcript.loaded && !s.archived)
                    else {
                        return;
                    };
                    if !session
                        .messages
                        .get(start)
                        .is_some_and(|m| identity.ptr_eq(&m.identity()))
                        || !session
                            .messages
                            .iter()
                            .rev()
                            .find(|m| m.kind == ItemKind::User)
                            .is_some_and(|m| identity.ptr_eq(&m.identity()))
                    {
                        return;
                    }
                    let trace =
                        Trace::capture(app, session, workspace.clone(), start, cx.weak_entity());
                    let view = cx.new(|_| trace);
                    window.open_dialog(cx, move |dialog, window, _| {
                        let view = view.clone();
                        dialog
                            .title(label("workflow.trace_open"))
                            .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(840.)))
                            .content(move |body, _, _| body.child(view.clone()))
                    });
                }))
                .into_any_element(),
        )
    }
}
impl Drop for Trace {
    fn drop(&mut self) {
        if let Some(cancel) = &self.reading {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}
impl Trace {
    fn capture(
        app: &ConduitApp,
        session: &SessionRecord,
        workspace: PathBuf,
        start: usize,
        host: WeakEntity<ConduitApp>,
    ) -> Self {
        let messages = &session.messages[start..];
        let mut keys = HashSet::new();
        let mut duplicates = HashSet::new();
        for item in messages {
            if !keys.insert(&item.key) {
                duplicates.insert(&item.key);
            }
        }
        let exits: Vec<_> = messages
            .iter()
            .map(|item| {
                if duplicates.contains(&item.key) {
                    return None;
                }
                review::execution::local_exit(item, session.provider)
            })
            .collect();
        let mut recent = Vec::new();
        let mut earlier = std::collections::BinaryHeap::new();
        let mut undated = Vec::new();
        let mut total = 0;
        let files = candidates::prioritized_files(
            &workspace,
            app.tool_analysis.completed_edits(session.id, messages),
        );
        let failed = |offset: usize| {
            let item = &messages[offset];
            item.kind == ItemKind::Error
                || item.status == ToolStatus::Failed
                || exits[offset].is_some_and(|code| code != 0)
        };
        // Keep the latest activity, but don't let repeated retries evict the first failure.
        for (offset, item) in messages.iter().enumerate().skip(1).rev() {
            if !matches!(item.kind, ItemKind::User | ItemKind::Tool | ItemKind::Error) {
                continue;
            }
            total += 1;
            if recent.len() < MAX_ROWS {
                recent.push(offset);
            } else if failed(offset) {
                if item.created_at == 0 {
                    if undated.len() < MAX_ROWS {
                        undated.push(offset);
                    }
                } else {
                    earlier.push((item.created_at, offset));
                    if earlier.len() > MAX_ROWS {
                        earlier.pop();
                    }
                }
            }
        }
        // Share the extra slots, reserving space for both ties and unknown times.
        let unknown_slots = (MAX_ROWS - earlier.len())
            .max(MAX_ROWS / 2)
            .min(undated.len());
        recent.extend(undated.into_iter().take(unknown_slots));
        recent.extend(
            earlier
                .into_sorted_vec()
                .into_iter()
                .take(MAX_ROWS - unknown_slots)
                .map(|(_, offset)| offset),
        );
        let omitted = total - recent.len();
        recent.push(0);
        recent.sort_unstable();
        let mut entries = Vec::with_capacity(recent.len());
        for offset in recent {
            let item = &messages[offset];
            let command = exits[offset];
            let mut title = format!(
                "#{} · {} {}",
                start + offset + 1,
                item.status.label(),
                short(&item.text)
            );
            if let Some(command) = command {
                title.push_str(&format!(
                    " · {}",
                    conduit::i18n::format(
                        "review.controlled_exit",
                        &[("code", command.to_string())]
                    )
                ));
            } else if let Some((path, _, _)) = app
                .tool_analysis
                .completed_edits(session.id, std::slice::from_ref(item))
                .next()
            {
                title.push_str(&format!(" · {}", short(path)));
            }
            entries.push(Entry {
                time: item.created_at.saturating_mul(1000),
                title,
                failed: failed(offset),
                source: Source::Message(start + offset),
            });
        }
        for agent in session.subagents.iter().filter(|a| {
            !a.run.is_empty() && Some(a.run.as_str()) == messages[0].key.strip_suffix("-user")
        }) {
            entries.push(Entry {
                time: agent
                    .finished_at
                    .unwrap_or(agent.updated_at)
                    .saturating_mul(1000),
                title: format!(
                    "{} · {} · {}",
                    label("workflow.trace_agent"),
                    agent.status.label(),
                    short(if agent.name.is_empty() {
                        &agent.id
                    } else {
                        &agent.name
                    })
                ),
                failed: agent.status == crate::subagents::Status::Failed,
                source: Source::Agent(agent.run.clone(), agent.id.clone()),
            });
        }
        let turn = Requirements::turn_key(session);
        for record in app
            .store
            .reviews
            .verifications
            .records()
            .iter()
            .filter(|r| {
                r.workspace == workspace
                    && turn.is_some()
                    && r.requirements.as_ref().is_some_and(|req| req.turn == turn)
            })
        {
            let result = record.result.as_ref();
            entries.push(Entry {
                time: result.map_or(record.requested_at_ms, |r| r.finished_at_ms),
                title: format!(
                    "{} · {}",
                    short(&record.name),
                    result.map_or_else(
                        || label("review.controlled_pending").into(),
                        |r| short(&r.outcome.label())
                    )
                ),
                failed: result.is_some_and(|r| {
                    !matches!(
                        r.outcome,
                        review::verification::Outcome::Exited(0)
                            | review::verification::Outcome::Cancelled
                    )
                }),
                source: Source::Check(record.id.clone()),
            });
        }
        for task in
            app.store.workflow.tasks.iter().filter(|t| {
                !t.archived && t.workspace == workspace && t.sessions.contains(&session.id)
            })
        {
            if let Some(check) = &task.check_source {
                entries.push(Entry {
                    time: task.created_at.saturating_mul(1000),
                    title: format!(
                        "{} #{} · {} · {}",
                        label("workflow.trace_ci"),
                        task.id,
                        short(&check.name),
                        short(&check.head)
                    ),
                    failed: false,
                    source: Source::Task(task.id, check.clone()),
                });
            }
        }
        entries.sort_by_key(|e| (e.time == 0, e.time));
        let suspects = diagnosis::candidates(app, session, start, &entries);
        Self {
            host,
            session: session.id,
            created_at: session.created_at,
            provider: session.provider,
            workspace,
            start,
            messages: messages.to_vec(),
            entries,
            suspects,
            files,
            omitted,
            selected: None,
            error: None,
            reading: None,
        }
    }
    fn current<'a>(&self, app: &'a ConduitApp) -> Option<&'a SessionRecord> {
        if app.selected_session != Some(self.session)
            || app.selected_workspace_path().as_ref() != Some(&self.workspace)
            || app.session_busy(self.session)
            || app.viewing_subagent()
            || !app.composer_is_main()
            || app.closing
        {
            return None;
        }
        let s = app.session(self.session)?;
        let messages = s.messages.get(self.start..)?;
        (!s.archived
            && s.created_at == self.created_at
            && s.provider == self.provider
            && s.transcript.loaded
            && messages.len() == self.messages.len()
            && messages
                .iter()
                .zip(&self.messages)
                .all(|(a, b)| a.identity().ptr_eq(&b.identity())))
        .then_some(s)
    }
    fn navigate(&mut self, source: &Source, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let ok = host.update(cx, |app, cx| {
            let Some(session) = self.current(app) else {
                return false;
            };
            match source {
                Source::Message(index) => {
                    let Some(item) = session.messages.get(*index) else {
                        return false;
                    };
                    if item.key.is_empty()
                        || session
                            .messages
                            .iter()
                            .filter(|m| m.key == item.key)
                            .count()
                            != 1
                    {
                        return false;
                    }
                    if item.kind == ItemKind::Tool
                        && !Visibility::from(&app.store.ui).includes(item, session.provider)
                    {
                        let key = item.key.clone();
                        window.close_dialog(cx);
                        app.open_tool_details(self.session, &key, window, cx);
                        return true;
                    }
                    window.close_dialog(cx);
                    app.jump_to_source_index(self.session, *index, cx);
                }
                Source::Agent(run, id) => {
                    if !session
                        .subagents
                        .iter()
                        .any(|a| a.run == *run && a.id == *id)
                    {
                        return false;
                    }
                    window.close_dialog(cx);
                    app.open_subagent(self.session, run.clone(), id.clone(), window, cx);
                }
                Source::Task(id, check) => {
                    if !app.store.workflow.tasks.iter().any(|t| {
                        t.workspace == self.workspace
                            && !t.archived
                            && t.sessions.contains(&self.session)
                            && t.id == *id
                            && t.check_source.as_ref() == Some(check)
                    }) {
                        return false;
                    }
                    window.close_dialog(cx);
                    app.open_workflow_task(*id, window, cx);
                }
                Source::Check(id) => {
                    let turn = Requirements::turn_key(session);
                    let Some(record) = app.store.reviews.verifications.records().iter().find(|r| {
                        r.workspace == self.workspace
                            && r.id == *id
                            && turn.is_some()
                            && r.requirements.as_ref().is_some_and(|req| req.turn == turn)
                    }) else {
                        return false;
                    };
                    let text = crate::app::git_review::verification::details(record);
                    window.open_dialog(cx, move |dialog, _, _| {
                        let text = text.clone();
                        dialog.title(label("workflow.check_previous")).content(
                            move |body, window, _| {
                                body.child(
                                    div()
                                        .id("turn-check-details")
                                        .max_h(
                                            (window.viewport_size().height - px(200.))
                                                .max(px(120.)),
                                        )
                                        .overflow_y_scroll()
                                        .text_size(ui_text_size(12.))
                                        .child(text.clone()),
                                )
                            },
                        )
                    });
                }
            }
            true
        });
        if !ok {
            self.error = Some(label("review.preparation_changed").into());
            cx.notify();
        }
    }
    fn reviewers(&self, app: &ConduitApp) -> Vec<Provider> {
        let Some(session) = self.current(app) else {
            return vec![];
        };
        if !app.writable
            || app.composer_read_only()
            || session.interrupted
            || session.is_subagent
            || app.store.reviews.ai.iter().any(|r| {
                r.session == session.id
                    && r.session_created_at == session.created_at
                    && r.target.workspace == self.workspace
            })
        {
            return vec![];
        }
        Provider::ALL
            .into_iter()
            .filter(|p| *p != session.provider && app.store.cli.enabled(*p))
            .collect()
    }
    fn read(&mut self, path: String, cx: &mut Context<Self>) {
        if self.reading.is_some() || !self.files.contains(&path) {
            return;
        }
        self.selected = None;
        self.error = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.reading = Some(cancel.clone());
        let workspace = self.workspace.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let root = git::worktree_root(&workspace);
                    let path = workspace
                        .strip_prefix(&root)
                        .ok()
                        .and_then(|p| p.join(path).to_str().map(|s| s.replace('\\', "/")))
                        .ok_or_else(|| label("review.evidence_unavailable").to_owned())?;
                    let diff =
                        git::review_file_diff(&workspace, &path, git::FileDiffScope::All, &cancel)
                            .map_err(|e| e.to_string())?;
                    if diff.patch.is_empty()
                        || diff.patch.len() > review::MAX_FEEDBACK_BYTES
                        || !diff.notes.is_empty()
                    {
                        return Err(label("review.patch_limit").to_owned());
                    }
                    Ok((path, diff))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(selected) => this.selected = Some(selected),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn prepare(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let Some((path, diff)) = &self.selected else {
            return;
        };
        let result = host.update(cx, |app, cx| {
            if !self.reviewers(app).contains(&provider) {
                return Err(label("review.preparation_changed").to_owned());
            }
            let scope = git::FileDiffScope::All;
            let target = review::Target {
                workspace: self.workspace.clone(),
                path: path.clone(),
                source: format!("working-tree:{scope:?}"),
            };
            let capture = review::ai::Review::capture(target, &diff.patch)?;
            let request = &self.messages[0].text;
            if request.len() > review::MAX_FEEDBACK_BYTES {
                return Err(label("review.evidence_limit").to_owned());
            }
            let notes = conduit::i18n::format(
                "workflow.trace_notes",
                &[
                    ("count", self.files.len().saturating_sub(1).to_string()),
                    (
                        "request",
                        serde_json::to_string(request).unwrap_or_default(),
                    ),
                ],
            );
            let lessons = app
                .store
                .reviews
                .experience_context_for_patch(&self.workspace, &diff.patch);
            let prompt = crate::app::git_review::patch_prompt(&capture, notes, lessons);
            if prompt.len() > review::MAX_FEEDBACK_BYTES {
                return Err(label("review.evidence_limit").to_owned());
            }
            app.prepare_structured_review(
                capture,
                provider,
                &prompt,
                Some(review::evidence::CodeQuery::WorkingTree { scope }),
                window,
                cx,
            )
        });
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}
impl Render for Trace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let reviewers = self
            .host
            .upgrade()
            .map(|host| self.reviewers(host.read(cx)))
            .unwrap_or_default();
        let mut body = v_flex()
            .id("turn-evidence-panel")
            .w_full()
            .min_w_0()
            .gap_2()
            .text_size(ui_text_size(12.))
            .max_h((window.viewport_size().height - px(190.)).max(px(150.)))
            .overflow_y_scroll()
            .child(label("workflow.trace_hint"));
        if !self.suspects.is_empty() {
            body = body.child(self.diagnosis(cx));
        }
        if !self.files.is_empty() && !reviewers.is_empty() {
            body = body
                .child(div().font_medium().child(label("workflow.trace_review")))
                .child(label("workflow.trace_scope"));
            if let Some((path, diff)) = &self.selected {
                let mut row = h_flex().gap_1().flex_wrap();
                for provider in reviewers {
                    row = row.child(
                        Button::new(SharedString::from(format!("turn-review-{provider:?}")))
                            .small()
                            .label(conduit::i18n::format(
                                "workflow.trace_prepare",
                                &[("engine", provider.label().to_string())],
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.prepare(provider, window, cx)
                            })),
                    );
                }
                body = body
                    .child(div().font_medium().child(path.clone()))
                    .child(row)
                    .child(
                        div()
                            .id("turn-patch")
                            .max_h(px(185.))
                            .overflow_y_scroll()
                            .child(diff.patch.clone()),
                    );
            }
            if self.reading.is_some() {
                body = body.child(label("review.preparing_draft"));
            }
            let mut list = v_flex()
                .id("turn-files")
                .max_h(px(130.))
                .overflow_y_scroll();
            for (index, path) in self.files.iter().take(MAX_ROWS).enumerate() {
                let path = path.clone();
                list = list.child(
                    Button::new(("turn-file", index))
                        .small()
                        .ghost()
                        .label(path.clone())
                        .disabled(self.reading.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| this.read(path.clone(), cx))),
                );
            }
            body = body.child(list);
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        let omitted = self.omitted + self.files.len().saturating_sub(MAX_ROWS);
        if omitted > 0 {
            body = body.child(conduit::i18n::format(
                "workflow.trace_omitted",
                &[("count", omitted.to_string())],
            ));
        }
        for (index, entry) in self.entries.iter().enumerate() {
            let source = entry.source.clone();
            body = body.child(
                h_flex()
                    .gap_2()
                    .w_full()
                    .min_w_0()
                    .child(div().flex_shrink_0().child(timestamp(entry.time)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when(entry.failed, |row| {
                                row.text_color(rgb(palette().danger_text))
                            })
                            .child(entry.title.clone()),
                    )
                    .child(
                        Button::new(("trace-source", index))
                            .small()
                            .ghost()
                            .label(label("workflow.trace_source"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.navigate(&source, window, cx)
                            })),
                    ),
            );
        }
        body
    }
}
