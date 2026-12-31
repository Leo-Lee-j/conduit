//! Suspend a hidden canvas without unloading its frames or directory watches.
use super::*;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::WindowsAndMessaging::IsIconic;

const HIDE_DELAY: Duration = Duration::from_secs(30);

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) enum Sleep {
    #[default]
    Awake,
    Hidden(Instant),
    Pending,
    // Resume was requested while the completion handler was outstanding.
    Cancelling,
    Suspended,
    Declined,
}

impl Sleep {
    pub(super) fn paused(&self) -> bool {
        matches!(self, Self::Pending | Self::Suspended)
    }

    fn begin(&mut self, now: Instant, minimized: bool) -> bool {
        if *self == Self::Awake {
            *self = Self::Hidden(now);
        }
        if let Self::Hidden(since) = self
            && (minimized || now.duration_since(*since) >= HIDE_DELAY)
        {
            *self = Self::Pending;
            return true;
        }
        false
    }

    fn wake(&mut self) -> bool {
        let resume = self.paused();
        *self = match self {
            Self::Pending | Self::Cancelling => Self::Cancelling,
            _ => Self::Awake,
        };
        resume
    }

    // Return true if a late success must be undone. Never have two requests
    // pending on the same controller, even across rapid hide/show cycles.
    fn complete(&mut self, success: bool) -> bool {
        if *self == Self::Cancelling {
            *self = Self::Awake;
            return success;
        }
        *self = if success {
            Self::Suspended
        } else {
            Self::Declined
        };
        false
    }
}

impl Preview {
    pub fn needs_fast_poll(&self) -> bool {
        let state = self.0.borrow();
        !state.closed && (state.visible || !state.canvas_ready || state.overlay.painted)
    }

    pub fn visible(&self, requested: bool) {
        let (controller, visible, changed, suspend, resume) = {
            let mut state = self.0.borrow_mut();
            if state.closed {
                return;
            }
            // Losing focus alone does not hide the artwork.
            let minimized = state
                .parent
                .is_some_and(|parent| unsafe { IsIconic(parent.0) != 0 });
            let visible = requested && !minimized && !state.overlay.painted;
            let changed = state.visible != visible;
            state.visible = visible;
            let keep_awake = !minimized && (requested || state.overlay.painted);
            let resume = keep_awake && state.sleep.wake();
            let suspend = !keep_awake
                && state.canvas_ready
                && state.controller.is_some()
                && state.sleep.begin(Instant::now(), minimized);
            if !changed && !suspend && !resume {
                return;
            }
            (state.controller.clone(), visible, changed, suspend, resume)
        };
        let Some(controller) = controller else { return };
        if resume {
            restore(&controller);
        }
        if changed {
            // TrySuspend requires a hidden controller. A failed hide is safe to skip.
            if unsafe { controller.SetIsVisible(visible) }.is_err() {
                let mut state = self.0.borrow_mut();
                state.visible = !visible;
                if suspend {
                    state.sleep.complete(false);
                }
                return;
            }
        }
        if suspend && !self.try_suspend(&controller) {
            self.0.borrow_mut().sleep.complete(false);
        }
    }

    pub(super) fn wake_for_script(&self) {
        let controller = {
            let mut state = self.0.borrow_mut();
            if state.closed || !state.sleep.wake() {
                return;
            }
            state.controller.clone()
        };
        if let Some(controller) = controller {
            restore(&controller);
        }
    }

    fn try_suspend(&self, controller: &ICoreWebView2Controller) -> bool {
        let Ok(view) = (unsafe { controller.CoreWebView2() }) else {
            return false;
        };
        let Ok(audio) = view.cast::<ICoreWebView2_8>() else {
            return false;
        };
        let mut playing = windows::core::BOOL::default();
        if unsafe { audio.IsDocumentPlayingAudio(&mut playing) }.is_err() || playing.as_bool() {
            return false;
        }
        let Ok(view) = view.cast::<ICoreWebView2_3>() else {
            return false;
        };
        let owner = Rc::downgrade(&self.0);
        let callback = TrySuspendCompletedHandler::create(Box::new(move |result, suspended| {
            let Some(owner) = owner.upgrade() else {
                return Ok(());
            };
            let success = result.is_ok() && suspended;
            let (controller, undo) = {
                let mut state = owner.borrow_mut();
                if state.closed {
                    return Ok(());
                }
                let undo = state.sleep.complete(success);
                (state.controller.clone(), undo)
            };
            if let Some(controller) = controller {
                if undo {
                    restore(&controller);
                } else if success {
                    memory_target(&controller, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
                }
            }
            Ok(())
        }));
        unsafe { view.TrySuspend(&callback).is_ok() }
    }
}

fn restore(controller: &ICoreWebView2Controller) {
    memory_target(controller, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
    if let Ok(view) =
        unsafe { controller.CoreWebView2() }.and_then(|view| view.cast::<ICoreWebView2_3>())
    {
        let _ = unsafe { view.Resume() };
    }
}

fn memory_target(
    controller: &ICoreWebView2Controller,
    level: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL,
) {
    if let Ok(view) =
        unsafe { controller.CoreWebView2() }.and_then(|view| view.cast::<ICoreWebView2_19>())
    {
        let _ = unsafe { view.SetMemoryUsageTargetLevel(level) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_sleep_requires_continuous_hiding_and_resumes_once() {
        let now = Instant::now();
        let mut sleep = Sleep::default();
        assert!(!sleep.begin(now, false));
        assert!(!sleep.begin(now + HIDE_DELAY - Duration::from_millis(1), false));
        assert!(!sleep.wake());
        assert!(!sleep.begin(now + HIDE_DELAY, false));
        assert!(sleep.begin(now + HIDE_DELAY * 2, false));
        assert!(!sleep.complete(true));
        assert!(sleep.paused());
        assert!(sleep.wake());
        assert!(!sleep.wake());
    }

    #[test]
    fn preview_sleep_undoes_late_success_and_does_not_spin_on_failure() {
        let now = Instant::now();
        let mut sleep = Sleep::default();
        assert!(sleep.begin(now, true));
        assert!(sleep.wake());
        assert!(!sleep.begin(now, true));
        assert!(sleep.complete(true));
        assert_eq!(sleep, Sleep::Awake);
        assert!(sleep.begin(now, true));
        assert!(!sleep.complete(false));
        assert!(!sleep.begin(now + HIDE_DELAY, true));
        assert!(!sleep.wake());
        assert!(sleep.begin(now, true));
    }
}
