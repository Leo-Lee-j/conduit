//! In-memory copies of remote sessions, rendered by the desktop chat rows.
//!
//! Mirrors live outside the store: they are never persisted, listed, counted
//! or run locally. Only ID lookups (`session` / `session_mut`) reach them, via
//! IDs at or above [`crate::app::REMOTE_MIRROR_BASE`].
use super::*;
use crate::domain::{ChatItem, ItemKind, SessionRecord};

pub(in crate::app) struct Mirror {
    pub(in crate::app) record: SessionRecord,
    /// History revision last copied; `None` until the first sync.
    revision: Option<u64>,
    /// Unchanged entries keep their item so cached chat rows stay valid.
    cache: HashMap<String, (Value, ChatItem)>,
}

impl Mirror {
    pub(super) fn new(id: u64) -> Self {
        let record = serde_json::from_value(serde_json::json!({
            "id": id, "provider": "Claude", "created_at": 0, "exit_code": null
        }))
        .expect("minimal session record");
        Self {
            record,
            revision: None,
            cache: HashMap::new(),
        }
    }

    /// Copies the reader's session metadata and history. Returns whether the
    /// visible transcript changed.
    pub(super) fn sync(&mut self, revision: u64, session: &Value, items: &[Value]) -> bool {
        if let Some(provider) = session["engine"].as_str().and_then(provider_from_engine) {
            self.record.provider = provider;
        }
        self.record.title = session["title"].as_str().unwrap_or_default().to_owned();
        self.record.model = session["model"].as_str().map(str::to_owned);
        self.record.created_at = session["created_at"].as_u64().unwrap_or(0);
        if self.revision == Some(revision) {
            return false;
        }
        self.revision = Some(revision);
        let mut cache = HashMap::with_capacity(items.len());
        let mut messages = Vec::with_capacity(items.len());
        for entry in items {
            let Some(key) = entry["id"].as_str() else {
                continue;
            };
            let item = match self.cache.remove(key) {
                Some((previous, item)) if previous == *entry => item,
                previous => match mirror_item(entry, previous.map(|(_, item)| item)) {
                    Some(item) => item,
                    None => continue,
                },
            };
            cache.insert(key.to_owned(), (entry.clone(), item.clone()));
            messages.push(item);
        }
        self.cache = cache;
        self.record.messages = messages;
        true
    }
}

fn provider_from_engine(engine: &str) -> Option<Provider> {
    Provider::ALL
        .into_iter()
        .find(|provider| format!("{provider:?}").eq_ignore_ascii_case(engine))
}

/// Full-mode entries carry the whole item. Live stream updates and older hosts
/// send previews only; a live update keeps the previous item's metadata.
fn mirror_item(entry: &Value, previous: Option<ChatItem>) -> Option<ChatItem> {
    if let Some(item) = entry.get("item") {
        let item: ChatItem = serde_json::from_value(item.clone()).ok()?;
        return (item.key == entry["id"]).then_some(item);
    }
    let text = entry["text_preview"].as_str()?.to_owned();
    // Only streamed replies arrive as previews of an existing full item.
    if entry["kind"] == "assistant"
        && let Some(mut item) = previous.filter(|item| item.kind == ItemKind::Assistant)
    {
        item.text = text;
        return Some(item);
    }
    let kind = match entry["kind"].as_str()? {
        "user" => ItemKind::User,
        "assistant" => ItemKind::Assistant,
        "reasoning" => ItemKind::Reasoning,
        "notice" => ItemKind::Notice,
        "error" => ItemKind::Error,
        "tool" => ItemKind::Tool,
        _ => return None,
    };
    let mut item: ChatItem = serde_json::from_value(serde_json::json!({
        "key": entry["id"], "kind": kind, "text": text,
        "created_at": entry["created_at"].as_u64().unwrap_or(0),
    }))
    .ok()?;
    if kind == ItemKind::Tool {
        item.input = entry["tool"]["input"]["text"]
            .as_str()
            .unwrap_or_default()
            .into();
        item.detail = entry["tool"]["output"]["text"]
            .as_str()
            .unwrap_or_default()
            .into();
        item.status = entry["tool"]["status"].as_str().unwrap_or_default().into();
    }
    Some(item)
}

impl ConduitApp {
    pub(in crate::app) fn remote_mirror(&self, id: u64) -> Option<&SessionRecord> {
        self.remote
            .desktop
            .mirrors
            .get(&id)
            .map(|mirror| &mirror.record)
    }

    /// Edits only change display state; the next sync overwrites them.
    pub(in crate::app) fn remote_mirror_mut(&mut self, id: u64) -> Option<&mut SessionRecord> {
        self.remote
            .desktop
            .mirrors
            .get_mut(&id)
            .map(|mirror| &mut mirror.record)
    }

