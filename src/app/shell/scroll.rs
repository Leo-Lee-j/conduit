//! Wheel movement uses message anchors, never a sum with zero-height unknown rows.
use super::*;

fn same(a: ListOffset, b: ListOffset) -> bool {
    a.item_ix == b.item_ix && a.offset_in_item == b.offset_in_item
}

fn start() -> ListOffset {
    ListOffset {
        item_ix: 0,
        offset_in_item: px(0.),
    }
}

fn at_end(scroll: &ListState) -> bool {
    let top = scroll.logical_scroll_top();
    let count = scroll.item_count();
    if top.item_ix >= count {
        return true;
    }
    // Top-aligned lists retain the visible anchor after laying out the tail.
    // Earlier history can still be unmeasured, so checking the total height is
    // insufficient. Every row from this anchor to the end must be measured.
    let viewport = scroll.viewport_bounds();
    viewport.size.height > px(0.)
        && scroll
            .bounds_for_item(count - 1)
            .is_some_and(|last| last.bottom() <= viewport.bottom() + px(1.))
        && (top.item_ix..count).all(|index| scroll.bounds_for_item(index).is_some())
}

fn viewport_top(scroll: &ListState) -> ListOffset {
    let mut top = ListOffset {
        item_ix: scroll.item_count(),
        offset_in_item: px(0.),
    };
    let mut remaining = scroll.viewport_bounds().size.height;
    scroll.scroll_to(start());
    while top.item_ix > 0 && remaining > px(0.) {
        let Some(bounds) = scroll.bounds_for_item(top.item_ix - 1) else {
            break;
        };
        top.item_ix -= 1;
        remaining -= bounds.size.height;
    }
    top.offset_in_item = (-remaining).max(px(0.));
    top
}

struct Pending {
    target: ListOffset,
    displayed: ListOffset,
}

#[derive(Default)]
pub(super) struct Wheel {
    pending: Option<Pending>,
    context: Option<(Option<u64>, u64)>,
    toward_bottom: bool,
}

impl Wheel {
    pub(super) fn is_pending(
        &self,
        app: &ConduitApp,
        source: &TimelineSource,
        scroll: &ListState,
    ) -> bool {
        self.context == Some(source.context(app))
            && !source.navigating(app)
            && self
                .pending
                .as_ref()
                .is_some_and(|pending| same(pending.displayed, scroll.logical_scroll_top()))
    }

    pub(super) fn resume_follow(
        &self,
        app: &ConduitApp,
        source: &TimelineSource,
        scroll: &ListState,
    ) -> bool {
        self.toward_bottom
            && self.context == Some(source.context(app))
            && self.pending.is_none()
            && !source.navigating(app)
            && at_end(scroll)
    }

    // A session switch or a rebuilt row map can reuse the same numeric offset.
    // Never carry a deferred gesture into that new transcript.
    pub(super) fn sync(&mut self, app: &ConduitApp, source: &TimelineSource) {
        let context = source.context(app);
        if self.context != Some(context) || source.navigating(app) {
            self.pending = None;
            self.toward_bottom = false;
            self.context = Some(context);
        }
    }

    /// Return whether a downward packet leaves an already-settled bottom alone.
    pub(super) fn apply(&mut self, scroll: &ListState, origin: ListOffset, delta: Pixels) -> bool {
        self.toward_bottom = delta < px(0.);
        let pending = self.pending.take().filter(|p| same(p.displayed, origin));
        // The built-in handler has already changed the list. Test the captured
        // anchor, not that handler's result or an unresolved wheel target.
        scroll.scroll_to(origin);
        if pending.is_none() && delta < px(0.) && at_end(scroll) {
            // Discard overscroll instead of toggling follow off and back on.
            // That toggle inserts the latest-message row above the composer,
            // resizing the transcript for one frame on every wheel packet.
            scroll.scroll_to_end();
            return true;
        }
        // Restore the valid viewport anchor after the built-in list handler.
        // Keep the gesture separate until layout can resolve every crossed row.
        let displayed = if origin.item_ix >= scroll.item_count() {
            viewport_top(scroll)
        } else {
            origin
        };
        let mut top = pending.map_or(displayed, |p| p.target);
        top.offset_in_item -= delta;
        if top.item_ix == 0 {
            top.offset_in_item = top.offset_in_item.max(px(0.));
        }
        scroll.scroll_to(displayed);
        self.pending = Some(Pending {
            target: top,
            displayed,
        });
        false
    }

