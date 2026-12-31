//! Explicit project opt-in. No composer state or foreground selection participates in routing.
use super::*;
use crate::review::{
    ai::Review,
    evidence::{self, CodeQuery, Evidence, Freshness, PreparedCheck},
    follow_up::{Brief, Reviewer},
    verification::candidates,
};
use std::sync::atomic::AtomicBool;

fn stale() -> String {
    label("review.preparation_changed").into()
}

fn prepare(
    workspace: PathBuf,
    source: SessionRecord,
    start: usize,
    tasks: Vec<crate::workflow::WorkItem>,
) -> Result<Option<Review>, String> {
    let items = &source.messages[start + 1..];
    let mut edits = Vec::new();
    let mut budget = 8 * 1024 * 1024usize;
    for item in items.iter().filter(|item| {
        item.kind == ItemKind::Tool
            && tool_succeeded(item)
            && item
                .approval
                .as_ref()
                .is_none_or(|a| a.status == crate::message_status::ApprovalStatus::Allowed)
    }) {
        budget = budget
            .checked_sub(item.input.len().saturating_add(item.detail.len()))
            .ok_or_else(|| label("review.evidence_limit").to_owned())?;
        if let Some(diffs) = edit_tool_diffs(item) {
            edits.extend(diffs);
        }
    }
    let files = candidates::prioritized_files(
        &workspace,
        edits.iter().map(|d| {
            (
                d.path.as_str(),
                d.status == EditFileStatus::Deleted,
                d.removed,
            )
        }),
    );
    if files.is_empty() {
        return Ok(None);
    }
    let root = git::worktree_root(&workspace);
    let relative = workspace.strip_prefix(&root).map_err(|_| stale())?;
    let cancel = AtomicBool::new(false);
    for file in files.iter().take(5) {
        let path = relative
            .join(file)
            .to_str()
            .ok_or_else(stale)?
            .replace('\\', "/");
        let diff = git::automatic_review_diff(&workspace, &path, &cancel)
            .map_err(|err| err.to_string())?;
        if diff.patch.is_empty() {
            continue;
        }
        if !diff.notes.is_empty() {
            return Err(label("review.patch_limit").into());
        }
        let mut review = Review::capture(
            Target {
                workspace: workspace.clone(),
                path: path.clone(),
                source: "working-tree:All".into(),
            },
            &diff.patch,
        )?;
        // Keep automatic requests scoped to this conversation: never attach other runs from the project ledger.
        let (evidence, _) = Evidence::capture(
            review.target.clone(),
            review.fingerprint.clone(),
            Some(&source),
            &tasks,
            Some(CodeQuery::Automatic),
            evidence::now(),
            &Default::default(),
        )?;
        let rechecked =
            git::automatic_review_diff(&workspace, &path, &cancel).map_err(|e| e.to_string())?;
        if diff != rechecked {
            return Err(stale());
        }
        let observed = evidence::Checked {
            patch: Ok(review.fingerprint.clone()),
            worktree: None,
        };
        let checked_at = evidence::now();
        review.check.result = Some(observed.patch.clone());
        review.check.checked_at = checked_at;
        let (evidence, context) = evidence.with_prepared_check(
            PreparedCheck {
                checked_at,
                observed,
            },
            &tasks,
        )?;
        let notes = conduit::i18n::format(
            "workflow.trace_notes",
            &[
                ("count", files.len().saturating_sub(1).to_string()),
                (
                    "request",
                    serde_json::to_string(&source.messages[start].text).unwrap_or_default(),
                ),
            ],
        );
        let prompt = patch_prompt(&review, notes, String::new());
        review.evidence = Some(Arc::new(evidence));
        review.brief = Some(Brief::new(format!("{prompt}\n\n{context}")));
        return Ok(Some(review));
    }
    Ok(None)
}

impl ConduitApp {
    pub(in crate::app) fn automatic_review(&self, id: u64) -> Option<&Review> {
        self.store
            .reviews
            .ai
            .iter()
            .find(|r| r.automatic_rule.is_some() && r.session == id)
    }

    fn review_source(
        &self,
        id: u64,
        workspace: &Path,
        reviewer: Provider,
    ) -> Option<&SessionRecord> {
        if !self.writable
            || self.closing
            || self.updater.preparing()
            || !self.store.cli.enabled(reviewer)
            || self.session_busy(id)
            || self.queued_messages.contains_key(&id)
            || self.store.design.conversation_owner(id).is_some()
            || self
                .store
                .scheduler
                .runs
                .iter()
                .any(|r| r.session == Some(id))
            || self.store.reviews.ai.iter().any(|r| r.session == id)
        {
            return None;
        }
        self.store
            .workspaces
            .iter()
            .find(|w| w.path == workspace)?
            .sessions
            .iter()
            .find(|s| {
                s.id == id
                    && s.provider != reviewer
                    && !s.is_subagent
                    && !s.archived
                    && !s.interrupted
                    && s.transcript.loaded
            })
    }

