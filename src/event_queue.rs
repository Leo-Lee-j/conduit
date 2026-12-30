//! Bounded, nonblocking delivery. Overflow stops the producer instead of
//! deadlocking cancellation on a UI thread waiting for process-tree cleanup.
use crate::protocol::Event;
#[cfg(test)]
use std::time::{Duration, Instant};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_EVENTS: usize = 2048;
const CONTROL_RESERVE: usize = 32;
struct Queue {
    events: VecDeque<Event>,
    bytes: usize,
    receiver: bool,
    proposals_disabled: bool,
    proposal_reset_pending: bool,
}
impl Queue {
    fn disable_proposals(&mut self) {
        self.proposals_disabled = true;
        self.proposal_reset_pending = true;
        self.events.retain(|event| {
            if matches!(event, Event::FileProposal { .. }) {
                self.bytes -= event_bytes(event);
                false
            } else {
                true
            }
        });
    }

    fn pop_front(&mut self) -> Option<Event> {
        if std::mem::take(&mut self.proposal_reset_pending) {
            // Delivered before the remaining queue, after all queued proposals
            // have been removed. No late snapshot can resurrect a stale view.
            return Some(Event::FileProposal {
                key: String::new(),
                update: crate::protocol::file_proposals::Update::Reset,
            });
        }
        let event = self.events.pop_front()?;
        self.bytes -= event_bytes(&event);
        Some(event)
    }
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    senders: AtomicUsize,
}
pub(crate) struct Sender(Arc<Shared>);
pub(crate) struct Receiver(Arc<Shared>);
pub(crate) fn channel() -> (Sender, Receiver) {
    let shared = Arc::new(Shared {
        queue: Mutex::new(Queue {
            events: VecDeque::new(),
            bytes: 0,
            receiver: true,
            proposals_disabled: false,
            proposal_reset_pending: false,
        }),
        ready: Condvar::new(),
        senders: AtomicUsize::new(1),
    });
    (Sender(shared.clone()), Receiver(shared))
}
pub(crate) fn event_bytes(event: &Event) -> usize {
    128 + match event {
        Event::Child {
            thread_id,
            turn_id,
            event,
        } => thread_id.len() + turn_id.len() + event_bytes(event),
        Event::Subagent(agent) => agent.bytes(),
        Event::ContextCompacted => 1,
        Event::NativeTurnCompleted { thread_id, turn_id } => thread_id.len() + turn_id.len(),
        Event::Delta { key, text }
        | Event::Text { key, text }
        | Event::ReasoningSummary { key, text, .. } => key.len() + text.len(),
        Event::Tool {
            key,
            title,
            detail,
            status,
        } => key.len() + title.len() + detail.len() + status.len(),
        Event::SessionNotice { key, message } => key.len() + message.len(),
        Event::ToolInput { key, input } => key.len() + input.len(),
        Event::FileProposal { key, update } => key.len() + update.bytes(),
        Event::Approval(a) => a.id.len() + a.title.len() + a.detail.len(),
        Event::NativeId(s)
        | Event::ApprovalCancelled(s)
        | Event::Notice(s)
        | Event::Activity(s)
        | Event::CleanupBlocked(s) => s.len(),
        Event::Failure(error) => error.diagnostic.len() + 256,
        Event::ApprovalResolved { id, .. } => id.len(),
        Event::Finished { error, .. } => error.as_ref().map_or(0, String::len),
        Event::Plan { steps } => steps.iter().map(|(a, b)| a.len() + b.len() + 64).sum(),
        Event::Tasks(change) => change.bytes(),
        Event::AcpConfig(value) => value.to_string().len(),
        Event::CommandCatalog(result) => match result {
            Ok(items) => items.iter().map(crate::commands::Descriptor::bytes).sum(),
            Err(error) => error.len(),
        },
        Event::Usage(_) => 256,
    }
}
impl Clone for Sender {
    fn clone(&self) -> Self {
        self.0.senders.fetch_add(1, Ordering::Relaxed);
        Self(self.0.clone())
    }
}
impl Drop for Sender {
    fn drop(&mut self) {
        self.0.senders.fetch_sub(1, Ordering::Release);
        self.0.ready.notify_all();
    }
}
impl Sender {
    pub(crate) fn send(&self, event: Event) -> Result<(), Box<mpsc::SendError<Event>>> {
        let mut queue = self.0.queue.lock().unwrap_or_else(|e| e.into_inner());
        if !queue.receiver {
            return Err(Box::new(mpsc::SendError(event)));
        }
        let cost = event_bytes(&event);
        if let Event::FileProposal { key, update } = &event {
            use crate::protocol::file_proposals::Update;
            if queue.proposals_disabled {
                return Ok(());
            }
            // Account for the replaced snapshot before checking either budget.
            // Otherwise a full queue can unnecessarily discard a valid update.
            if matches!(update, Update::Content(_))
                && let Some(
                    previous @ Event::FileProposal {
                        key: previous_key,
                        update: Update::Content(_),
                    },
                ) = queue.events.back()
                && key == previous_key
            {
                let old_cost = event_bytes(previous);
                if queue.bytes - old_cost + cost <= MAX_BYTES {
                    queue.events.pop_back();
                    queue.bytes -= old_cost;
                } else {
                    queue.disable_proposals();
                    self.0.ready.notify_one();
                    return Ok(());
                }
            } else if queue.bytes + cost > MAX_BYTES || queue.events.len() >= MAX_EVENTS {
                // Preview traffic is optional. A single out-of-band reset needs
                // no control reserve, no per-tool tombstones, and no blocking.
                queue.disable_proposals();
                self.0.ready.notify_one();
                return Ok(());
            }
        }
        if let Event::Activity(_) = &event
            && let Some(previous @ Event::Activity(_)) = queue.events.back()
        {
            let old_cost = event_bytes(previous);
            if queue.bytes - old_cost + cost > MAX_BYTES
                && queue
                    .events
                    .iter()
                    .any(|queued| matches!(queued, Event::FileProposal { .. }))
            {
                queue.disable_proposals();
                self.0.ready.notify_one();
            }
            if queue.bytes - old_cost + cost > MAX_BYTES {
                return Err(Box::new(mpsc::SendError(event)));
            }
            queue.events.pop_back();
            queue.bytes -= old_cost;
        }
        if queue.bytes + cost <= MAX_BYTES
            && let Event::Delta { key, text } = &event
            && let Some(Event::Delta {
                key: old_key,
                text: old_text,
            }) = queue.events.back_mut()
            && old_key == key
            && old_text.len() + text.len() <= 256 * 1024
        {
            old_text.push_str(text);
            queue.bytes += text.len();
            return Ok(());
        }
        if queue.bytes + cost <= MAX_BYTES
            && let Event::ReasoningSummary {
                key,
                text,
                summary_index,
                snapshot: false,
                replace: false,
                summary,
                ..
            } = &event
            && let Some(Event::ReasoningSummary {
                key: old_key,
                text: old_text,
                summary_index: old_index,
                snapshot: false,
                summary: old_summary,
                ..
            }) = queue.events.back_mut()
            && old_key == key
            && old_index == summary_index
            && old_summary == summary
            && old_text.len() + text.len() <= 256 * 1024
        {
            old_text.push_str(text);
            queue.bytes += text.len();
            return Ok(());
        }
        let finished = matches!(event, Event::Finished { .. });
        let cleanup = matches!(event, Event::CleanupBlocked(_));
        let control = matches!(
            event,
            Event::Finished { .. }
                | Event::Failure(_)
                | Event::CleanupBlocked(_)
                | Event::ApprovalResolved { .. }
                | Event::ApprovalCancelled(_)
                | Event::Notice(_)
                | Event::ContextCompacted
                | Event::SessionNotice { .. }
        );
        let limit = MAX_EVENTS
            + if control { CONTROL_RESERVE } else { 0 }
            + usize::from(cleanup || finished)
            + usize::from(finished);
        let bytes = MAX_BYTES
            + if control { 512 * 1024 } else { 0 }
            + if cleanup || finished { MAX_BYTES } else { 0 }
            + if finished { MAX_BYTES } else { 0 };
        if (queue.events.len() >= limit || queue.bytes + cost > bytes)
            && queue
                .events
                .iter()
                .any(|queued| matches!(queued, Event::FileProposal { .. }))
        {
            // Required traffic gets back every byte and slot used by previews.
            queue.disable_proposals();
            self.0.ready.notify_one();
        }
        if queue.events.len() >= limit || queue.bytes + cost > bytes {
            return Err(Box::new(mpsc::SendError(event)));
        }
        queue.bytes += cost;
        queue.events.push_back(event);
        self.0.ready.notify_one();
        Ok(())
    }
}
impl Receiver {
    pub(crate) fn try_recv(&self) -> Result<Event, mpsc::TryRecvError> {
        let mut queue = self.0.queue.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(event) = queue.pop_front() {
            return Ok(event);
        }
        if self.0.senders.load(Ordering::Acquire) == 0 {
            Err(mpsc::TryRecvError::Disconnected)
        } else {
            Err(mpsc::TryRecvError::Empty)
        }
    }
    #[cfg(test)]
    pub(crate) fn recv_timeout(&self, timeout: Duration) -> Result<Event, mpsc::RecvTimeoutError> {
        let until = Instant::now() + timeout;
        let mut queue = self.0.queue.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(event) = queue.pop_front() {
                return Ok(event);
            }
            if self.0.senders.load(Ordering::Acquire) == 0 {
                return Err(mpsc::RecvTimeoutError::Disconnected);
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(mpsc::RecvTimeoutError::Timeout);
            }
            queue = self
                .0
                .ready
                .wait_timeout(queue, remaining)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}
impl Drop for Receiver {
    fn drop(&mut self) {
        let mut queue = self.0.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.receiver = false;
        queue.events.clear();
        queue.bytes = 0;
        queue.proposal_reset_pending = false;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn content_proposal_snapshots_coalesce_without_crossing_identity_or_end() {
        use crate::protocol::file_proposals::{Input, Update};
        let (tx, rx) = channel();
        let snapshot = |key: &str, new: String| Event::FileProposal {
            key: key.into(),
            update: Update::Content(Arc::new(Input {
                path: "n".into(),
                old: None,
                new,
                complete: false,
            })),
        };
        tx.send(Event::FileProposal {
            key: "one".into(),
            update: Update::Started,
        })
        .unwrap();
        for i in 0..MAX_EVENTS * 2 {
            tx.send(snapshot("one", i.to_string())).unwrap();
        }

        tx.send(snapshot("two", "other".into())).unwrap();
        tx.send(Event::FileProposal {
            key: "one".into(),
            update: Update::Ended,
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::FileProposal {
                update: Update::Started,
                ..
            })
        ));
        assert!(
            matches!(rx.try_recv(), Ok(Event::FileProposal { key, update: Update::Content(input) }) if key == "one" && input.new == (MAX_EVENTS * 2 - 1).to_string())
        );
        assert!(matches!(rx.try_recv(), Ok(Event::FileProposal { key, .. }) if key == "two"));
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::FileProposal {
                update: Update::Ended,
                ..
            })
        ));
        assert_eq!(rx.0.queue.lock().unwrap().bytes, 0);
    }
    #[test]
    fn content_proposal_backpressure_ends_preview_without_cancelling_request() {
        use crate::protocol::file_proposals::{Input, Update};
        let (tx, rx) = channel();
        for _ in 0..MAX_EVENTS {
            tx.send(Event::Notice("barrier".into())).unwrap();
        }
        for _ in 0..MAX_EVENTS {
            tx.send(Event::FileProposal {
                key: "one".into(),
                update: Update::Content(Arc::new(Input {
                    path: "n".into(),
                    old: None,
                    new: "new".into(),
                    complete: false,
                })),
            })
            .unwrap();
        }
        tx.send(Event::Finished {
            error: None,
            cancelled: false,
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::FileProposal {
                update: Update::Reset,
                ..
            })
        ));
        for _ in 0..MAX_EVENTS {
            assert!(matches!(rx.try_recv(), Ok(Event::Notice(_))));
        }
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::Finished {
                error: None,
                cancelled: false
            })
        ));
        assert_eq!(rx.0.queue.lock().unwrap().bytes, 0);
    }
    #[test]
    fn content_proposal_many_invocations_leave_control_reserve_available() {
        use crate::protocol::file_proposals::Update;
        let (tx, rx) = channel();
        for _ in 0..MAX_EVENTS {
            tx.send(Event::Notice("barrier".into())).unwrap();
        }
        for i in 0..MAX_EVENTS * 2 {
            for update in [Update::Started, Update::Ended] {
                tx.send(Event::FileProposal {
                    key: format!("tool-{i}"),
                    update,
                })
                .unwrap();
            }
        }
        for i in 0..CONTROL_RESERVE {
            tx.send(Event::ApprovalResolved {
                id: i.to_string(),
                allow: true,
            })
            .unwrap();
        }
        tx.send(Event::Finished {
            error: None,
            cancelled: false,
        })
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::FileProposal {
                update: Update::Reset,
                ..
            })
        ));
        let mut notices = 0;
        let mut approvals = 0;
        let mut finished = false;
        while let Ok(event) = rx.try_recv() {
            match event {
                Event::Notice(_) => notices += 1,
                Event::ApprovalResolved { .. } => approvals += 1,
                Event::Finished {
                    error: None,
                    cancelled: false,
                } => finished = true,
                _ => panic!("unexpected event"),
            }
        }
        assert_eq!(notices, MAX_EVENTS);
        assert_eq!(approvals, CONTROL_RESERVE);
        assert!(finished);
        assert_eq!(tx.0.queue.lock().unwrap().bytes, 0);
    }

    #[test]
    fn content_proposal_yields_its_slot_to_chat_at_capacity() {
        use crate::protocol::file_proposals::Update;
        let (tx, rx) = channel();
        tx.send(Event::FileProposal {
            key: "tool".into(),
            update: Update::Started,
        })
        .unwrap();
        for _ in 0..MAX_EVENTS - 1 {
            tx.send(Event::Notice("barrier".into())).unwrap();
        }
        tx.send(Event::Delta {
            key: "message".into(),
            text: "still streaming".into(),
        })
        .unwrap();
        assert!(matches!(
            rx.recv_timeout(Duration::ZERO),
            Ok(Event::FileProposal {
                update: Update::Reset,
                ..
            })
        ));
        // Draining the queue must not re-enable previews for this request.
        // Both old and new tool IDs stay disabled after the single reset.
        for key in ["tool", "next"] {
            tx.send(Event::FileProposal {
                key: key.into(),
                update: Update::Started,
            })
            .unwrap();
        }
        let mut text = String::new();
        while let Ok(event) = rx.try_recv() {
            match event {
                Event::Delta { text: delta, .. } => text.push_str(&delta),
                Event::Notice(_) => (),
                _ => panic!("discarded preview was re-enabled"),
            }
        }
        assert_eq!(text, "still streaming");
    }

    #[test]
    fn content_proposal_snapshots_replace_at_both_queue_limits() {
        use crate::protocol::file_proposals::{Input, Update};
        for byte_limit in [false, true] {
            let (tx, rx) = channel();
            let snapshot = |new: &str| Event::FileProposal {
                key: "tool".into(),
                update: Update::Content(Arc::new(Input {
                    path: "n".into(),
                    old: None,
                    new: new.into(),
                    complete: false,
                })),
            };
            let barriers = if byte_limit {
                let filler = MAX_BYTES
                    - event_bytes(&snapshot("old"))
                    - event_bytes(&Event::Notice(String::new()));
                tx.send(Event::Notice("x".repeat(filler))).unwrap();
                1
            } else {
                for _ in 0..MAX_EVENTS - 1 {
                    tx.send(Event::Notice("barrier".into())).unwrap();
                }
                MAX_EVENTS - 1
            };
            tx.send(snapshot("old")).unwrap();
            tx.send(snapshot("new")).unwrap();
            if byte_limit {
                assert_eq!(tx.0.queue.lock().unwrap().bytes, MAX_BYTES);
            }
            for _ in 0..barriers {
                assert!(matches!(rx.try_recv(), Ok(Event::Notice(_))));
            }
            assert!(matches!(rx.try_recv(),
                Ok(Event::FileProposal { update: Update::Content(input), .. }) if input.new == "new"));
            assert_eq!(tx.0.queue.lock().unwrap().bytes, 0);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn content_proposal_byte_pressure_purges_queued_snapshots_before_reset() {
        use crate::protocol::file_proposals::{Input, Update};
        let (tx, rx) = channel();
        tx.send(Event::FileProposal {
            key: "already-visible".into(),
            update: Update::Started,
        })
        .unwrap();
        rx.try_recv().unwrap();
        let snapshot = Event::FileProposal {
            key: "already-visible".into(),
            update: Update::Content(Arc::new(Input {
                path: "n".into(),
                old: None,
                new: "proposed".into(),
                complete: true,
            })),
        };
        let filler =
            MAX_BYTES - event_bytes(&snapshot) - event_bytes(&Event::Notice(String::new()));
        tx.send(Event::Notice("x".repeat(filler))).unwrap();
        tx.send(snapshot).unwrap();
        tx.send(Event::Delta {
            key: "message".into(),
            text: "chat".into(),
        })
        .unwrap();
        drop(tx);
        assert!(matches!(
            rx.recv_timeout(Duration::ZERO),
            Ok(Event::FileProposal {
                update: Update::Reset,
                ..
            })
        ));
        assert!(matches!(rx.try_recv(), Ok(Event::Notice(_))));
        assert!(matches!(rx.try_recv(), Ok(Event::Delta { text, .. }) if text == "chat"));
        assert!(matches!(
            rx.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        assert_eq!(rx.0.queue.lock().unwrap().bytes, 0);
    }

    #[test]
    fn content_proposal_yields_its_bytes_to_replaced_activity() {
        use crate::protocol::file_proposals::{Input, Update};
        let (tx, rx) = channel();
        let snapshot = Event::FileProposal {
            key: "tool".into(),
            update: Update::Content(Arc::new(Input {
                path: "n".into(),
                old: None,
                new: "proposed".into(),
                complete: false,
            })),
        };
        let activity = Event::Activity("a".into());
        let filler = MAX_BYTES
            - event_bytes(&snapshot)
            - event_bytes(&activity)
            - event_bytes(&Event::Notice(String::new()));
        tx.send(Event::Notice("x".repeat(filler))).unwrap();
        tx.send(snapshot).unwrap();
        tx.send(activity).unwrap();
        tx.send(Event::Activity("ab".into())).unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Event::FileProposal {
                update: Update::Reset,
                ..
            })
        ));
        assert!(matches!(rx.try_recv(), Ok(Event::Notice(_))));
        assert!(matches!(rx.try_recv(), Ok(Event::Activity(text)) if text == "ab"));
        assert_eq!(rx.0.queue.lock().unwrap().bytes, 0);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn activity_updates_coalesce_preserve_barriers_and_failed_send_preserves_old_state() {
        let (tx, rx) = channel();
        for i in 0..MAX_EVENTS * 2 {
            tx.send(Event::Activity(i.to_string())).unwrap();
        }
        let old = (MAX_EVENTS * 2 - 1).to_string();
        assert!(tx.send(Event::Activity("x".repeat(MAX_BYTES))).is_err());
        tx.send(Event::Notice("barrier".into())).unwrap();
        tx.send(Event::Activity("next".into())).unwrap();
        assert!(matches!(rx.try_recv(), Ok(Event::Activity(text)) if text == old));
        assert!(matches!(rx.try_recv(), Ok(Event::Notice(text)) if text == "barrier"));
        assert!(matches!(rx.try_recv(), Ok(Event::Activity(text)) if text == "next"));
        assert_eq!(rx.0.queue.lock().unwrap().bytes, 0);
    }
    #[test]
    fn deltas_coalesce_without_crossing_snapshots_or_message_keys() {
        let _locale = crate::test_support::chinese();
        let (tx, rx) = channel();
        for text in ["a", "b"] {
            tx.send(Event::Delta {
                key: "one".into(),
                text: text.into(),
            })
            .unwrap();
        }
        tx.send(Event::Text {
            key: "one".into(),
            text: "complete".into(),
        })
        .unwrap();
        tx.send(Event::Delta {
            key: "two".into(),
            text: "c".into(),
        })
        .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Event::Delta { text, .. }) if text=="ab"));
        assert!(matches!(rx.try_recv(), Ok(Event::Text { text, .. }) if text=="complete"));
        assert!(matches!(rx.try_recv(), Ok(Event::Delta { key, .. }) if key=="two"));
    }
    #[test]
    fn reasoning_deltas_coalesce_but_preserve_sections_snapshots_and_keys() {
        let (tx, rx) = channel();
        let event = |key: &str, summary_index, snapshot, text: &str| Event::ReasoningSummary {
            key: key.into(),
            text: text.into(),
            summary_index,
            snapshot,
            replace: false,
            summary: false,
            elapsed_ms: None,
        };
        // Many tiny tokens must not exhaust the event budget before a UI tick.
        for _ in 0..MAX_EVENTS * 2 {
            tx.send(event("one", 0, false, "a")).unwrap();
        }
        tx.send(event("one", 1, false, "b")).unwrap();
        tx.send(event("one", 0, true, "complete")).unwrap();
        tx.send(event("one", 0, false, "c")).unwrap();
        tx.send(event("two", 0, false, "d")).unwrap();
        assert!(
            matches!(rx.try_recv(), Ok(Event::ReasoningSummary {text, summary_index:0, snapshot:false,..}) if text == "a".repeat(MAX_EVENTS * 2))
        );
        assert!(
            matches!(rx.try_recv(), Ok(Event::ReasoningSummary {text, summary_index:1,..}) if text == "b")
        );
        assert!(
            matches!(rx.try_recv(), Ok(Event::ReasoningSummary {text, snapshot:true,..}) if text == "complete")
        );
        assert!(
            matches!(rx.try_recv(), Ok(Event::ReasoningSummary {text, snapshot:false,..}) if text == "c")
        );
        assert!(
            matches!(rx.try_recv(), Ok(Event::ReasoningSummary {key, text,..}) if key == "two" && text == "d")
        );
        assert_eq!(tx.0.queue.lock().unwrap().bytes, 0);
    }

    #[test]
    fn reasoning_body_replacement_does_not_merge_with_a_queued_summary() {
        let (tx, rx) = channel();
        for (text, replace) in [
            ("**Summary**", false),
            ("Read the ", true),
            ("files.", false),
        ] {
            tx.send(Event::ReasoningSummary {
                key: "reason".into(),
                text: text.into(),
                summary_index: 0,
                snapshot: false,
                replace,
                summary: text == "**Summary**",
                elapsed_ms: None,
            })
            .unwrap();
        }
        assert!(matches!(rx.try_recv(),
            Ok(Event::ReasoningSummary {text, replace:false, ..}) if text == "**Summary**"));
        assert!(matches!(rx.try_recv(),
            Ok(Event::ReasoningSummary {text, replace:true, ..}) if text == "Read the files."));
        assert!(rx.try_recv().is_err());
        assert_eq!(tx.0.queue.lock().unwrap().bytes, 0);
    }

    #[test]
    fn saturation_preserves_completion_without_waiting_on_consumer() {
        let _locale = crate::test_support::chinese();
        let (tx, rx) = channel();
        for i in 0..MAX_EVENTS {
            tx.send(Event::Delta {
                key: i.to_string(),
                text: "x".into(),
            })
            .unwrap();
        }
        assert!(
            tx.send(Event::Delta {
                key: "overflow".into(),
                text: "x".into()
            })
            .is_err()
        );
        tx.send(Event::Finished {
            error: Some("queue full".into()),
            cancelled: false,
        })
        .unwrap();
        for _ in 0..MAX_EVENTS {
            rx.try_recv().unwrap();
        }
        assert!(matches!(rx.try_recv(), Ok(Event::Finished { .. })));
        drop(rx);
        assert!(tx.send(Event::Notice("gone".into())).is_err());
    }

    #[test]
    fn control_saturation_reserves_a_final_completion_slot() {
        let _locale = crate::test_support::chinese();
        let (sender, receiver) = channel();
        for _ in 0..MAX_EVENTS + CONTROL_RESERVE {
            sender.send(Event::Notice("notice".into())).unwrap();
        }
        assert!(sender.send(Event::Notice("overflow".into())).is_err());
        sender
            .send(Event::CleanupBlocked("cleanup timed out".into()))
            .unwrap();
        sender
            .send(Event::Finished {
                error: Some("queue full".into()),
                cancelled: false,
            })
            .unwrap();
        for _ in 0..MAX_EVENTS + CONTROL_RESERVE {
            assert!(matches!(receiver.try_recv(), Ok(Event::Notice(_))));
        }
        assert!(matches!(receiver.try_recv(), Ok(Event::CleanupBlocked(_))));
        assert!(matches!(receiver.try_recv(), Ok(Event::Finished { .. })));
    }
}
