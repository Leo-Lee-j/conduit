use super::*;

#[derive(Default)]
pub(super) struct Latest {
    previous: Option<Tail>,
    unseen: bool,
}

#[derive(Clone)]
struct Tail {
    session: u64,
    count: usize,
    visibility: chat::Visibility,
    visible: Option<(usize, String, usize)>,
}

impl Latest {
    pub(super) fn observe(&mut self, app: &ConduitApp, source: &TimelineSource) -> bool {
        let tail = source
            .id(app)
            .and_then(|id| app.session(id))
            .filter(|session| session.transcript.loaded)
            .map(|session| {
                let visibility = chat::Visibility::from(&app.store.ui);
                let visible = session
                    .messages
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, item)| {
                        visibility.includes(item, session.provider)
                            && !(item.kind == ItemKind::Notice
                                && item.key.starts_with("session-notice:codex:mcp:"))
                    })
                    .map(|(index, item)| {
                        let bytes = match item.kind {
                            ItemKind::Assistant | ItemKind::Reasoning => item.text.len(),
                            _ => 0,
                        };
                        (index, item.key.clone(), bytes)
                    });
                Tail {
                    session: session.id,
                    count: session.messages.len(),
                    visibility,
                    visible,
                }
            });
        self.update(tail, source.following(app))
    }

    fn update(&mut self, tail: Option<Tail>, following: bool) -> bool {
        match self.previous.as_ref().zip(tail.as_ref()) {
            Some((old, new))
                if !following
                    && old.session == new.session
                    && new.count >= old.count
                    && old.visibility == new.visibility =>
            {
                if let Some((index, key, bytes)) = &new.visible {
                    self.unseen |= *index >= old.count
                        || old.visible.as_ref().is_some_and(
                            |(previous_index, previous_key, previous_bytes)| {
                                index == previous_index
                                    && key == previous_key
                                    && bytes > previous_bytes
                            },
                        );
                }
            }
            _ => self.unseen = false,
        }
        self.previous = tail;
        self.unseen
    }
}

#[cfg(test)]
mod tests {
    use super::{Latest, Tail, chat};

    fn tail(session: u64, count: usize, bytes: usize) -> Option<Tail> {
        Some(Tail {
            session,
            count,
            visibility: chat::Visibility::default(),
            visible: Some((count - 1, format!("item-{count}"), bytes)),
        })
    }

    #[test]
    fn appended_and_streaming_content_is_unseen_until_following() {
        let mut latest = Latest::default();
        assert!(!latest.update(tail(1, 2, 10), true));
        assert!(!latest.update(tail(1, 2, 10), false));
        assert!(latest.update(tail(1, 2, 12), false));
        assert!(latest.update(tail(1, 2, 12), false));
        assert!(!latest.update(tail(1, 2, 12), true));
        assert!(latest.update(tail(1, 3, 0), false));
        assert!(!latest.update(tail(2, 5, 10), false));
    }

    #[test]
    fn unchanged_rows_hidden_messages_and_transcript_reload_are_not_new_content() {
        let mut latest = Latest::default();
        let original = tail(1, 2, 10);
        assert!(!latest.update(original.clone(), false));
        assert!(!latest.update(original.clone(), false));
        let hidden_append = original.map(|mut tail| {
            tail.count += 1;
            tail
        });
        assert!(!latest.update(hidden_append, false));
        assert!(!latest.update(None, false));
        assert!(!latest.update(tail(1, 5, 20), false));
    }
}
