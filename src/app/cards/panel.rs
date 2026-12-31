//! Cards navigation view: a collectible card binder over the global deck.
//! The grid shows card faces; clicking one flips it into a large inspect view.
use super::motion::{self, Rarity};
use super::*;
use crate::cards::{EditOutcome, Format};

mod face;
mod view;

struct Editor {
    id: u64,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    error: Option<&'static str>,
}

/// Lightweight per-render copy; the full body is cloned only when inspected.
#[derive(Clone)]
struct Row {
    id: u64,
    hash: u64,
    heading: String,
    preview: String,
    starred: bool,
    created_at: u64,
    format: Format,
    rarity: Rarity,
    stars: usize,
    session: Option<(String, u64, bool)>,
    body: Option<String>,
}

#[derive(Clone, Copy)]
struct Inspect {
    id: u64,
    seq: u64,
    started: Instant,
    /// Dealt by a random draw: card backs shuffle before it expands.
    drawn: bool,
    /// Opened from a tile or a draw: grows from tile size. Otherwise (arrow
    /// keys, previous / next) the card flips in place.
    expanding: bool,
}

/// What the inspect pane shows at a moment of the opening animation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Shuffle,
    Expand,
    Flip,
    Full,
}

impl Inspect {
    fn phase(&self, now: Instant) -> Phase {
        let elapsed = now.saturating_duration_since(self.started);
        let shuffle = if self.drawn {
            motion::SHUFFLE
        } else {
            Duration::ZERO
        };
        if elapsed < shuffle {
            Phase::Shuffle
        } else if self.expanding {
            if elapsed < shuffle + motion::EXPAND {
                Phase::Expand
            } else {
                Phase::Full
            }
        } else if elapsed < shuffle + motion::FLIP {
            Phase::Flip
        } else {
            Phase::Full
        }
    }
}

/// SplitMix64 over the clock and a sequence number; good enough for draws.
fn roll(seq: u64) -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_nanos() as u64)
        .unwrap_or(0);
    let mut z = nanos ^ seq.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

pub(in crate::app) struct CardsPanel {
    app: WeakEntity<ConduitApp>,
    focus: FocusHandle,
    _observe: Subscription,
    seen: u64,
    search: Option<(Entity<InputState>, Subscription)>,
    starred_only: bool,
    editor: Option<Editor>,
    /// (query, starred only, deck revision) → matching deck indices.
    filtered: Option<(String, bool, u64, Vec<usize>)>,
    inspecting: Option<Inspect>,
    removing: Option<(u64, u64)>,
    reveal: Option<(u64, u64)>,
    star_pop: Option<(u64, u64)>,
    /// Tile whose hover shine is playing.
    shine: Option<(u64, u64)>,
    seq: u64,
    scroll: ScrollHandle,
    /// Column count of the last rendered grid, used to map reveals to rows.
    grid_columns: usize,
}

const PREVIEW_CHARS: usize = 160;

fn preview(body: &str) -> String {
    let mut text = String::new();
    for word in body.split_whitespace() {
        let word = word.trim_start_matches(['#', '>', '*', '`']);
        if word.is_empty() {
            continue;
        }
        if text.chars().count() >= PREVIEW_CHARS {
            text.push('…');
            break;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        text.push_str(word);
    }
    text
}

fn card_date(secs: u64, full: bool) -> String {
    chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format(if full { "%Y-%m-%d %H:%M" } else { "%m-%d" })
                .to_string()
        })
        .unwrap_or_default()
}