    /// One stable mirror ID per remote session for the life of the process.
    pub(in crate::app) fn remote_mirror_id(&mut self, target: &RemoteSessionId) -> u64 {
        let desktop = &mut self.remote.desktop;
        if let Some(id) = desktop.mirror_ids.get(target) {
            return *id;
        }
        let id = crate::app::REMOTE_MIRROR_BASE + desktop.mirror_ids.len() as u64;
        desktop.mirror_ids.insert(target.clone(), id);
        desktop.mirrors.insert(id, Mirror::new(id));
        id
    }

    pub(in crate::app) fn sync_remote_mirror(
        &mut self,
        id: u64,
        revision: u64,
        session: &Value,
        items: &[Value],
    ) -> bool {
        self.remote
            .desktop
            .mirrors
            .get_mut(&id)
            .is_some_and(|mirror| mirror.sync(revision, session, items))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::prelude::v1::test;

    fn full(id: &str, kind: &str, text: &str) -> Value {
        serde_json::json!({"id": id, "kind": kind, "text_preview": text,
            "item": {"key": id, "kind": kind_name(kind), "text": text, "model": "m"}})
    }

    fn kind_name(kind: &str) -> &'static str {
        match kind {
            "user" => "User",
            "reasoning" => "Reasoning",
            "tool" => "Tool",
            _ => "Assistant",
        }
    }

    #[test]
    fn full_items_round_trip_and_unchanged_items_keep_identity() {
        let mut mirror = Mirror::new(crate::app::REMOTE_MIRROR_BASE);
        let session = serde_json::json!({"engine": "codex", "title": "Remote", "model": "gpt"});
        let items = vec![
            full("u", "user", "hi"),
            full("r", "reasoning", "think"),
            full("a", "assistant", "**reply**"),
        ];
        assert!(mirror.sync(1, &session, &items));
        let record = &mirror.record;
        assert_eq!(record.provider, Provider::Codex);
        assert_eq!(record.title, "Remote");
        let kinds: Vec<_> = record
            .messages
            .iter()
            .map(|item| item.kind.clone())
            .collect();
        assert_eq!(
            kinds,
            [ItemKind::User, ItemKind::Reasoning, ItemKind::Assistant]
        );
        assert_eq!(record.messages[2].text, "**reply**");
        assert_eq!(record.messages[2].model.as_deref(), Some("m"));
        let reply = record.messages[2].identity();

        // Same revision is a no-op; a new revision with the same entries
        // keeps every item so cached rows are not reclassified.
        assert!(!mirror.sync(1, &session, &items));
        assert!(mirror.sync(2, &session, &items));
        assert!(mirror.record.messages[2].identity().ptr_eq(&reply));
    }

    #[test]
    fn live_previews_replace_text_and_keep_metadata() {
        let mut mirror = Mirror::new(crate::app::REMOTE_MIRROR_BASE);
        let session = serde_json::json!({"engine": "claude"});
        mirror.sync(1, &session, &[full("a", "assistant", "first")]);
        let live =
            serde_json::json!({"id": "a", "kind": "assistant", "text_preview": "first second"});
        mirror.sync(2, &session, &[live]);
        let item = &mirror.record.messages[0];
        assert_eq!(item.text, "first second");
        assert_eq!(item.model.as_deref(), Some("m"));

        // Older hosts send previews only; tools keep their bounded payloads.
        let tool = serde_json::json!({"id": "t", "kind": "tool", "text_preview": "Bash",
            "tool": {"status": "已完成", "input": {"text": "ls"}, "output": {"text": "a.rs"}}});
        mirror.sync(3, &session, &[tool]);
        let item = &mirror.record.messages[0];
        assert_eq!(
            (item.kind.clone(), item.input.as_str(), item.detail.as_str()),
            (ItemKind::Tool, "ls", "a.rs")
        );
        assert_eq!(item.status.as_str(), "已完成");
    }

    #[test]
    fn entries_with_mismatched_or_missing_identity_are_skipped() {
        let mut mirror = Mirror::new(crate::app::REMOTE_MIRROR_BASE);
        let forged = serde_json::json!({"id": "a", "kind": "assistant", "text_preview": "x",
            "item": {"key": "other", "kind": "Assistant", "text": "x"}});
        let unnamed = serde_json::json!({"kind": "assistant", "text_preview": "x"});
        mirror.sync(1, &Value::Null, &[forged, unnamed, full("b", "user", "ok")]);
        assert_eq!(mirror.record.messages.len(), 1);
        assert_eq!(mirror.record.messages[0].key, "b");
    }
}
