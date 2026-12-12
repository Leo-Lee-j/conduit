//! Display rows are independent of transcript positions: a collapsed group is one row.
use super::super::*;
use std::sync::Weak;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) struct Group {
    pub start: usize,
    pub end: usize,
    pub count: usize,
    pub failures: usize,
    pub running: bool,
    pub replied: bool,
    pub expanded: bool,
    /// Edit runs stay in one display row even while their diff is expanded.
    pub edits: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Shape {
    empty: bool,
    activity: bool,
    edit: bool,
    running: bool,
    failed: bool,
    user: bool,
    reply: bool,
}
struct Entry {
    identity: Weak<crate::domain::ChatItemData>,
    key: String,
    shape: Shape,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct Row {
    pub message: usize,
    pub key: String,
    pub group: Option<Group>,
}
#[derive(Default)]
pub(in crate::app) struct Rows {
    session: Option<u64>,
    provider: Option<Provider>,
    visibility: super::Visibility,
    entries: Vec<Entry>,
    expansion: HashMap<String, bool>,
    pub rows: Vec<Row>,
    pub revision: std::cell::Cell<u64>,
    pub mapping_revision: u64,
    #[cfg(test)]
    pub classifications: usize,
}
impl Rows {
    pub fn invalidate(&self) {
        self.revision.set(self.revision.get().wrapping_add(1));
    }
    pub fn message(&self, row: usize) -> usize {
        self.rows
            .get(row)
            .map_or(self.entries.len(), |row| row.message)
    }
    pub fn row(&self, message: usize) -> Option<usize> {
        (!self.rows.is_empty()).then(|| {
            self.rows
                .partition_point(|row| row.message <= message)
                .saturating_sub(1)
        })
    }
    pub fn group(&self, message: usize) -> Option<Group> {
        self.row(message).and_then(|row| self.rows[row].group)
    }
    /// First display row of the user turn containing `message`, or of the last
    /// turn when `message` is `None`. Groups, reply availability and footers
    /// never cross a user message, so layout changes inside a turn cannot
    /// reach rows before it. Falls back to row 0 when no user message exists.
    pub fn turn_start_row(&self, message: Option<usize>) -> usize {
        let end = message.map_or(self.entries.len(), |message| {
            (message + 1).min(self.entries.len())
        });
        self.entries[..end]
            .iter()
            .rposition(|entry| entry.shape.user)
            .and_then(|user| self.row(user))
            .unwrap_or(0)
    }
    pub fn refresh(
        &mut self,
        session: Option<&SessionRecord>,
        expansion: &HashMap<(u64, String), bool>,
        visibility: super::Visibility,
    ) -> Option<Vec<Row>> {
        let id = session.map(|session| session.id);
        let provider = session.map(|session| session.provider);
        let mut previous = None;
        if self.session != id || self.provider != provider {
            previous = Some(std::mem::take(&mut self.rows));
            *self = Self {
                session: id,
                provider,
                revision: std::cell::Cell::new(self.revision.get().wrapping_add(1)),
                mapping_revision: self.mapping_revision.wrapping_add(1),
                ..Default::default()
            };
        }
        let visibility_changed = self.visibility != visibility;
        self.visibility = visibility;
        let Some(session) = session else {
            return previous;
        };
        let expansion: HashMap<_, _> = expansion
            .iter()
            .filter(|((owner, _), _)| *owner == session.id)
            .map(|((_, key), expanded)| (key.clone(), *expanded))
            .collect();
        let mut rebuild = visibility_changed
            || self.entries.len() != session.messages.len()
            || self.expansion != expansion;
        if rebuild {
            self.invalidate();
        }
        self.entries.truncate(session.messages.len());
        for (index, item) in session.messages.iter().enumerate() {
            let identity = item.identity();
            let recovered_error =
                item.kind == ItemKind::Error && crate::failure::recovered(&session.messages, index);
            if self.entries.get(index).is_some_and(|entry| {
                !visibility_changed
                    && entry.identity.ptr_eq(&identity)
                    && (item.kind != ItemKind::Error || entry.shape.empty == recovered_error)
            }) {
                continue;
            }
            self.invalidate();
            #[cfg(test)]
            {
                self.classifications += 1;
            }
            let visible = visibility.includes(item, session.provider)
                && !(item.kind == ItemKind::Notice
                    && item.key.starts_with("session-notice:codex:mcp:"))
                && !recovered_error;
            let shape = Shape {
                empty: !visible,
                activity: visible && visibility.tools && is_groupable_activity(item),
                edit: visible
                    && item.kind == ItemKind::Tool
                    && is_tool_edit(item)
                    && item.approval.as_ref().is_none_or(|approval| {
                        approval.status == crate::message_status::ApprovalStatus::Allowed
                    }),
                running: tool_running(item),
                failed: matches!(item.kind, ItemKind::Tool | ItemKind::Reasoning)
                    && tool_failed(item),
                user: item.kind == ItemKind::User,
                reply: visible && item.kind == ItemKind::Assistant,
            };
            // A replaced item may keep its shape but have a different stable key.
            rebuild |= self
                .entries
                .get(index)
                .is_none_or(|entry| entry.shape != shape)
                || self
                    .entries
                    .get(index)
                    .is_some_and(|entry| entry.key != item.key);
            let entry = Entry {
                identity,
                key: item.key.clone(),
                shape,
            };
            if index < self.entries.len() {
                self.entries[index] = entry;
            } else {
                self.entries.push(entry);
            }
        }
        if !rebuild {
            return previous;
        }
        self.expansion = expansion;
        let old = std::mem::take(&mut self.rows);
        if previous.is_none() {
            previous = Some(old);
        }
        // Compute reply availability once, without crossing a user-turn boundary.
        let mut replies = vec![false; self.entries.len() + 1];
        let mut replied = false;
        for (index, entry) in self.entries.iter().enumerate().rev() {
            if entry.shape.user {
                replied = false;
            }
            replies[index] = replied;
            replied |= entry.shape.reply;
        }
        let mut index = 0;
        while index < self.entries.len() {
            let shape = self.entries[index].shape;
            if shape.empty {
                index += 1;
                continue;
            }
            if shape.edit {
                let start = index;
                let mut group = Group {
                    start,
                    edits: true,
                    ..Default::default()
                };
                while index < self.entries.len() {
                    let shape = self.entries[index].shape;
                    if !shape.edit && !shape.empty {
                        break;
                    }
                    if shape.edit {
                        group.count += 1;
                        group.failures += usize::from(shape.failed);
                        group.running |= shape.running;
                        group.end = index + 1;
                    }
                    index += 1;
                }
                self.rows.push(Row {
                    message: start,
                    key: session.messages[start].key.clone(),
                    group: Some(group),
                });
                continue;
            }
            if !shape.activity {
                self.rows.push(Row {
                    message: index,
                    key: session.messages[index].key.clone(),
                    group: None,
                });
                index += 1;
                continue;
            }
            let start = index;
            let mut group = Group {
                start,
                ..Default::default()
            };
            while index < self.entries.len() {
                let shape = self.entries[index].shape;
                if !shape.activity && !shape.empty {
                    break;
                }
                if shape.activity {
                    group.count += 1;
                    group.failures += usize::from(shape.failed);
                    group.running |= shape.running;
                    group.end = index + 1;
                }
                index += 1;
            }
            // replies[end - 1] includes a following assistant but never a later user turn.
            group.replied = replies[group.end - 1];
            // Automatic defaults never override a user's explicit disclosure choice.
            group.expanded = self
                .expansion
                .get(&session.messages[start].key)
                .copied()
                .unwrap_or(group.running || !group.replied);
            if group.expanded {
                for message in start..group.end {
                    if self.entries[message].shape.empty {
                        continue;
                    }
                    self.rows.push(Row {
                        message,
                        key: session.messages[message].key.clone(),
                        group: Some(group),
                    });
                }
            } else {
                self.rows.push(Row {
                    message: start,
                    key: session.messages[start].key.clone(),
                    group: Some(group),
                });
            }
        }
        if previous.as_ref().is_some_and(|old| {
            old.len() != self.rows.len()
                || old
                    .iter()
                    .zip(&self.rows)
                    .any(|(a, b)| a.message != b.message || a.key != b.key)
        }) {
            self.mapping_revision = self.mapping_revision.wrapping_add(1);
        }
        previous
    }
}

impl ConduitApp {
    pub(in crate::app) fn sync_chat_rows(&mut self) {
        let top = self.scroll.logical_scroll_top();
        let anchor = self
            .chat_rows
            .rows
            .get(top.item_ix)
            .map(|row| row.key.clone());
        let anchor_message = self.chat_rows.message(top.item_ix);
        let session = self
            .selected_session
            .and_then(|id| self.session_control.locate(&self.store.workspaces, id))
            .map(|(w, s)| &self.store.workspaces[w].sessions[s]);
        let old = self.chat_rows.refresh(
            session,
            &self.tool_group_expansion,
            super::Visibility::from(&self.store.ui),
        );
        let rows = &self.chat_rows.rows;
        if self.timeline_session != self.selected_session {
            self.scroll.reset(rows.len());
            self.timeline_session = self.selected_session;
        } else if let Some(old) = old
            && old != *rows
        {
            let prefix = old.iter().zip(rows).take_while(|(a, b)| a == b).count();
            let suffix = old[prefix..]
                .iter()
                .rev()
                .zip(rows[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            self.scroll
                .splice(prefix..old.len() - suffix, rows.len() - prefix - suffix);
            if !self.at_bottom
                && let Some(anchor) = anchor
            {
                let row = rows
                    .iter()
                    .position(|row| row.key == anchor)
                    .or_else(|| self.chat_rows.row(anchor_message));
                if let Some(row) = row {
                    self.scroll.scroll_to(ListOffset {
                        item_ix: row,
                        offset_in_item: top.offset_in_item,
                    });
                }
            }
        }
        if self.at_bottom || self.pending_message_jump.is_some() {
            self.restore_reading_position = false;
        }
        if self.restore_reading_position && !self.chat_rows.rows.is_empty() {
            if let Some((key, offset, _)) = self
                .selected_session
                .and_then(|id| self.reading_positions.get(&id))
            {
                let row = self
                    .chat_rows
                    .rows
                    .iter()
                    .position(|row| row.key == *key)
                    .or_else(|| {
                        self.selected_session
                            .and_then(|id| self.session(id))
                            .and_then(|session| {
                                session.messages.iter().position(|item| item.key == *key)
                            })
                            .and_then(|message| self.chat_rows.row(message))
                    });
                if let Some(row) = row {
                    self.scroll.scroll_to(ListOffset {
                        item_ix: row,
                        offset_in_item: *offset,
                    });
                }
            }
            self.restore_reading_position = false;
        }
    }
    pub(in crate::app) fn remeasure_message(&self, index: usize) {
        // Async tool analysis and expansion can change layout without replacing a message.
        self.chat_rows.invalidate();
        if let Some(row) = self.chat_rows.row(index)
            && row < self.scroll.item_count()
        {
            self.scroll.remeasure_items(row..row + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "ui-tests")]
    use super::ChatItem;

    fn edit(index: usize, title: &str) -> super::ChatItem {
        serde_json::from_value(serde_json::json!({
            "key": format!("edit-{index}"), "kind": "Tool", "text": title,
            "input": serde_json::json!({
                "file_path": format!("src/file-{}.rs", index % 2),
                "old_string": format!("before-{index}"), "new_string": format!("after-{index}")
            }).to_string(), "status": "completed"
        }))
        .unwrap()
    }

    #[test]
    fn consecutive_edits_share_one_row_across_streaming_and_history_reload() {
        let mut session = crate::app::tests::session();
        session.messages = (0..16).map(|index| edit(index, "Edit")).collect();
        session.messages.insert(
            3,
            serde_json::from_value(serde_json::json!({
                "key": "placeholder", "kind": "Assistant", "text": ""
            }))
            .unwrap(),
        );
        let mut rows = super::Rows::default();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(rows.rows.len(), 1);
        let group = rows.group(16).unwrap();
        assert!(group.edits);
        assert_eq!((group.start, group.end, group.count), (0, 17, 16));
        assert_eq!(rows.row(16), Some(0));

        let classifications = rows.classifications;
        let revision = rows.revision.get();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(rows.classifications, classifications);
        assert_eq!(rows.revision.get(), revision);

        let mut next = edit(16, "Write");
        next.status = "running".into();
        session.messages.push(next);
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(rows.rows.len(), 1);
        assert_eq!(rows.group(17).unwrap().count, 17);
        assert!(rows.group(0).unwrap().running);
        session.messages[17].status = "completed".into();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert!(!rows.group(0).unwrap().running);

        let saved = serde_json::to_string(&session).unwrap();
        session = serde_json::from_str(&saved).unwrap();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(rows.rows.len(), 1);
        assert_eq!(rows.group(17).unwrap().count, 17);
        assert_eq!(session.messages.len(), 18);
    }

    #[test]
    fn edit_runs_stop_at_visible_messages_other_tools_and_approval_requests() {
        use crate::message_status::ApprovalStatus;
        let mut session = crate::app::tests::session();
        for (kind, text) in [
            ("Assistant", "Review this"),
            ("Reasoning", "Check this"),
            ("User", "Next turn"),
            ("Tool", "Read"),
        ] {
            session.messages = vec![
                edit(0, "Edit"),
                edit(1, "Write"),
                serde_json::from_value(serde_json::json!({
                    "key": "boundary", "kind": kind, "text": text
                }))
                .unwrap(),
                edit(2, "Edit"),
                edit(3, "MultiEdit"),
            ];
            let mut rows = super::Rows::default();
            rows.refresh(Some(&session), &Default::default(), Default::default());
            assert_eq!(rows.rows.len(), 3, "{kind}");
            assert_eq!(rows.group(0).unwrap().end, 2);
            assert_eq!(rows.group(4).unwrap().start, 3);
        }
        session.messages = vec![edit(0, "Edit"), edit(1, "Write"), edit(2, "Edit")];
        session.messages[1].approval = Some(
            serde_json::from_value(serde_json::json!({
                "request": "edit-1", "status": ""
            }))
            .unwrap(),
        );
        for status in [
            ApprovalStatus::Waiting,
            ApprovalStatus::Denied,
            ApprovalStatus::Interrupted,
        ] {
            session.messages[1].approval.as_mut().unwrap().status = status;
            let mut rows = super::Rows::default();
            rows.refresh(Some(&session), &Default::default(), Default::default());
            assert_eq!(rows.rows.len(), 3);
            assert!(rows.group(1).is_none());
        }
        session.messages[1].approval.as_mut().unwrap().status = ApprovalStatus::Allowed;
        let mut rows = super::Rows::default();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(rows.rows.len(), 1);
        assert_eq!(rows.group(0).unwrap().count, 3);
    }

    #[test]
    fn recovered_error_cards_disappear_when_the_same_turn_resumes() {
        let mut session = crate::app::tests::session();
        session.messages = serde_json::from_value(serde_json::json!([
            {"key":"user", "kind":"User", "text":"hello"},
            {"key":"error", "kind":"Error", "text":"Connection interrupted", "detail":"original diagnostic"}
        ])).unwrap();
        let mut rows = super::Rows::default();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(
            rows.rows.iter().map(|row| row.message).collect::<Vec<_>>(),
            vec![0, 1]
        );

        session.messages.push(
            serde_json::from_value(serde_json::json!({
                "key":"reply", "kind":"Assistant", "text":"The connection is back"
            }))
            .unwrap(),
        );
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(
            rows.rows.iter().map(|row| row.message).collect::<Vec<_>>(),
            vec![0, 2]
        );
        assert_eq!(session.messages[1].detail, "original diagnostic");
    }

    #[test]
    fn restored_mcp_notices_have_no_rows_and_preserve_message_indices() {
        let mut session = crate::app::tests::session();
        session.messages = serde_json::from_value(serde_json::json!([
            {"key":"user", "kind":"User", "text":"hello"},
            {"key":"session-notice:codex:mcp:vibedesign", "kind":"Notice", "text":"MCP server failed: vibedesign"},
            {"key":"session-notice:codex:mcp:context7", "kind":"Notice", "text":"context7 requires sign-in"},
            {"key":"session-notice:codex:configWarning:test", "kind":"Notice", "text":"Check configuration"},
            {"key":"reply", "kind":"Assistant", "text":"MCP server failed: quoted in an answer"},
            {"key":"error", "kind":"Error", "text":"Request failed"}
        ])).unwrap();
        let mut rows = super::Rows::default();
        for restored in [false, true] {
            if restored {
                session = serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
            }
            rows.refresh(Some(&session), &Default::default(), Default::default());
            assert_eq!(
                rows.rows.iter().map(|row| row.message).collect::<Vec<_>>(),
                vec![0, 3, 4, 5]
            );
            assert_eq!(session.messages.len(), 6);
        }
    }

    #[test]
    fn reasoning_summaries_and_bodies_share_visible_rows() {
        use crate::app::Provider;
        let mut session = crate::app::tests::session();
        session.messages = serde_json::from_value(serde_json::json!([
            {"key":"summary", "kind":"Reasoning", "text":"Summary paragraphs", "reasoning_summary":true},
            {"key":"legacy", "kind":"Reasoning", "text":"Legacy thinking"},
            {"key":"body", "kind":"Reasoning", "text":"Thinking body", "reasoning_summary":false},
            {"key":"empty", "kind":"Reasoning", "text":" ", "reasoning_summary":false},
            {"key":"empty-reply", "kind":"Assistant", "text":"\u{200b}"},
            {"key":"reply", "kind":"Assistant", "text":"Answer"}
        ])).unwrap();
        let mut rows = super::Rows::default();
        for provider in Provider::ALL {
            session.provider = provider;
            rows.refresh(Some(&session), &Default::default(), Default::default());
            let visible: Vec<_> = rows.rows.iter().map(|row| row.message).collect();
            assert_eq!(visible, vec![0, 1, 2, 5]);
        }
        session.provider = Provider::Codex;
        rows.refresh(Some(&session), &Default::default(), Default::default());
        session.messages[0].reasoning_summary = Some(false);
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(rows.rows[0].message, 0);
        session.messages[0].text.clear();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(rows.rows[0].message, 1);
        let saved = serde_json::to_string(&session.messages).unwrap();
        session.messages = serde_json::from_str(&saved).unwrap();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(
            rows.rows.iter().map(|row| row.message).collect::<Vec<_>>(),
            vec![1, 2, 5]
        );
    }

    #[test]
    fn chat_visibility_preserves_history_and_required_interaction() {
        use crate::app::{Provider, chat::Visibility};
        let mut session = crate::app::tests::session();
        session.messages = serde_json::from_value(serde_json::json!([
            {"key":"user", "kind":"User", "text":"Task"},
            {"key":"read", "kind":"Tool", "text":"Read", "status":"completed"},
            {"key":"summary", "kind":"Reasoning", "text":"Summary", "reasoning_summary":true},
            {"key":"edit", "kind":"Tool", "text":"Edit", "status":"completed"},
            {"key":"write", "kind":"Tool", "text":"Write", "status":"completed"},
            {"key":"body", "kind":"Reasoning", "text":"Published thinking", "reasoning_summary":false},
            {"key":"reply", "kind":"Assistant", "text":"Answer"},
            {"key":"approval", "kind":"Tool", "text":"Edit", "approval":{"request":"pending", "status":"等待中"}},
            {"key":"failed", "kind":"Tool", "text":"Read", "status":"failed"},
            {"key":"question", "kind":"Tool", "text":"AskUserQuestion", "approval":{
                "request":"question", "status":"已回答", "questions":[{
                    "id":"q", "header":"Choice", "question":"Which?", "options":[],
                    "multiple":false, "secret":false, "selected":[], "answers":["A"]
                }]
            }},
            {"key":"failed-edit", "kind":"Tool", "text":"Edit", "status":"failed"},
            {"key":"exit-error", "kind":"Tool", "text":"Bash", "detail":"{\"exitCode\":1}"},
            {"key":"denied", "kind":"Tool", "text":"Write", "approval":{"request":"denied", "status":"已拒绝"}}
        ])).unwrap();
        let original = serde_json::to_value(&session.messages).unwrap();
        let cases: &[(bool, bool, &[usize])] = &[
            (true, true, &[0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12]),
            (false, true, &[0, 2, 3, 5, 6, 7, 9]),
            (true, false, &[0, 1, 3, 6, 7, 8, 9, 10, 11, 12]),
            (false, false, &[0, 3, 6, 7, 9]),
            (true, true, &[0, 1, 2, 3, 5, 6, 7, 8, 9, 10, 11, 12]),
        ];
        let mut rows = super::Rows::default();
        for provider in Provider::ALL {
            session.provider = provider;
            for &(tools, reasoning, expected) in cases {
                rows.refresh(
                    Some(&session),
                    &Default::default(),
                    Visibility { tools, reasoning },
                );
                assert_eq!(
                    rows.rows.iter().map(|row| row.message).collect::<Vec<_>>(),
                    expected,
                    "{provider:?}: tools={tools}, reasoning={reasoning}",
                );
                assert_eq!(serde_json::to_value(&session.messages).unwrap(), original);
                if !tools {
                    assert!(
                        rows.group(3).is_some_and(|group| group.edits),
                        "edit cards stay visible when tool-call records are hidden"
                    );
                    for index in [7, 9] {
                        assert!(
                            rows.group(index).is_none(),
                            "required records stay separate"
                        );
                    }
                }
            }
        }
        let hidden = Visibility {
            tools: false,
            reasoning: false,
        };
        rows.refresh(Some(&session), &Default::default(), hidden);
        session.messages[2].text.push_str(" streamed update");
        session.messages.push(edit(13, "Write"));
        rows.refresh(Some(&session), &Default::default(), hidden);
        assert_eq!(
            rows.rows.iter().map(|row| row.message).collect::<Vec<_>>(),
            [0, 3, 6, 7, 9, 13],
            "tool and reasoning records stay hidden while edit cards remain visible",
        );
        let saved = serde_json::to_string(&session.messages).unwrap();
        session.messages = serde_json::from_str(&saved).unwrap();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert!(rows.rows.iter().any(|row| row.message == 2));
        for index in [8, 10, 11, 12, 13] {
            assert!(rows.rows.iter().any(|row| row.message == index));
        }
        assert_eq!(serde_json::to_string(&session.messages).unwrap(), saved);
    }

    #[test]
    fn reasoning_heading_rows_follow_streamed_body_and_final_snapshot() {
        use crate::app::Provider;
        let mut session = crate::app::tests::session();
        session.provider = Provider::Codex;
        session.messages = serde_json::from_value(serde_json::json!([
            {"key":"stream", "kind":"Reasoning", "text":"**", "reasoning_summary":true, "status":"running"},
            {"key":"legacy", "kind":"Reasoning", "text":"**Inspect files**\n\n**Check tests**\n**Finish**", "status":"completed"},
            {"key":"published", "kind":"Reasoning", "text":"**Published content**", "reasoning_summary":false, "status":"completed"},
            {"key":"reply", "kind":"Assistant", "text":"Answer"}
        ])).unwrap();
        let mut rows = super::Rows::default();
        let visible =
            |rows: &super::Rows| rows.rows.iter().map(|row| row.message).collect::<Vec<_>>();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(visible(&rows), [2, 3]);
        session.messages[0]
            .text
            .push_str("Inspect files**\n\n**Check tests**");
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(visible(&rows), [2, 3]);

        let revision = rows.mapping_revision;
        session.messages[0].text.push_str("\n\nRead.");
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(visible(&rows), [0, 2, 3]);
        assert_ne!(rows.mapping_revision, revision);

        // The authoritative completion can shrink back to headings. No stale
        // visible row should survive either that snapshot or a history reload.
        session.messages[0].text = "**Inspect files**\n\n**Check tests**".into();
        session.messages[0].status = "completed".into();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(visible(&rows), [2, 3]);
        let saved = serde_json::to_string(&session.messages).unwrap();
        session.messages = serde_json::from_str(&saved).unwrap();
        rows.refresh(Some(&session), &Default::default(), Default::default());
        assert_eq!(visible(&rows), [2, 3]);
        assert_eq!(
            session.messages.len(),
            4,
            "display filtering must preserve history"
        );
    }

    #[cfg(feature = "ui-tests")]
    fn message(index: usize, kind: &str, text: &str) -> ChatItem {
        serde_json::from_value(serde_json::json!({
            "key":format!("m-{index}"),"kind":kind,"text":text,"status":"已完成",
            "detail":"{\"acpKind\":\"execute\",\"exitCode\":0}"
        }))
        .unwrap()
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn session_switch_restores_stable_reading_anchor_and_bottom_preference(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = crate::app::queue::tests::fixture(cx, "reading-anchor");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.session_mut(1).unwrap().messages =
                    (0..120).map(|i| message(i, "User", "history")).collect();
                app.session_mut(2).unwrap().messages = (0..20)
                    .map(|i| message(i, "User", "other history"))
                    .collect();
                app.sync_chat_rows();
                app.at_bottom = false;
                app.scroll.scroll_to(super::ListOffset {
                    item_ix: 40,
                    offset_in_item: super::px(7.),
                });
                for _ in 0..10 {
                    app.switch(1, Some(2), window, cx);
                    app.sync_chat_rows();
                    assert!(app.at_bottom);
                    app.switch(0, Some(1), window, cx);
                    app.sync_chat_rows();
                    let top = app.scroll.logical_scroll_top();
                    assert_eq!(app.chat_rows.rows[top.item_ix].key, "m-40");
                    assert_eq!(top.offset_in_item, super::px(7.));
                    assert!(!app.at_bottom);
                }
                app.switch(1, Some(2), window, cx);
                app.sync_chat_rows();
                app.session_mut(1)
                    .unwrap()
                    .messages
                    .insert(0, message(999, "User", "inserted"));
                app.switch(0, Some(1), window, cx);
                app.sync_chat_rows();
                assert_eq!(
                    app.chat_rows.rows[app.scroll.logical_scroll_top().item_ix].key,
                    "m-40"
                );
                app.jump_to_message(1, "m-80", cx);
                app.sync_chat_rows();
                assert_eq!(
                    app.chat_rows.rows[app.scroll.logical_scroll_top().item_ix].key,
                    "m-80"
                );
            })
        });
    }
}
