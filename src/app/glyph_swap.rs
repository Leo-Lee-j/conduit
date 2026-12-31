//! Shared glyph replacement motion; see docs/ui-motion.md.
use super::*;
use std::cell::RefCell;

const DURATION: Duration = Duration::from_millis(300);

struct Transition<T> {
    current: T,
    previous: T,
    changed_at: Instant,
    revision: u64,
}

pub(super) struct GlyphSwap<T>(RefCell<Option<Transition<T>>>);

impl<T> Default for GlyphSwap<T> {
    fn default() -> Self {
        Self(RefCell::new(None))
    }
}

impl<T: Copy + PartialEq + 'static> GlyphSwap<T> {
    /// A slot that has already shown `value`, so the first change animates.
    /// Use when the slot is created by the action that changes it.
    pub(super) fn seeded(value: T) -> Self {
        let now = Instant::now();
        Self(RefCell::new(Some(Transition {
            current: value,
            previous: value,
            changed_at: now.checked_sub(DURATION).unwrap_or(now),
            revision: 0,
        })))
    }

    /// `glyph` receives the value, scale, vertical offset in px, and opacity.
    pub(super) fn render(
        &self,
        id: &'static str,
        current: T,
        size: f32,
        cx: &App,
        glyph: impl Fn(T, f32, f32, f32) -> AnyElement + 'static,
    ) -> AnyElement {
        let now = Instant::now();
        let mut stored = self.0.borrow_mut();
        let animation = stored.get_or_insert(Transition {
            current,
            previous: current,
            changed_at: now,
            revision: 0,
        });
        if animation.current != current {
            animation.previous = animation.current;
            animation.current = current;
            animation.changed_at = now;
            animation.revision += 1;
        }
        let slot = div()
            .id(id)
            .test_support()
            .relative()
            .size(px(size))
            .flex_shrink_0();
        if cx.reduce_motion()
            || animation.previous == current
            || now.duration_since(animation.changed_at) >= DURATION
        {
            return slot.child(glyph(current, 1., 0., 1.)).into_any_element();
        }
        let previous = animation.previous;
        slot.with_animation(
            (id, animation.revision),
            Animation::new(DURATION),
            move |slot, progress| {
                let exit = (progress / 0.4).min(1.);
                let enter = ((progress - 0.25) / 0.75).clamp(0., 1.);
                let pop = 1. + 3.4 * (enter - 1.).powi(3) + 2.4 * (enter - 1.).powi(2);
                slot.when(exit < 1., |slot| {
                    slot.child(glyph(previous, 1. - 0.2 * exit, -4. * exit, 1. - exit))
                })
                .child(glyph(
                    current,
                    0.7 + 0.3 * pop,
                    4. * (1. - pop),
                    (enter * 4.).min(1.),
                ))
            },
        )
        .into_any_element()
    }
}