impl CardsPanel {
    pub(super) fn new(app: Entity<ConduitApp>, seen: u64, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&app, |panel, app, cx| {
            let revision = app.read(cx).cards.revision;
            if revision != panel.seen {
                panel.seen = revision;
                cx.notify();
            }
        });
        Self {
            app: app.downgrade(),
            focus: cx.focus_handle(),
            _observe: observe,
            seen,
            search: None,
            starred_only: false,
            editor: None,
            filtered: None,
            inspecting: None,
            removing: None,
            reveal: None,
            star_pop: None,
            shine: None,
            seq: 0,
            scroll: ScrollHandle::new(),
            grid_columns: 1,
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    fn search_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = &self.search {
            return input.clone();
        }
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(conduit::i18n::text_static("cards.search"))
        });
        let subscription = cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify());
        self.search = Some((input.clone(), subscription));
        input
    }

    fn columns(&self, cx: &App) -> usize {
        let width = self
            .app
            .upgrade()
            .map(|app| app.read(cx).sidebar_width)
            .unwrap_or(0.);
        if width >= 320. { 2 } else { 1 }
    }

    /// Clears filters that would hide the card, scrolls to it and flashes it.
    /// `position` is the card's index in the unfiltered list; the caller owns
    /// the app borrow, so the panel must not read the app here.
    pub(super) fn reveal(
        &mut self,
        id: u64,
        position: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = self.search_input(window, cx);
        if !input.read(cx).value().is_empty() {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.starred_only = false;
        self.filtered = None;
        self.inspecting = None;
        self.editor = None;
        if let Some(position) = position {
            // Grid rows, not tiles, are the scroll children.
            self.scroll
                .scroll_to_item(position / self.grid_columns.max(1));
        }
        let seq = self.next_seq();
        self.reveal = Some((id, seq));
        cx.notify();
    }

    fn inspect(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.open_card(id, false, true, window, cx);
    }

    fn open_card(
        &mut self,
        id: u64,
        drawn: bool,
        expanding: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let seq = self.next_seq();
        self.editor = None;
        self.inspecting = Some(Inspect {
            id,
            seq,
            started: cx.background_executor().now(),
            drawn,
            expanding,
        });
        // Arrow keys, Space and Esc work while the card is open.
        self.focus.focus(window, cx);
        if !cx.reduce_motion() {
            // Re-render at each phase boundary: (shuffle →) expand or flip → full card.
            let mut phases = Vec::new();
            if drawn {
                phases.push(motion::SHUFFLE);
            }
            phases.push(if expanding {
                motion::EXPAND
            } else {
                motion::FLIP
            });
            cx.spawn_in(window, async move |this, cx| {
                for phase in phases {
                    cx.background_executor().timer(phase).await;
                    let alive = this
                        .update(cx, |this, cx| {
                            let current = this.inspecting.is_some_and(|i| i.seq == seq);
                            if current {
                                cx.notify();
                            }
                            current
                        })
                        .unwrap_or(false);
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// Deals a weighted random card, avoiding the one currently shown.
    fn draw_random(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let seq = self.next_seq();
        let current = self.inspecting.map(|inspect| inspect.id);
        let Some(id) = app.read(cx).store.cards.draw(roll(seq), current) else {
            return;
        };
        // A filtered-out card must still be reachable by the deck navigation.
        self.starred_only = false;
        if let Some((input, _)) = &self.search
            && !input.read(cx).value().is_empty()
        {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.open_card(id, true, true, window, cx);
    }

    /// The card `offset` places from `id` in the current list order.
    fn neighbor(&self, id: u64, offset: isize, cx: &App) -> Option<u64> {
        let app = self.app.upgrade()?;
        let deck = &app.read(cx).store.cards;
        let ids: Vec<u64> = self
            .filtered
            .as_ref()?
            .3
            .iter()
            .filter_map(|&index| deck.cards.get(index).map(|card| card.id))
            .collect();
        let position = ids.iter().position(|&card| card == id)?;
        ids.get(position.checked_add_signed(offset)?).copied()
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inspect) = self.inspecting.filter(|_| self.editor.is_none()) else {
            return;
        };
        match event.keystroke.key.as_str() {
            "left" | "right" => {
                let offset = if event.keystroke.key == "left" { -1 } else { 1 };
                if let Some(next) = self.neighbor(inspect.id, offset, cx) {
                    self.open_card(next, false, false, window, cx);
                }
            }
            "space" if inspect.drawn => self.draw_random(window, cx),
            "escape" => self.close_inspect(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn close_inspect(&mut self, cx: &mut Context<Self>) {
        if let Some(inspect) = self.inspecting.take() {
            self.editor = None;
            let seq = self.next_seq();
            self.reveal = Some((inspect.id, seq));
        }
        cx.notify();
    }

    fn toggle_star(&mut self, id: u64, starred: bool, cx: &mut Context<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| app.set_card_starred(id, starred, cx));
        if starred {
            let seq = self.next_seq();
            self.star_pop = Some((id, seq));
        }
        cx.notify();
    }

    fn start_edit(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self
            .app
            .upgrade()
            .and_then(|app| app.read(cx).store.cards.get(id).cloned())
        else {
            return;
        };
        let title = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(conduit::i18n::text_static("cards.title_placeholder"))
                .default_value(card.title.unwrap_or_default())
        });
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(4, 14)
                .default_value(card.body)
        });
        title.update(cx, |input, cx| input.focus(window, cx));
        self.editor = Some(Editor {
            id,
            title,
            body,
            error: None,
        });
        cx.notify();
    }

    fn save_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(editor), Some(app)) = (&mut self.editor, self.app.upgrade()) else {
            return;
        };
        let title = editor.title.read(cx).value();
        let body = editor.body.read(cx).value();
        let id = editor.id;
        match app.update(cx, |app, cx| app.edit_card(id, &title, &body, cx)) {
            EditOutcome::Empty => editor.error = Some("cards.body_empty"),
            EditOutcome::Missing => self.editor = None,
            EditOutcome::Saved {
                duplicate_of,
                truncated,
            } => {
                self.editor = None;
                if duplicate_of.is_some() {
                    window.push_notification(
                        Notification::info(conduit::i18n::text_static("cards.edit_duplicate")),
                        cx,
                    );
                }
                if truncated {
                    window.push_notification(
                        Notification::warning(conduit::i18n::text_static("cards.truncated")),
                        cx,
                    );
                }
            }
        }
        cx.notify();
    }

    fn delete(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            self.finish_delete(id, window, cx);
            return;
        }
        let seq = self.next_seq();
        self.removing = Some((id, seq));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(motion::REMOVE).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.removing == Some((id, seq)) {
                    this.finish_delete(id, window, cx);
                }
            });
        })
        .detach();
    }

    fn finish_delete(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.removing = None;
        if self.editor.as_ref().is_some_and(|editor| editor.id == id) {
            self.editor = None;
        }
        if self.inspecting.is_some_and(|inspect| inspect.id == id) {
            self.inspecting = None;
        }
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let Some((index, card)) = app.update(cx, |app, cx| app.remove_card(id, cx)) else {
            return;
        };
        let weak = app.downgrade();
        window.push_notification(
            Notification::info(conduit::i18n::text_static("cards.deleted"))
                .action(move |_, _, cx| {
                    let note = cx.entity().downgrade();
                    let app = weak.clone();
                    let card = card.clone();
                    Button::new(("card-undo", id))
                        .small()
                        .label(conduit::i18n::text_static("cards.undo"))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let _ =
                                app.update(cx, |app, cx| app.restore_card(index, card.clone(), cx));
                            let _ = note.update(cx, |note, cx| note.dismiss(window, cx));
                        })
                })
                .autohide(true),
            cx,
        );
        cx.notify();
    }

    fn open_session(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.update(cx, |app, cx| {
            if let Some(session) = app
                .store
                .cards
                .get(id)
                .and_then(|card| card.session.clone())
            {
                app.open_card_session(&session, window, cx);
            }
        });
    }

    /// Filtered rows plus the deck size and whether edits are allowed.
    fn rows(&mut self, query: &str, cx: &App) -> (usize, bool, Vec<Row>) {
        let Some(app) = self.app.upgrade() else {
            return (0, false, vec![]);
        };
        let app = app.read(cx);
        let deck = &app.store.cards;
        let revision = app.cards.revision;
        if self
            .filtered
            .as_ref()
            .is_none_or(|(q, s, r, _)| q != query || *s != self.starred_only || *r != revision)
        {
            let indices = deck.search(query, self.starred_only);
            self.filtered = Some((query.to_owned(), self.starred_only, revision, indices));
        }
        let inspected = self.inspecting.map(|inspect| inspect.id);
        let rows = self
            .filtered
            .as_ref()
            .unwrap()
            .3
            .iter()
            .filter_map(|&index| {
                let card = deck.cards.get(index)?;
                let chars = card.body.chars().count();
                Some(Row {
                    id: card.id,
                    hash: card.hash,
                    heading: card.heading().to_owned(),
                    preview: preview(&card.body),
                    starred: card.starred,
                    created_at: card.created_at,
                    format: card.format,
                    rarity: Rarity::of(chars),
                    stars: motion::stars(chars),
                    session: card.session.as_ref().map(|session| {
                        (
                            session.title.clone(),
                            session.id,
                            app.card_session_available(session),
                        )
                    }),
                    body: (inspected == Some(card.id)).then(|| card.body.clone()),
                })
            });
        (deck.len(), app.writable && !app.closing, rows.collect())
    }
}
