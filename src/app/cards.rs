//! Knowledge cards: reply footer action, rail feedback and session links.
//! Cards are snapshots; see docs/design/knowledge-cards.md.
use super::glyph_swap::GlyphSwap;
use super::*;
use crate::cards::{AddOutcome, CardSession, Draft, Format};
use crate::notifications::Target;
use conduit::plugins::{builtins, ids::ViewId};
use gpui_kit::component::notification::Notification;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(super) mod motion;
mod panel;
mod selection;
#[cfg(all(test, feature = "ui-tests"))]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NavFeedback {
    Added,
    Duplicate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CardGlyph {
    Idle,
    Added,
    Duplicate,
}

#[derive(Default)]
pub(super) struct Ui {
    panel: Option<Entity<panel::CardsPanel>>,
    /// Reply buttons that have been clicked; others render a static glyph.
    glyphs: RefCell<HashMap<SharedString, GlyphSwap<CardGlyph>>>,
    /// Bumped on every deck change or feedback so dependent views refresh.
    pub(super) revision: u64,
    /// Latest rail feedback; `true` when it waits for a flying card to land.
    feedback: Option<(NavFeedback, u64, bool)>,
    /// Window bounds of the rail icon, recorded while painting the rail.
    rail_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    flight: Option<Flight>,
    /// Milestone confetti: (milestone, seq, waits for a flight to land).
    milestone: Option<(usize, u64, bool)>,
    selection: Option<selection::Menu>,
    seq: u64,
}

#[derive(Clone, Copy)]
struct Flight {
    from: Point<Pixels>,
    to: Point<Pixels>,
    seq: u64,
}

const GLYPH_LIMIT: usize = 32;

fn reply_card_ids(session_id: u64, key: &str) -> (SharedString, SharedString) {
    (
        SharedString::from(format!("reply-card-{session_id}-{key}")),
        SharedString::from(format!("reply-card-dup-{session_id}-{key}")),
    )
}

fn card_glyph(state: CardGlyph, scale: f32, offset: f32, opacity: f32) -> AnyElement {
    let icon = Icon::new(match state {
        CardGlyph::Idle => FullIconName::BookmarkPlus,
        CardGlyph::Added | CardGlyph::Duplicate => FullIconName::BookmarkCheck,
    })
    .size(px(14. * scale));
    let icon = match state {
        CardGlyph::Idle => icon,
        CardGlyph::Added => icon.text_color(rgb(palette().diff_add_text)),
        CardGlyph::Duplicate => icon.text_color(rgb(palette().highlight_text)),
    };
    div()
        .absolute()
        .size_full()
        .left_0()
        .top(px(offset))
        .flex()
        .items_center()
        .justify_center()
        .opacity(opacity)
        .child(icon)
        .into_any_element()
}

fn session_target(session: &CardSession) -> Target {
    Target::Session {
        workspace: session.workspace.clone(),
        session: session.id,
        created_at: session.created_at,
        native_id: session.native_id.clone(),
    }
}

impl ConduitApp {
    /// Session identity for a new card; remote and unknown sessions have none.
    fn card_session(&self, session_id: u64) -> Option<CardSession> {
        let Target::Session {
            workspace,
            session,
            created_at,
            native_id,
        } = self.session_notice_target(session_id)?
        else {
            return None;
        };
        Some(CardSession {
            workspace,
            id: session,
            created_at,
            native_id,
            title: self
                .session(session_id)
                .map(|record| record.title.trim().to_owned())
                .unwrap_or_default(),
        })
    }

    pub(super) fn card_session_available(&self, session: &CardSession) -> bool {
        self.notification_session_index(&session_target(session))
            .is_some()
    }

    pub(super) fn open_card_session(
        &mut self,
        session: &CardSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let archived = self
            .store
            .workspaces
            .iter()
            .find(|workspace| workspace.path == session.workspace)
            .and_then(|workspace| workspace.sessions.iter().find(|s| s.id == session.id))
            .is_some_and(|record| record.archived);
        if archived && !self.show_archived {
            self.show_archived = true;
            self.collapsed_workspaces.remove(&session.workspace);
            self.refresh_sidebar();
        }
        if !self.open_session_target(&session_target(session), window, cx) {
            window.push_notification(
                Notification::warning(conduit::i18n::text_static("cards.session_missing")),
                cx,
            );
        }
        cx.notify();
    }

