//! Knowledge cards: independent text snapshots with an optional session link.
//!
//! A card copies its body when it is added and never reads the source message
//! again. The optional session identity mirrors notification targets so a stale
//! ID reused by a newer session is never mistaken for the original one.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Bodies beyond this size are truncated at a character boundary.
pub const MAX_BODY_BYTES: usize = 16 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Deck {
    #[serde(default)]
    pub next_id: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<Card>,
    /// Highest collection milestone already celebrated; each plays once.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub celebrated: usize,
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

/// Collection sizes that trigger a one-time celebration.
pub const MILESTONES: [usize; 5] = [10, 50, 100, 200, 500];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    /// A whole reply, rendered as Markdown.
    #[default]
    Markdown,
    /// A text selection; Markdown structure is not preserved by selections.
    Plain,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: u64,
    /// Unix seconds.
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub body: String,
    #[serde(default)]
    pub format: Format,
    /// Stable hash of the normalized body, used only for duplicate hints.
    pub hash: u64,
    #[serde(default)]
    pub starred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<CardSession>,
}

/// Identity of the session a card was added from, plus its title at that time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardSession {
    pub workspace: PathBuf,
    pub id: u64,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
    #[serde(default)]
    pub title: String,
}

/// Input for a new card.
pub struct Draft {
    pub body: String,
    pub format: Format,
    pub session: Option<CardSession>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddOutcome {
    Added {
        id: u64,
        truncated: bool,
    },
    /// An existing card already has the same normalized body.
    Duplicate(u64),
    /// The body contains only whitespace.
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditOutcome {
    Saved {
        /// Another card has the same normalized body; saving is still allowed.
        duplicate_of: Option<u64>,
        truncated: bool,
    },
    Missing,
    Empty,
}

impl Card {
    /// Title, or the first non-empty body line when no title is set.
    pub fn heading(&self) -> &str {
        self.title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .or_else(|| {
                self.body
                    .lines()
                    .map(|line| line.trim().trim_start_matches(['#', '>', '-', '*', ' ']))
                    .find(|line| !line.is_empty())
            })
            .unwrap_or_default()
    }

    fn matches(&self, needle: &str) -> bool {
        let contains = |text: &str| text.to_lowercase().contains(needle);
        contains(&self.body)
            || self.title.as_deref().is_some_and(contains)
            || self
                .session
                .as_ref()
                .is_some_and(|session| contains(&session.title))
    }
}

impl Deck {
    pub fn get(&self, id: u64) -> Option<&Card> {
        self.cards.iter().find(|card| card.id == id)
    }

    pub fn len(&self) -> usize {
        self.cards.len()
    }

    /// True for a deck that never held a card; keeps `next_id` once used.
    pub fn is_empty(&self) -> bool {
        self.cards.is_empty() && self.next_id == 0
    }

    pub fn find_duplicate(&self, hash: u64, except: Option<u64>) -> Option<u64> {
        self.cards
            .iter()
            .find(|card| card.hash == hash && Some(card.id) != except)
            .map(|card| card.id)
    }

    pub fn add(&mut self, draft: Draft, now: u64) -> AddOutcome {
        if draft.body.trim().is_empty() {
            return AddOutcome::Empty;
        }
        let (body, truncated) = truncate_body(&draft.body);
        let hash = content_hash(&body);
        if let Some(existing) = self.find_duplicate(hash, None) {
            return AddOutcome::Duplicate(existing);
        }
        // IDs are never reused, even after deletion, so undo stays unambiguous.
        let id = self
            .next_id
            .max(self.cards.iter().map(|card| card.id).max().unwrap_or(0))
            + 1;
        self.next_id = id;
        self.cards.push(Card {
            id,
            created_at: now,
            title: None,
            body,
            format: draft.format,
            hash,
            starred: false,
            session: draft.session,
        });
        AddOutcome::Added { id, truncated }
    }

    /// Removes a card, returning its position for [`Deck::restore`].
    pub fn remove(&mut self, id: u64) -> Option<(usize, Card)> {
        let index = self.cards.iter().position(|card| card.id == id)?;
        Some((index, self.cards.remove(index)))
    }

    /// Undoes a removal. Ignored when the ID has been restored already.
    pub fn restore(&mut self, index: usize, card: Card) {
        if self.get(card.id).is_none() {
            self.cards.insert(index.min(self.cards.len()), card);
        }
    }

    pub fn set_starred(&mut self, id: u64, starred: bool) -> bool {
        match self.cards.iter_mut().find(|card| card.id == id) {
            Some(card) if card.starred != starred => {
                card.starred = starred;
                true
            }
            _ => false,
        }
    }

    pub fn edit(&mut self, id: u64, title: &str, body: &str) -> EditOutcome {
        if body.trim().is_empty() {
            return EditOutcome::Empty;
        }
        let (body, truncated) = truncate_body(body);
        let hash = content_hash(&body);
        let duplicate_of = self.find_duplicate(hash, Some(id));
        let Some(card) = self.cards.iter_mut().find(|card| card.id == id) else {
            return EditOutcome::Missing;
        };
        let title = title.trim();
        card.title = (!title.is_empty()).then(|| title.to_owned());
        card.body = body;
        card.hash = hash;
        EditOutcome::Saved {
            duplicate_of,
            truncated,
        }
    }

    /// Uniformly random card for `roll`, avoiding `exclude` when possible.
    pub fn draw(&self, roll: u64, exclude: Option<u64>) -> Option<u64> {
        let pool: Vec<u64> = self
            .cards
            .iter()
            .filter(|card| self.cards.len() == 1 || Some(card.id) != exclude)
            .map(|card| card.id)
            .collect();
        if pool.is_empty() {
            return None;
        }
        Some(pool[(roll % pool.len() as u64) as usize])
    }

    /// The milestone newly reached by the current size, recorded so it
    /// never plays again (deleting and re-adding does not repeat it).
    pub fn take_milestone(&mut self) -> Option<usize> {
        let reached = MILESTONES
            .iter()
            .copied()
            .filter(|&milestone| self.cards.len() >= milestone && milestone > self.celebrated)
            .max()?;
        self.celebrated = reached;
        Some(reached)
    }

    /// Indices of matching cards, newest first. The query is case-insensitive.
    pub fn search(&self, query: &str, starred_only: bool) -> Vec<usize> {
        let needle = query.trim().to_lowercase();
        let mut indices: Vec<_> = self
            .cards
            .iter()
            .enumerate()
            .filter(|(_, card)| !starred_only || card.starred)
            .filter(|(_, card)| needle.is_empty() || card.matches(&needle))
            .map(|(index, _)| index)
            .collect();
        indices.sort_by(|&a, &b| {
            let (a, b) = (&self.cards[a], &self.cards[b]);
            b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id))
        });
        indices
    }
}

