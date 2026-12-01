use super::{ChatItem, ItemKind, Value};
use crate::branching::{ForkRequest, Point};

/// Line positions are native log positions, not visible message counts. They
/// survive incremental parsing; finish maps them after fallback deduplication.
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct NativeTurns {
    active: Option<(String, usize)>,
    completed: Vec<(usize, usize, String)>,
    rolled_back: bool,
}

impl NativeTurns {
    pub(super) fn observe(&mut self, index: usize, value: &Value) {
        if value["type"] != "event_msg" {
            return;
        }
        let payload = &value["payload"];
        let turn = payload["turn_id"].as_str().unwrap_or_default();
        match payload["type"].as_str() {
            Some("task_started") => {
                self.active = (!turn.is_empty()).then(|| (turn.to_owned(), index));
            }
            Some("task_complete") => {
                if self.active.as_ref().is_some_and(|(id, _)| id == turn) {
                    let (id, start) = self.active.take().unwrap();
                    if payload["root_turn_id"]
                        .as_str()
                        .is_none_or(|root| root == turn)
                        && !self.rolled_back
                    {
                        self.completed.push((start, index, id));
                        if self.completed.len() > 256 {
                            self.completed.remove(0);
                        }
                    }
                }
            }
            Some("turn_aborted") => {
                if turn.is_empty() || self.active.as_ref().is_some_and(|(id, _)| id == turn) {
                    self.active = None;
                }
            }
            Some("thread_rolled_back") => {
                // The transcript importer does not replay rollback yet. Its
                // visible prefix cannot safely describe the remaining thread.
                self.rolled_back = true;
                self.active = None;
                self.completed.clear();
            }
            _ => {}
        }
    }

    pub(super) fn points(self, thread_id: &str, rows: &[(usize, usize, ChatItem)]) -> Vec<Point> {
        let boundaries = self.completed.into_iter().filter_map(|(start, end, id)| {
            let first = rows.partition_point(|(index, _, _)| *index < start);
            let through = rows.partition_point(|(index, _, _)| *index <= end);
            rows[first..through]
                .iter()
                .any(|(_, _, item)| {
                    item.kind == ItemKind::Assistant && !item.text.trim().is_empty()
                })
                .then(|| {
                    (
                        through,
                        ForkRequest {
                            thread_id: thread_id.to_owned(),
                            last_turn_id: id,
                        },
                    )
                })
        });
        let messages: Vec<_> = rows.iter().map(|(_, _, item)| item.clone()).collect();
        crate::branching::completed_points(&messages, boundaries)
    }
}

#[cfg(test)]
mod tests;