    fn bump_cards(&mut self, feedback: Option<NavFeedback>, cx: &mut Context<Self>) {
        self.cards.revision = self.cards.revision.wrapping_add(1);
        self.plugins.cards_revision = self.cards.revision;
        if let Some(feedback) = feedback {
            self.cards.feedback = Some((feedback, self.cards.revision, false));
        }
        cx.notify();
    }

    /// Launches a mini card from `origin` toward the rail icon, if visible.
    fn launch_card(&mut self, origin: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(target) = self.cards.rail_bounds.get() else {
            return;
        };
        if cx.reduce_motion() {
            return;
        }
        self.cards.seq = self.cards.seq.wrapping_add(1);
        self.cards.flight = Some(Flight {
            from: origin,
            to: target.center(),
            seq: self.cards.seq,
        });
        if let Some(feedback) = &mut self.cards.feedback {
            feedback.2 = true;
        }
        let seq = self.cards.seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::FLIGHT).await;
            let _ = this.update(cx, |this, cx| {
                if this.cards.flight.is_some_and(|flight| flight.seq == seq) {
                    this.cards.flight = None;
                    this.bump_cards(None, cx);
                }
            });
        })
        .detach();
    }

    /// Adds a card with rail feedback and duplicate/truncation hints.
    pub(super) fn add_card(
        &mut self,
        draft: Draft,
        origin: Option<Point<Pixels>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AddOutcome {
        if !self.writable || self.closing {
            window.push_notification(
                Notification::warning(conduit::i18n::text_static("cards.unavailable")),
                cx,
            );
            return AddOutcome::Empty;
        }
        let outcome = self.store.cards.add(draft, unix_now());
        match outcome {
            AddOutcome::Added { truncated, .. } => {
                let milestone = self.store.cards.take_milestone();
                self.persist();
                self.bump_cards(Some(NavFeedback::Added), cx);
                if let Some(origin) = origin {
                    self.launch_card(origin, cx);
                }
                if let Some(milestone) = milestone {
                    self.celebrate(milestone, window, cx);
                }
                if truncated {
                    window.push_notification(
                        Notification::warning(conduit::i18n::text_static("cards.truncated")),
                        cx,
                    );
                }
            }
            AddOutcome::Duplicate(existing) => {
                self.bump_cards(Some(NavFeedback::Duplicate), cx);
                let app = cx.entity().downgrade();
                window.push_notification(
                    Notification::info(conduit::i18n::text_static("cards.duplicate_view"))
                        .on_click(move |_, window, cx| {
                            let app = app.clone();
                            window.defer(cx, move |window, cx| {
                                let _ =
                                    app.update(cx, |app, cx| app.reveal_card(existing, window, cx));
                            });
                        }),
                    cx,
                );
            }
            AddOutcome::Empty => {}
        }
        outcome
    }

    pub(super) fn add_reply_card(
        &mut self,
        session_id: u64,
        index: usize,
        key: &str,
        origin: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(body) = self
            .session(session_id)
            .map(|session| chat::assistant_reply_text(session, index))
        else {
            return;
        };
        let draft = Draft {
            body,
            format: Format::Markdown,
            session: self.card_session(session_id),
        };
        let (added, duplicate) = reply_card_ids(session_id, key);
        let shown = match self.add_card(draft, Some(origin), window, cx) {
            AddOutcome::Added { .. } => added.clone(),
            AddOutcome::Duplicate(_) => duplicate,
            AddOutcome::Empty => return,
        };
        {
            let mut glyphs = self.cards.glyphs.borrow_mut();
            if glyphs.len() >= GLYPH_LIMIT && !glyphs.contains_key(&added) {
                glyphs.clear();
            }
            glyphs
                .entry(added)
                .or_insert_with(|| GlyphSwap::seeded(CardGlyph::Idle));
        }
        // Reuses the copy feedback timer, which also invalidates the timeline cache.
        self.show_copied(shown, window, cx);
    }

    /// The bookmark button in a completed reply footer.
    pub(super) fn reply_card_button(
        &self,
        session_id: u64,
        index: usize,
        key: &str,
        cx: &mut Context<Self>,
    ) -> Button {
        let (added, duplicate) = reply_card_ids(session_id, key);
        let state = match self.copied_action.as_ref() {
            Some(id) if *id == added => CardGlyph::Added,
            Some(id) if *id == duplicate => CardGlyph::Duplicate,
            _ => CardGlyph::Idle,
        };
        let tooltip = conduit::i18n::text_static(match state {
            CardGlyph::Idle => "cards.add_reply",
            CardGlyph::Added => "cards.added",
            CardGlyph::Duplicate => "cards.duplicate_short",
        });
        let glyph = match self.cards.glyphs.borrow().get(&added) {
            Some(swap) => swap.render("reply-card-glyph", state, 14., cx, card_glyph),
            None => div()
                .relative()
                .size(px(14.))
                .flex_shrink_0()
                .child(card_glyph(state, 1., 0., 1.))
                .into_any_element(),
        };
        let key = key.to_owned();
        Button::new(added)
            .ghost()
            .small()
            .compact()
            .size(px(24.))
            .tooltip(tooltip)
            .accessibility_label(tooltip)
            .cursor_pointer()
            .child(glyph)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                this.add_reply_card(session_id, index, &key, event.position(), window, cx);
            }))
    }

    fn celebrate(&mut self, milestone: usize, window: &mut Window, cx: &mut Context<Self>) {
        window.push_notification(
            Notification::success(conduit::i18n::format(
                "cards.milestone",
                &[("count", milestone.to_string())],
            )),
            cx,
        );
        if cx.reduce_motion() {
            return;
        }
        self.cards.seq = self.cards.seq.wrapping_add(1);
        let seq = self.cards.seq;
        let delayed = self.cards.flight.is_some();
        self.cards.milestone = Some((milestone, seq, delayed));
        let total = motion::CONFETTI
            + if delayed {
                motion::FLIGHT
            } else {
                Duration::ZERO
            };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(total).await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .cards
                    .milestone
                    .is_some_and(|(_, current, _)| current == seq)
                {
                    this.cards.milestone = None;
                    this.bump_cards(None, cx);
                }
            });
        })
        .detach();
    }

    fn cards_writable(&self) -> bool {
        self.writable && !self.closing
    }

    fn commit_cards(&mut self, cx: &mut Context<Self>) {
        self.persist();
        self.bump_cards(None, cx);
    }

    pub(super) fn set_card_starred(&mut self, id: u64, starred: bool, cx: &mut Context<Self>) {
        if self.cards_writable() && self.store.cards.set_starred(id, starred) {
            self.commit_cards(cx);
        }
    }

    pub(super) fn edit_card(
        &mut self,
        id: u64,
        title: &str,
        body: &str,
        cx: &mut Context<Self>,
    ) -> crate::cards::EditOutcome {
        if !self.cards_writable() {
            return crate::cards::EditOutcome::Missing;
        }
        let outcome = self.store.cards.edit(id, title, body);
        if matches!(outcome, crate::cards::EditOutcome::Saved { .. }) {
            self.commit_cards(cx);
        }
        outcome
    }

    pub(super) fn remove_card(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Option<(usize, crate::cards::Card)> {
        if !self.cards_writable() {
            return None;
        }
        let removed = self.store.cards.remove(id)?;
        self.commit_cards(cx);
        Some(removed)
    }

    pub(super) fn restore_card(
        &mut self,
        index: usize,
        card: crate::cards::Card,
        cx: &mut Context<Self>,
    ) {
        if self.cards_writable() {
            self.store.cards.restore(index, card);
            self.commit_cards(cx);
        }
    }

    /// Opens the cards navigation and highlights one card.
    pub(super) fn reveal_card(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.open_navigation(&ViewId::new(builtins::CARDS).unwrap(), cx);
        let deck = &self.store.cards;
        let position = deck
            .search("", false)
            .iter()
            .position(|&index| deck.cards[index].id == id);
        let panel = self.cards_panel(cx);
        panel.update(cx, |panel, cx| panel.reveal(id, position, window, cx));
    }

    fn cards_panel(&mut self, cx: &mut Context<Self>) -> Entity<panel::CardsPanel> {
        if let Some(panel) = &self.cards.panel {
            return panel.clone();
        }
        // The app is mid-update here, so pass state instead of reading it.
        let app = cx.entity();
        let revision = self.cards.revision;
        let panel = cx.new(|cx| panel::CardsPanel::new(app, revision, cx));
        self.cards.panel = Some(panel.clone());
        panel
    }

    pub(super) fn render_cards_navigation(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.cards_panel(cx).into_any_element()
    }

    /// Wraps the rail button with the latest add/duplicate motion and records
    /// its window bounds as the landing target for flying cards.
    pub(super) fn cards_rail_motion(
        &self,
        button: AnyElement,
        cx: &App,
    ) -> (AnyElement, Option<AnyElement>) {
        let bounds = self.cards.rail_bounds.clone();
        let recorder = canvas(move |rect, _, _| bounds.set(Some(rect)), |_, _, _, _| {})
            .absolute()
            .size_full();
        let wrapper = div().relative().child(button).child(recorder);
        let Some((feedback, revision, delayed)) =
            self.cards.feedback.filter(|_| !cx.reduce_motion())
        else {
            return (wrapper.into_any_element(), None);
        };
        // When a card is flying in, the hop waits until it lands.
        let delay = if delayed {
            motion::FLIGHT
        } else {
            Duration::ZERO
        };
        match feedback {
            NavFeedback::Added => {
                let total = delay + motion::NAV_ADDED;
                let hop = wrapper
                    .with_animation(
                        ("cards-rail-hop", revision),
                        Animation::new(total),
                        move |el, p| el.top(px(motion::hop(motion::after(p, delay, total)))),
                    )
                    .into_any_element();
                let badge = div()
                    .debug_selector(|| "nav-cards-plus-one".into())
                    .absolute()
                    .top(px(-2.))
                    .right(px(1.))
                    .text_size(ui_text_size(10.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(palette().diff_add_text))
                    .child("+1")
                    .with_animation(
                        ("cards-rail-plus-one", revision),
                        Animation::new(total),
                        move |el, p| {
                            let (offset, opacity) =
                                motion::plus_one(motion::after(p, delay, total));
                            el.mt(px(offset)).opacity(opacity)
                        },
                    )
                    .into_any_element();
                (hop, Some(badge))
            }
            NavFeedback::Duplicate => (
                wrapper
                    .with_animation(
                        ("cards-rail-shake", revision),
                        Animation::new(motion::NAV_DUPLICATE),
                        |el, p| el.left(px(motion::shake(p))),
                    )
                    .into_any_element(),
                None,
            ),
        }
    }

    /// One confetti burst from the rail icon when a milestone is reached.
    pub(super) fn cards_confetti_overlay(&self) -> Option<AnyElement> {
        let (_, seq, delayed) = self.cards.milestone?;
        let center = self.cards.rail_bounds.get()?.center();
        let delay = if delayed {
            motion::FLIGHT
        } else {
            Duration::ZERO
        };
        let total = delay + motion::CONFETTI;
        let burst = div()
            .debug_selector(|| "card-confetti".into())
            .relative()
            .with_animation(
                ("card-confetti", seq),
                Animation::new(total),
                move |el, p| {
                    let p = motion::after(p, delay, total);
                    el.children((0..motion::CONFETTI_PIECES).map(|piece| {
                        let (dx, dy, opacity, color) = motion::confetti(p, piece);
                        div()
                            .absolute()
                            .left(px(dx))
                            .top(px(dy))
                            .size(px(if piece % 3 == 0 { 6. } else { 4. }))
                            .rounded(px(if piece % 2 == 0 { 3. } else { 1. }))
                            .bg(rgb(color))
                            .opacity(if p <= 0. { 0. } else { opacity })
                    }))
                },
            );
        Some(
            deferred(anchored().position(center).child(burst))
                .with_priority(3)
                .into_any_element(),
        )
    }

    /// The mini card in flight, drawn above everything from the rail view.
    pub(super) fn cards_flight_overlay(&self) -> Option<AnyElement> {
        let flight = self.cards.flight?;
        let target = (
            f32::from(flight.to.x - flight.from.x),
            f32::from(flight.to.y - flight.from.y),
        );
        let (frame, glow) = motion::Rarity::Legendary.frame();
        let card = div()
            .debug_selector(|| "card-flight".into())
            .relative()
            .rounded(px(5.))
            .border_2()
            .border_color(rgb(frame))
            .bg(linear_gradient(
                160.,
                linear_color_stop(rgb(glow), 0.),
                linear_color_stop(rgb(frame), 1.),
            ))
            .shadow_md()
            .with_animation(
                ("card-flight", flight.seq),
                Animation::new(motion::FLIGHT),
                move |el, p| {
                    let (x, y, scale, opacity) = motion::flight(p, target);
                    el.left(px(x - 14. * scale))
                        .top(px(y - 18. * scale))
                        .w(px(28. * scale))
                        .h(px(36. * scale))
                        .opacity(opacity)
                },
            );
        Some(
            deferred(anchored().position(flight.from).child(card))
                .with_priority(3)
                .into_any_element(),
        )
    }
}