    pub(super) fn prepare(
        &mut self,
        scroll: &ListState,
        app: &WeakEntity<ConduitApp>,
        rows: &TimelineRows,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let source = &rows.source;
        if let Some(app) = app.upgrade() {
            self.sync(app.read(cx), source);
            // Top alignment resolves the final visible anchor during list layout.
            // Reference panes have no poll_streams hook, so also check the last
            // completed layout before returning when there is no pending wheel.
            if matches!(source, TimelineSource::Session(_))
                && self.resume_follow(app.read(cx), source, scroll)
            {
                app.update(cx, |app, cx| source.scrolled(scroll, true, app, cx));
            }
        }
        let Some(pending) = self.pending.take() else {
            return;
        };
        if !same(pending.displayed, scroll.logical_scroll_top()) {
            return;
        }
        let mut top = pending.target;
        let mut waiting = false;
        while top.offset_in_item < px(0.) && top.item_ix > 0 {
            let Some(height) = measure(app, rows, top.item_ix - 1, bounds.size.width, window, cx)
            else {
                waiting = true;
                break;
            };
            top.item_ix -= 1;
            top.offset_in_item += height;
        }
        if top.item_ix == 0 {
            top.offset_in_item = top.offset_in_item.max(px(0.));
        }
        while !waiting && top.item_ix < scroll.item_count() && top.offset_in_item > px(0.) {
            let Some(height) = measure(app, rows, top.item_ix, bounds.size.width, window, cx)
            else {
                waiting = true;
                break;
            };
            if top.offset_in_item < height {
                break;
            }
            top.offset_in_item -= height;
            top.item_ix += 1;
        }
        if waiting {
            // The keyed Markdown state notifies the timeline when its parser
            // finishes. Keep the remaining distance and the last valid anchor.
            // Retain the painted viewport until every crossed row is ready.
            // Showing the partially resolved target would jump to an empty
            // Markdown row and then jump again when its parser finishes.
            let displayed = pending.displayed;
            self.pending = Some(Pending {
                target: top,
                displayed,
            });
            scroll.scroll_to(displayed);
        } else {
            scroll.scroll_to(top);
        }
        // Row crossings now happen during layout, after the wheel listener.
        // Each source owns its marker and follow intent. Reference timelines
        // have no main poll_streams hook to resume follow after this resolves.
        let _ = app.update(cx, |app, cx| {
            if matches!(source, TimelineSource::Session(_))
                && self.resume_follow(app, source, scroll)
            {
                source.scrolled(scroll, true, app, cx);
            } else {
                source.refresh_active(app, cx);
            }
        });
    }
}

fn measure(
    app: &WeakEntity<ConduitApp>,
    rows: &TimelineRows,
    index: usize,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Option<Pixels> {
    let source = &rows.source;
    let (mut element, markdown, text) = app
        .update(cx, |app, cx| {
            let text = source
                .id(app)
                .and_then(|id| app.session(id))
                .and_then(|session| {
                    let item = session.messages.get(source.message(app, index))?;
                    matches!(item.kind, ItemKind::Assistant | ItemKind::Reasoning)
                        .then(|| chat::message_markdown(item, session.provider).into_owned())
                });
            let (element, markdown) = rows.render(app, index, window, cx);
            (element, markdown, text)
        })
        .ok()?;
    let height = element
        .layout_as_root(
            size(AvailableSpace::Definite(width), AvailableSpace::MinContent),
            window,
            cx,
        )
        .height;
    // Large Markdown documents parse asynchronously, initially laying out as
    // an empty element. That height must never consume the user's wheel delta.
    if let (Some(markdown), Some(text)) = (markdown, text)
        && markdown.read(cx).rendered_text().source() != text
    {
        return None;
    }
    Some(height)
}
