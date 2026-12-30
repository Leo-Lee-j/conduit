//! Native branch boundaries are explicit, completed turns, never guessed from message counts.
use crate::domain::{ChatItem, ItemKind, Provider, SessionRecord};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MAX_POINTS: usize = 256;
const MAX_HISTORY_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForkRequest {
    pub thread_id: String,
    pub last_turn_id: String,
}

impl ForkRequest {
    pub fn valid(&self) -> bool {
        [&self.thread_id, &self.last_turn_id]
            .iter()
            .all(|id| !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Point {
    pub request: ForkRequest,
    pub through: usize,
    pub last_key: String,
    pub fingerprint: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Origin {
    pub session: u64,
    pub point: Point,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Branching {
    pub points: Vec<Point>,
    pub origin: Option<Origin>,
}

fn error(key: &'static str) -> String {
    conduit::i18n::text(key)
}

fn fingerprint(session: &SessionRecord, through: usize) -> Option<String> {
    let messages = session.messages.get(..through)?;
    let mut bytes = 0usize;
    let mut hash = Sha256::new();
    hash_items(&mut hash, &mut bytes, messages)?;
    Some(format!("{:x}", hash.finalize()))
}

fn hash_items(hash: &mut Sha256, bytes: &mut usize, messages: &[ChatItem]) -> Option<()> {
    for item in messages {
        // Timing and tool status can finish after the last protocol event. The visible
        // content and identity must match; presentation-only updates do not invalidate it.
        let kind = match item.kind {
            ItemKind::User => "user",
            ItemKind::Assistant => "assistant",
            ItemKind::Reasoning => "reasoning",
            ItemKind::Tool => "tool",
            ItemKind::Notice => "notice",
            ItemKind::Error => "error",
        };
        for value in [kind, &item.key, &item.text, &item.input, &item.detail] {
            *bytes = bytes.checked_add(value.len())?;
            if *bytes > MAX_HISTORY_BYTES {
                return None;
            }
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value.as_bytes());
        }
    }
    Some(())
}

/// Capture ordered boundaries backed by native completion events. Hash each
/// message once, even when a long imported transcript has many completed turns.
pub(crate) fn completed_points(
    messages: &[ChatItem],
    boundaries: impl IntoIterator<Item = (usize, ForkRequest)>,
) -> Vec<Point> {
    let mut points = Vec::new();
    let mut hash = Sha256::new();
    let mut bytes = 0usize;
    let mut cursor = 0;
    for (through, request) in boundaries {
        if through <= cursor || through > messages.len() || !request.valid() {
            continue;
        }
        if hash_items(&mut hash, &mut bytes, &messages[cursor..through]).is_none() {
            break;
        }
        cursor = through;
        points.push(Point {
            request,
            through,
            last_key: messages[through - 1].key.clone(),
            fingerprint: format!("{:x}", hash.clone().finalize()),
        });
    }
    if points.len() > MAX_POINTS {
        points.drain(..points.len() - MAX_POINTS);
    }
    points
}

/// Import may preserve a locally recorded transcript with different keys or
/// content. Only restore points whose entire prefix still matches after merging.
pub(crate) fn restore_imported(session: &mut SessionRecord, imported: Vec<Point>) {
    if session.provider != Provider::Codex || !session.transcript.loaded {
        return;
    }
    let boundaries = imported.iter().filter_map(|point| {
        (session.native_id.as_deref() == Some(point.request.thread_id.as_str()))
            .then_some((point.through, point.request.clone()))
    });
    for point in completed_points(&session.messages, boundaries) {
        if imported.contains(&point) {
            push_point(session, point);
        }
    }
}

pub fn record(session: &mut SessionRecord, thread_id: String, turn_id: String) {
    let request = ForkRequest {
        thread_id,
        last_turn_id: turn_id,
    };
    if session.provider != Provider::Codex
        || session.native_id.as_deref() != Some(&request.thread_id)
        || !request.valid()
        || !session.transcript.loaded
    {
        return;
    }
    let Some(last) = session.messages.last() else {
        return;
    };
    let through = session.messages.len();
    let Some(fingerprint) = fingerprint(session, through) else {
        return;
    };
    let point = Point {
        request,
        through,
        last_key: last.key.clone(),
        fingerprint,
    };
    push_point(session, point);
}

fn push_point(session: &mut SessionRecord, point: Point) {
    session
        .branching
        .points
        .retain(|p| p.request != point.request);
    session.branching.points.push(point);
    session.branching.points.sort_by_key(|point| point.through);
    if session.branching.points.len() > MAX_POINTS {
        let extra = session.branching.points.len() - MAX_POINTS;
        session.branching.points.drain(..extra);
    }
}

pub fn point_at(session: &SessionRecord, through: usize) -> Result<&Point, String> {
    if session.provider != Provider::Codex {
        return Err(error("branching.unsupported"));
    }
    if !session.transcript.loaded || session.interrupted {
        return Err(error("branching.wait"));
    }
    session
        .branching
        .points
        .iter()
        .rev()
        .find(|p| {
            p.through == through
                && session.native_id.as_deref() == Some(&p.request.thread_id)
                && through
                    .checked_sub(1)
                    .and_then(|i| session.messages.get(i))
                    .is_some_and(|m| m.key == p.last_key)
        })
        .ok_or_else(|| error("branching.no_boundary"))
}

/// Resolve a visible reply to its recorded turn boundary, including trailing
/// tools/notices but never a later user prompt or another assistant reply.
pub fn point_for_reply(session: &SessionRecord, index: usize) -> Result<&Point, String> {
    if session
        .messages
        .get(index)
        .is_none_or(|message| message.kind != ItemKind::Assistant)
    {
        return Err(error("branching.no_boundary"));
    }
    let end = session.messages[index + 1..]
        .iter()
        .position(|message| {
            message.kind == ItemKind::User
                || (message.kind == ItemKind::Assistant && !message.text.trim().is_empty())
        })
        .map_or(session.messages.len(), |offset| index + 1 + offset);
    let point = session.branching.points.iter().rev().find(|point| {
        point.through > index && point.through <= end && point_at(session, point.through).is_ok()
    });
    point.ok_or_else(|| error("branching.no_boundary"))
}

pub fn prepare(
    source: &SessionRecord,
    through: usize,
    id: u64,
    now: u64,
) -> Result<SessionRecord, String> {
    let point = verified_point_at(source, through)?.clone();
    let mut session = source.clone();
    session.subagents.clear();
    session.id = id;
    session.created_at = now;
    session.title = conduit::i18n::format("branching.title", &[("title", source.title.clone())]);
    session.archived = false;
    session.pinned = false;
    session.native_id = None;
    session.exit_code = None;
    session.interrupted = false;
    session.usage = Default::default();
    session.messages.truncate(through);
    // The latest task snapshot may include operations after the fork point.
    session.task_list = None;
    session.handoff = Default::default();
    session.transcript = Default::default();
    session.branching = Branching {
        points: vec![],
        origin: Some(Origin {
            session: source.id,
            point,
        }),
    };
    Ok(session)
}

/// Provenance consumers must verify content, not only the stored boundary's message key.
pub(crate) fn verified_point_at(source: &SessionRecord, through: usize) -> Result<&Point, String> {
    let point = point_at(source, through)?;
    if fingerprint(source, through).as_deref() != Some(&point.fingerprint) {
        return Err(error("branching.changed"));
    }
    Ok(point)
}

pub fn pending(session: &SessionRecord) -> bool {
    session.native_id.is_none() && session.branching.origin.is_some()
}

pub fn request(session: &SessionRecord) -> Result<ForkRequest, String> {
    let origin = session
        .branching
        .origin
        .as_ref()
        .ok_or_else(|| error("branching.changed"))?;
    if session.provider != Provider::Codex
        || !pending(session)
        || !session.transcript.loaded
        || !origin.point.request.valid()
        || fingerprint(session, origin.point.through).as_deref() != Some(&origin.point.fingerprint)
        || session
            .messages
            .get(origin.point.through..)
            .is_none_or(|tail| {
                tail.iter()
                    .any(|m| !matches!(m.kind, ItemKind::Notice | ItemKind::Error))
            })
    {
        return Err(error("branching.changed"));
    }
    Ok(origin.point.request.clone())
}

pub fn bound(session: &mut SessionRecord, native_id: &str) {
    if pending(session)
        && let Some(origin) = &session.branching.origin
    {
        // The protocol verified that this exact turn is present in the new native thread.
        let mut point = origin.point.clone();
        point.request.thread_id = native_id.to_owned();
        session.branching.points = vec![point];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> SessionRecord {
        serde_json::from_value(serde_json::json!({
            "id": 1, "provider": "Codex", "created_at": 1, "exit_code": null,
            "native_id": "source", "title": "source", "messages": [
                {"key":"turn-0-user", "kind":"User", "text":"first"},
                {"key":"turn-0-reply", "kind":"Assistant", "text":"answer"}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn reply_branch_uses_only_the_recorded_boundary_of_that_reply() {
        let mut session = source();
        session.messages.push(
            serde_json::from_value(serde_json::json!({
                "key": "turn-0-tool", "kind": "Tool", "text": "tool result"
            }))
            .unwrap(),
        );
        record(&mut session, "source".into(), "turn-0".into());
        session.messages.extend(
            serde_json::from_value::<Vec<crate::domain::ChatItem>>(serde_json::json!([
                {"key":"notice", "kind":"Notice", "text":"completed"},
                {"key":"turn-1-user", "kind":"User", "text":"later question"},
                {"key":"turn-1-reply", "kind":"Assistant", "text":"later answer"}
            ]))
            .unwrap(),
        );
        record(&mut session, "source".into(), "turn-1".into());
        assert_eq!(point_for_reply(&session, 1).unwrap().through, 3);
        assert_eq!(point_for_reply(&session, 5).unwrap().through, 6);
        assert!(point_for_reply(&session, 0).is_err());
        assert!(point_for_reply(&session, usize::MAX).is_err());
        session.branching.points.remove(0);
        assert!(
            point_for_reply(&session, 1).is_err(),
            "never branch at a later turn"
        );
        session.messages[4].kind = ItemKind::Tool;
        assert!(
            point_for_reply(&session, 1).is_err(),
            "never include a later assistant reply"
        );
    }

    #[test]
    fn native_branches_keep_the_exact_prefix_and_reject_drift_or_unmapped_boundaries() {
        let mut source = source();
        record(&mut source, "other".into(), "turn-1".into());
        assert!(source.branching.points.is_empty());
        record(&mut source, "source".into(), "turn-1".into());
        assert!(prepare(&source, 1, 2, 100).is_err());
        let mut branch = prepare(&source, 2, 2, 100).unwrap();
        assert!(pending(&branch));
        assert_eq!(request(&branch).unwrap().last_turn_id, "turn-1");
        assert_eq!(source.native_id.as_deref(), Some("source"));
        branch.messages[0].text = "local edit".into();
        assert!(request(&branch).is_err());
        assert_eq!(source.messages[0].text, "first");
        source.messages[1].elapsed_ms = Some(5);
        let mut branch = prepare(&source, 2, 3, 100).unwrap();
        bound(&mut branch, "fork");
        branch.native_id = Some("fork".into());
        let restored: SessionRecord =
            serde_json::from_value(serde_json::to_value(&branch).unwrap()).unwrap();
        assert_eq!(point_at(&restored, 2).unwrap().request.thread_id, "fork");
        assert!(request(&restored).is_err());
        source.messages[1].text = "changed".into();
        assert!(prepare(&source, 2, 4, 100).is_err());
    }
}
