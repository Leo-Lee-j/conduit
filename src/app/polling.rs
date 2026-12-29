//! Only idle waits are interruptible. Bursts of notifications must not drive
//! active stream processing faster than its normal timer.
use super::ConduitApp;
use std::{
    cell::Cell,
    future::{Future, poll_fn},
    rc::Rc,
    task::{Poll, Waker},
    time::{Duration, Instant},
};

pub(super) const ACTIVE: Duration = Duration::from_millis(33);
const SAVING: Duration = Duration::from_millis(8);
const QUIET: Duration = Duration::from_secs(3);

#[derive(Clone, Default)]
pub(super) struct PollWake(Rc<Cell<Option<Waker>>>);

impl PollWake {
    pub(super) fn interrupt(&self) {
        if let Some(waker) = self.0.take() {
            waker.wake();
        }
    }

    /// One waiter on the window thread. Taking the waker also records the
    /// interrupt, so a second notification coalesces with the first.
    pub(super) async fn wait(&self, timer: impl Future<Output = ()>) -> bool {
        let mut timer = std::pin::pin!(timer);
        let mut armed = false;
        poll_fn(|cx| {
            if armed && self.0.take().is_none() {
                return Poll::Ready(true);
            }
            if timer.as_mut().poll(cx).is_ready() {
                return Poll::Ready(false);
            }
            armed = true;
            self.0.set(Some(cx.waker().clone()));
            Poll::Pending
        })
        .await
    }
}

impl ConduitApp {
    pub(super) fn poll_delay(&self, last_busy: &mut Instant) -> Duration {
        let saving = !self.session_control.queue_saves.is_empty()
            || self
                .session_control
                .runs
                .values()
                .any(|run| run.pending_save.is_some());
        let busy = saving
            || self.startup.is_some()
            || self.closing
            || self.dirty
            || self.persistence.busy()
            || !self.session_control.runs.is_empty()
            || !self.session_control.namings.is_empty()
            || self.terminals.active()
            || self.design_ui.needs_fast_poll()
            || self.git.operation.is_some()
            || self.git.generation.is_some()
            || self.updater.preparing()
            || self.updater.exiting
            || self.extensions_ui.probe.is_some()
            || self.extensions_ui.connection_probe.is_some()
            || !self.probes.is_empty()
            || !self.opencode_model_probes.is_empty();
        #[cfg(feature = "remote")]
        let busy = busy || self.remote.needs_fast_poll();
        let now = Instant::now();
        if busy {
            *last_busy = now;
        }
        if saving {
            return SAVING;
        }
        if now.duration_since(*last_busy) < QUIET {
            return ACTIVE;
        }
        idle_delay(
            self.window_active,
            self.visible_file_slots().iter().any(Option::is_some),
        )
    }
}

fn idle_delay(focused: bool, watching: bool) -> Duration {
    // Native changes are debounced by the file watcher, then drained here.
    Duration::from_millis(match (focused, watching) {
        (_, true) => 66,
        (true, false) => 200,
        (false, false) => 500,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        future::{pending, ready},
        task::Context,
    };

    #[test]
    fn idle_delay_keeps_file_notifications_responsive_in_the_background() {
        assert_eq!(idle_delay(true, false), Duration::from_millis(200));
        assert_eq!(idle_delay(false, false), Duration::from_millis(500));
        for focused in [true, false] {
            assert_eq!(idle_delay(focused, true), Duration::from_millis(66));
        }
    }

    #[cfg(feature = "ui-tests")]
    #[gpui_kit::test]
    fn running_and_queued_turns_override_idle_backoff(cx: &mut gpui_kit::TestAppContext) {
        use crate::app::queue::tests::{fixture, running};
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "poll-wake");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let mut last_busy = Instant::now() - QUIET;
                let _sender = running(app, 1);
                assert_eq!(app.poll_delay(&mut last_busy), ACTIVE);
                assert!(last_busy.elapsed() < QUIET);
                app.input
                    .update(cx, |input, cx| input.set_value("next", window, cx));
                app.send_prompt(window, cx);
                assert_eq!(app.poll_delay(&mut last_busy), SAVING);
                app.persistence.flush();
            })
        });
    }

    #[test]
    fn idle_wake_coalesces_and_never_leaks_into_the_next_timer() {
        let wake = PollWake::default();
        let mut cx = Context::from_waker(Waker::noop());
        wake.interrupt();
        let mut wait = std::pin::pin!(wake.wait(pending()));
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        assert!(wait.as_mut().poll(&mut cx).is_pending());
        wake.interrupt();
        wake.interrupt();
        assert_eq!(wait.as_mut().poll(&mut cx), Poll::Ready(true));
        let mut next = std::pin::pin!(wake.wait(ready(())));
        assert_eq!(next.as_mut().poll(&mut cx), Poll::Ready(false));
        assert!(wake.0.take().is_none());
    }
}