/// Trims and collapses whitespace so reflowed selections compare equal.
pub fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// FNV-1a over the normalized text; stable across releases and platforms.
pub fn content_hash(text: &str) -> u64 {
    normalize(text)
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// Trims surrounding whitespace and caps the body at [`MAX_BODY_BYTES`].
pub fn truncate_body(text: &str) -> (String, bool) {
    let text = text.trim();
    if text.len() <= MAX_BODY_BYTES {
        return (text.to_owned(), false);
    }
    let mut end = MAX_BODY_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].trim_end().to_owned(), true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(body: &str) -> Draft {
        Draft {
            body: body.into(),
            format: Format::Plain,
            session: None,
        }
    }

    #[test]
    fn duplicates_ignore_whitespace_layout() {
        let mut deck = Deck::default();
        let AddOutcome::Added { id, truncated } = deck.add(draft("  Rust  ownership\nrules "), 1)
        else {
            panic!("first card is added");
        };
        assert!(!truncated);
        assert_eq!(
            deck.add(draft("Rust ownership rules"), 2),
            AddOutcome::Duplicate(id)
        );
        assert_eq!(deck.add(draft(" \n\t"), 3), AddOutcome::Empty);
        assert_eq!(deck.len(), 1);
        assert_eq!(deck.cards[0].body, "Rust  ownership\nrules");
    }

    #[test]
    fn hash_is_stable() {
        // Persisted hashes must not change between releases.
        assert_eq!(content_hash(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(content_hash("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(content_hash(" a \n"), content_hash("a"));
    }

    #[test]
    fn ids_are_not_reused_and_undo_restores_position() {
        let mut deck = Deck::default();
        for body in ["one", "two", "three"] {
            deck.add(draft(body), 1);
        }
        let (index, card) = deck.remove(2).unwrap();
        assert_eq!(index, 1);
        let AddOutcome::Added { id, .. } = deck.add(draft("four"), 1) else {
            panic!("added");
        };
        assert_eq!(id, 4);
        deck.restore(index, card.clone());
        deck.restore(index, card);
        let ids: Vec<_> = deck.cards.iter().map(|card| card.id).collect();
        assert_eq!(ids, [1, 2, 3, 4]);
    }

    #[test]
    fn edit_reports_duplicates_without_blocking() {
        let mut deck = Deck::default();
        deck.add(draft("alpha"), 1);
        deck.add(draft("beta"), 1);
        assert_eq!(
            deck.edit(2, "  Title ", " alpha "),
            EditOutcome::Saved {
                duplicate_of: Some(1),
                truncated: false
            }
        );
        let card = deck.get(2).unwrap();
        assert_eq!(
            (card.title.as_deref(), card.body.as_str()),
            (Some("Title"), "alpha")
        );
        assert_eq!(deck.edit(2, "", "  "), EditOutcome::Empty);
        assert_eq!(deck.edit(9, "", "x"), EditOutcome::Missing);
        deck.edit(2, " ", "gamma");
        assert_eq!(deck.get(2).unwrap().title, None);
    }

    #[test]
    fn truncation_keeps_char_boundaries() {
        let text = "名".repeat(MAX_BODY_BYTES);
        let (body, truncated) = truncate_body(&text);
        assert!(truncated);
        assert!(body.len() <= MAX_BODY_BYTES);
        assert!(body.chars().all(|c| c == '名'));
    }

    #[test]
    fn search_is_newest_first_and_filters() {
        let mut deck = Deck::default();
        deck.add(draft("Borrow checker"), 1);
        deck.add(draft("Lifetimes"), 3);
        deck.add(draft("borrowed values"), 2);
        deck.set_starred(3, true);
        let ids = |indices: Vec<usize>| {
            indices
                .into_iter()
                .map(|index| deck.cards[index].id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(deck.search("", false)), [2, 3, 1]);
        assert_eq!(ids(deck.search("BORROW", false)), [3, 1]);
        assert_eq!(ids(deck.search("borrow", true)), [3]);
    }

    #[test]
    fn heading_falls_back_to_first_line() {
        let mut deck = Deck::default();
        deck.add(draft("\n## Heading\nbody"), 1);
        assert_eq!(deck.cards[0].heading(), "Heading");
        deck.edit(1, "Custom", "x");
        assert_eq!(deck.cards[0].heading(), "Custom");
    }

    #[test]
    fn draws_cover_every_card_and_avoid_the_current_one() {
        let mut deck = Deck::default();
        for body in ["a", "b", "c"] {
            deck.add(draft(body), 1);
        }
        let picks: Vec<_> = (0..3).map(|roll| deck.draw(roll, None)).collect();
        assert_eq!(picks, [Some(1), Some(2), Some(3)]);
        assert!((0..64).all(|roll| deck.draw(roll, Some(2)) != Some(2)));
        let mut solo = Deck::default();
        solo.add(draft("only"), 1);
        assert_eq!(solo.draw(7, Some(1)), Some(1));
        assert_eq!(Deck::default().draw(0, None), None);
    }

    #[test]
    fn milestones_play_once() {
        let mut deck = Deck::default();
        for index in 0..9 {
            deck.add(draft(&format!("card {index}")), 1);
        }
        assert_eq!(deck.take_milestone(), None);
        deck.add(draft("tenth"), 1);
        assert_eq!(deck.take_milestone(), Some(10));
        assert_eq!(deck.take_milestone(), None);
        deck.remove(10);
        deck.add(draft("tenth again"), 1);
        assert_eq!(deck.take_milestone(), None, "re-crossing does not repeat");
    }

    #[test]
    fn legacy_store_without_cards_loads() {
        let deck: Deck = serde_json::from_str("{}").unwrap();
        assert_eq!(deck, Deck::default());
    }
}