    pub(in crate::app) fn schedule_turn_review(
        &mut self,
        id: u64,
        prefix: &str,
        cx: &mut Context<Self>,
    ) {
        if self.store.workflow.review_rules.is_empty() {
            return;
        }
        let Some((index, _)) = self.session_control.locate(&self.store.workspaces, id) else {
            return;
        };
        let workspace = self.store.workspaces[index].path.clone();
        let Some(&rule) = self.store.workflow.review_rules.get(&workspace) else {
            return;
        };
        let Some(source) = self.review_source(id, &workspace, rule.0) else {
            return;
        };
        let Some(start) = source
            .messages
            .iter()
            .rposition(|m| m.kind == ItemKind::User)
        else {
            return;
        };
        let turn = &source.messages[start..];
        if turn[0].key != format!("{prefix}-user")
            || !turn
                .iter()
                .any(|m| m.kind == ItemKind::Tool && tool_succeeded(m))
            || turn.iter().any(|m| m.kind == ItemKind::Error)
        {
            return;
        }
        let tasks = self
            .store
            .workflow
            .tasks
            .iter()
            .filter(|t| t.workspace == workspace && !t.archived && t.sessions.contains(&id))
            .cloned()
            .collect();
        let source = source.clone();
        let messages = turn.to_vec();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { prepare(workspace, source, start, tasks) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let result = result.and_then(|report| match report {
                    Some(report) => app.launch_turn_review(report, rule, &messages, cx),
                    None => Ok(()),
                });
                if let Err(error) = result
                    && !app.closing
                    && let Some(target) = app.session_notice_target(id)
                {
                    app.notify_user(
                        Notice::new(
                            NoticeSource::Session,
                            NoticeLevel::Warning,
                            label("workflow.auto_skipped"),
                            error,
                        )
                        .target(target)
                        .presentation(NoticePresentation::History),
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    fn valid_turn_review(
        &self,
        review: &Review,
        rule: (Provider, u64),
    ) -> Result<&SessionRecord, String> {
        let workspace = &review.target.workspace;
        if self.store.workflow.review_rules.get(workspace) != Some(&rule) {
            return Err(stale());
        }
        let evidence = review.evidence.as_ref().ok_or_else(stale)?;
        let source = self
            .review_source(
                evidence.binding.source.as_ref().ok_or_else(stale)?.session,
                workspace,
                rule.0,
            )
            .ok_or_else(stale)?;
        if evidence.context_status(Some(source), &self.store.workflow.tasks) != Freshness::Matches {
            return Err(stale());
        }
        Ok(source)
    }

    pub(in crate::app) fn check_automatic_review(&self, id: u64, key: &str) -> Result<(), String> {
        let review = self
            .automatic_review(id)
            .filter(|r| r.key == key)
            .ok_or_else(stale)?;
        let reviewer = review.reviewer.as_ref().ok_or_else(stale)?;
        let session = self.session(id).ok_or_else(stale)?;
        if session.archived
            || session.created_at != review.session_created_at
            || session.provider != reviewer.provider
            || session.permission != PermissionLevel::ReadOnly
            || session.channel != ModelChannel::Cli
            || session.messages.len() != 1
            || review.request_fingerprint.as_ref()
                != Some(&review::fingerprint(&session.messages[0].text))
        {
            return Err(stale());
        }
        self.valid_turn_review(
            review,
            (reviewer.provider, review.automatic_rule.ok_or_else(stale)?),
        )?;
        Ok(())
    }

    fn launch_turn_review(
        &mut self,
        mut report: Review,
        rule: (Provider, u64),
        messages: &[ChatItem],
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let source = self.valid_turn_review(&report, rule)?;
        if messages.is_empty()
            || messages.len() > source.messages.len()
            || !source.messages[source.messages.len() - messages.len()..]
                .iter()
                .zip(messages)
                .all(|(a, b)| a.identity().ptr_eq(&b.identity()))
        {
            return Err(stale());
        }
        let user = &messages[0].key;
        if self.store.reviews.ai.iter().any(|r| {
            r.automatic_rule.is_some()
                && r.target.workspace == report.target.workspace
                && r.fingerprint == report.fingerprint
                && r.target.path == report.target.path
                && r.reviewer.as_ref().is_some_and(|v| v.provider == rule.0)
                && r.evidence
                    .as_ref()
                    .and_then(|e| e.binding.source.as_ref())
                    .is_some_and(|s| {
                        s.session == source.id
                            && s.created_at == source.created_at
                            && s.boundary.as_ref().and_then(|b| b.user_message.as_ref())
                                == Some(user)
                    })
        }) {
            return Ok(());
        }
        let brief = report
            .brief
            .as_ref()
            .filter(|b| b.valid())
            .ok_or_else(stale)?;
        let prompt = format!("{}\n\n{}", brief.text, report.instructions());
        if prompt.len() > review::MAX_FEEDBACK_BYTES {
            return Err(label("review.evidence_limit").into());
        }
        let workspace = report.target.workspace.clone();
        let index = self
            .store
            .workspaces
            .iter()
            .position(|w| w.path == workspace)
            .ok_or_else(stale)?;
        let mut session = self.prepare_session_with_defaults(rule.0, false);
        ComposerSelection::new(rule.0).apply(&mut session);
        session.permission = PermissionLevel::ReadOnly;
        let id = session.id;
        report.session = id;
        report.session_created_at = session.created_at;
        report.automatic_rule = Some(rule.1);
        report.request_fingerprint = Some(review::fingerprint(&prompt));
        report.reviewer = Some(Reviewer {
            provider: rule.0,
            model: None,
        });
        self.store.reviews.can_capture_ai(report.storage_bytes())?;
        self.next_id += 1;
        self.store.workspaces[index].sessions.insert(0, session);
        self.store.reviews.ai.push(report);
        if let Err(error) = self.start_turn(index, Some(id), rule.0, prompt, true, cx) {
            self.store.reviews.ai.retain(|r| r.session != id);
            self.store.workspaces[index].sessions.retain(|s| s.id != id);
            return Err(error);
        }
        self.sidebar.invalidate_workspace(&workspace);
        cx.notify();
        Ok(())
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
