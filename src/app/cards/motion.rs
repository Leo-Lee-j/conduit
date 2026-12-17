//! Knowledge card motion curves and colors; see docs/design/knowledge-cards.md.
//! Every curve takes progress `p ∈ [0, 1]` and returns its rest value at `p = 1`.
use std::{f32::consts::PI, time::Duration};

/// Rail icon hop and floating "+1" after a card is added.
pub(super) const NAV_ADDED: Duration = Duration::from_millis(450);
/// Rail icon head-shake when the card already exists.
pub(super) const NAV_DUPLICATE: Duration = Duration::from_millis(360);
/// Card fades and folds away before it leaves the deck.
pub(super) const REMOVE: Duration = Duration::from_millis(220);
/// Highlight on a card revealed from a duplicate hint.
pub(super) const REVEAL: Duration = Duration::from_millis(900);
/// Star icon spin when toggled on.
pub(super) const STAR: Duration = Duration::from_millis(420);

/// Mini card flying from the add origin to the rail icon.
pub(super) const FLIGHT: Duration = Duration::from_millis(520);
/// Inspect view flip: back face folds away, front face unfolds.
pub(super) const FLIP: Duration = Duration::from_millis(380);
/// Hover shine sweeping across a card once.
pub(super) const SHINE: Duration = Duration::from_millis(620);
/// Milestone confetti burst.
pub(super) const CONFETTI: Duration = Duration::from_millis(800);
pub(super) const CONFETTI_PIECES: usize = 18;
/// Random draw: card backs shuffle before the chosen card flips up.
pub(super) const SHUFFLE: Duration = Duration::from_millis(460);
/// Clicking a card: expand from the tile to fill the inspect pane.
pub(super) const EXPAND: Duration = Duration::from_millis(300);
/// Selection capsule rising into place.
pub(super) const MENU: Duration = Duration::from_millis(120);

fn clamp(p: f32) -> f32 {
    p.clamp(0., 1.)
}

fn ease_out_cubic(p: f32) -> f32 {
    1. - (1. - clamp(p)).powi(3)
}

/// Vertical offset in px: a 5px hop with a small landing rebound.
pub(super) fn hop(p: f32) -> f32 {
    let p = clamp(p);
    if p < 0.7 {
        -5. * (PI * p / 0.7).sin()
    } else {
        1.2 * (PI * (p - 0.7) / 0.3).sin()
    }
}

/// "+1" badge: rises 14px while fading in quickly and out slowly.
/// Returns `(vertical offset px, opacity)`.
pub(super) fn plus_one(p: f32) -> (f32, f32) {
    let p = clamp(p);
    let opacity = if p < 0.15 {
        p / 0.15
    } else {
        1. - ((p - 0.15) / 0.85).powi(2)
    };
    (-14. * ease_out_cubic(p), opacity)
}

/// Horizontal offset in px: two damped shakes.
pub(super) fn shake(p: f32) -> f32 {
    let p = clamp(p);
    4. * (4. * PI * p).sin() * (1. - p)
}

/// Removal: `(opacity, horizontal offset px)`, tossed to the right.
pub(super) fn remove(p: f32) -> (f32, f32) {
    let p = clamp(p);
    (1. - p, 36. * p * p)
}

/// Linear blend of two `0xRRGGBB` colors.
pub(super) fn mix(from: u32, to: u32, t: f32) -> u32 {
    let t = clamp(t);
    let channel = |shift: u32| {
        let a = ((from >> shift) & 0xff) as f32;
        let b = ((to >> shift) & 0xff) as f32;
        ((a + (b - a) * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Reveal highlight strength, held briefly and then fading out.
pub(super) fn reveal(p: f32) -> f32 {
    let p = clamp(p);
    if p < 0.3 { 1. } else { 1. - (p - 0.3) / 0.7 }
}

/// Star glyph `(rotation in radians, scale)`: one turn with an overshoot pop.
pub(super) fn star(p: f32) -> (f32, f32) {
    let p = clamp(p);
    let turn = 2. * PI * ease_out_cubic(p);
    let pop = 1. + 0.45 * (PI * p).sin() * (1. - p);
    (turn, pop)
}

fn ease_in_out(p: f32) -> f32 {
    let p = clamp(p);
    if p < 0.5 {
        4. * p * p * p
    } else {
        1. - (-2. * p + 2.).powi(3) / 2.
    }
}

/// Maps overall progress to a later sub-phase that starts after `delay` of `total`.
pub(super) fn after(p: f32, delay: Duration, total: Duration) -> f32 {
    let total = total.as_secs_f32();
    if total <= 0. {
        return 1.;
    }
    let delay = delay.as_secs_f32();
    clamp((clamp(p) * total - delay) / (total - delay).max(f32::EPSILON))
}

/// Flight pose `(dx, dy, scale, opacity)` toward a target `(dx, dy)` away,
/// arcing upward by 56px and shrinking as it lands.
pub(super) fn flight(p: f32, target: (f32, f32)) -> (f32, f32, f32, f32) {
    let p = clamp(p);
    let e = ease_in_out(p);
    let opacity = if p > 0.85 { (1. - p) / 0.15 } else { 1. };
    (
        target.0 * e,
        target.1 * e - 56. * (PI * p).sin(),
        1. - 0.55 * e,
        opacity,
    )
}

/// Flip `(width fraction, front visible)`: the face folds to an edge at the
/// midpoint, then the other face unfolds.
pub(super) fn flip(p: f32) -> (f32, bool) {
    let p = ease_in_out(p);
    ((1. - 2. * p).abs().max(0.02), p >= 0.5)
}

/// Selection capsule `(vertical offset px, opacity)`.
pub(super) fn menu(p: f32) -> (f32, f32) {
    let p = ease_out_cubic(p);
    (4. * (1. - p), p)
}

/// Collectible rarity derived only from body length; stable for a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Rarity {
    Common,
    Rare,
    Epic,
    Legendary,
}

impl Rarity {
    pub(super) fn of(chars: usize) -> Self {
        match chars {
            0..160 => Self::Common,
            160..600 => Self::Rare,
            600..1500 => Self::Epic,
            _ => Self::Legendary,
        }
    }
    /// `(frame, frame highlight)` colors; readable in both themes.
    pub(super) fn frame(self) -> (u32, u32) {
        match self {
            Self::Common => (0x8b93a1, 0xd5dae3),
            Self::Rare => (0x3b82f6, 0x9cc8ff),
            Self::Epic => (0x8b5cf6, 0xd2bcff),
            Self::Legendary => (0xe0a325, 0xffe39a),
        }
    }
}

pub(super) const MAX_STARS: usize = 5;

/// Star count from body length: one star per tier, up to five.
pub(super) fn stars(chars: usize) -> usize {
    1 + [80, 240, 600, 1500]
        .iter()
        .filter(|&&threshold| chars >= threshold)
        .count()
}

/// Width of the shine band as a fraction of the card width.
pub(super) const SHINE_BAND: f32 = 0.36;
/// Horizontal strips approximating the diagonal band (divs cannot rotate).
pub(super) const SHINE_SLICES: usize = 16;

/// Shine `(diagonal offset, flash opacity)`. The band is the "\" line
/// `x = offset + y` in card-relative units, so it starts beyond the top-right
/// corner and travels toward the bottom-left until it has fully left.
pub(super) fn shine(p: f32) -> (f32, f32) {
    let p = clamp(p);
    let flash = if p < 0.25 {
        0.16 * p / 0.25
    } else {
        0.16 * (1. - (p - 0.25) / 0.75)
    };
    let reach = 1. + SHINE_BAND;
    (reach - 2. * reach * ease_in_out(p), flash.max(0.))
}

/// Band center x (fraction of width) for the strip whose top is at `y`.
pub(super) fn shine_x(offset: f32, y: f32) -> f32 {
    offset + y
}

/// Expansion `(width fraction, height fraction, opacity)`: a tile-sized card
/// centered in the pane grows to fill it with a slight overshoot-free ease.
pub(super) fn expand(p: f32) -> (f32, f32, f32) {
    let e = ease_out_cubic(p);
    (
        0.62 + 0.38 * e,
        0.3 + 0.7 * e,
        (0.4 + 1.2 * clamp(p)).min(1.),
    )
}

/// Confetti piece `(dx, dy, opacity, color)`: a fan burst falling under gravity.
pub(super) fn confetti(p: f32, piece: usize) -> (f32, f32, f32, u32) {
    const COLORS: [u32; 6] = [0xf472b6, 0x7dd3fc, 0xffd166, 0x9fd8a8, 0xb9a6f2, 0xf6c177];
    let p = clamp(p);
    let angle = -PI * (0.1 + 0.8 * piece as f32 / (CONFETTI_PIECES - 1) as f32);
    let speed = 70. + ((piece * 37) % 45) as f32;
    let travel = ease_out_cubic(p);
    (
        angle.cos() * speed * travel,
        angle.sin() * speed * travel + 90. * p * p,
        1. - p * p,
        COLORS[piece % COLORS.len()],
    )
}

/// Shuffle offset `(dx, dy)` of card back `index` (0..3): backs slide apart
/// in alternating directions twice, then gather into a neat stack.
pub(super) fn shuffle(p: f32, index: usize) -> (f32, f32) {
    let p = clamp(p);
    let direction = if index.is_multiple_of(2) { 1. } else { -1. };
    let swing = (2. * PI * 2. * p).sin() * (1. - p) * 34. * direction;
    let stack = index as f32 * -4.;
    (swing * if index == 1 { 0.6 } else { 1. }, stack)
}

/// Foil frame for starred cards.
pub(super) const FOIL: (u32, u32) = (0xf472b6, 0x7dd3fc);

/// Pastel accent `(stripe, tint)` chosen by the card hash; stable per card.
pub(super) fn accent(hash: u64, dark: bool) -> (u32, u32) {
    // Stripes keep enough contrast with the sidebar; tints stay close to the
    // surface so body text keeps the normal sidebar contrast.
    const LIGHT: [(u32, u32); 6] = [
        (0xf4a7b9, 0xfdf1f4),
        (0xf6c177, 0xfdf6ea),
        (0x9fd8a8, 0xf0f9f1),
        (0x8ec5f0, 0xeef6fd),
        (0xb9a6f2, 0xf4f1fd),
        (0x7fd4cf, 0xedf9f8),
    ];
    const DARK: [(u32, u32); 6] = [
        (0xd98aa0, 0x2a1f23),
        (0xd9a75c, 0x2a251b),
        (0x7fbf8a, 0x1d2820),
        (0x72a9d6, 0x1c2430),
        (0x9d8ad8, 0x231f30),
        (0x63b8b3, 0x1b2928),
    ];
    let palette = if dark { DARK } else { LIGHT };
    palette[(hash % palette.len() as u64) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn curves_rest_at_both_ends() {
        for p in [0., 1.] {
            assert!(near(hop(p), 0.), "hop {p}");
            assert!(near(shake(p), 0.), "shake {p}");
        }
        assert!(near(plus_one(0.).1, 0.));
        assert!(near(plus_one(1.).1, 0.));
        assert_eq!(remove(0.), (1., 0.));
        assert_eq!(remove(1.), (0., 36.));
        assert_eq!(mix(0x000000, 0xffffff, 0.), 0x000000);
        assert_eq!(mix(0x000000, 0xffffff, 1.), 0xffffff);
        assert_eq!(mix(0x102030, 0x304050, 0.5), 0x203040);
        assert!(near(reveal(1.), 0.));
        let (turn, scale) = star(1.);
        assert!(near(turn, 2. * PI) && near(scale, 1.));
        // Out-of-range progress never overshoots the rest pose.
        assert!(near(hop(2.), 0.) && near(shake(-1.), 0.));
    }

    #[test]
    fn hop_rises_before_landing() {
        assert!(hop(0.35) < -4.9);
        assert!(hop(0.85) > 0.);
        assert!((0..=100).all(|i| hop(i as f32 / 100.).abs() <= 5.));
    }

    #[test]
    fn flight_flip_and_menu_land_at_rest() {
        let (x, y, scale, opacity) = flight(1., (120., -300.));
        assert!(near(x, 120.) && near(y, -300.) && near(scale, 0.45) && near(opacity, 0.));
        let (x, y, ..) = flight(0., (120., -300.));
        assert!(near(x, 0.) && near(y, 0.));
        assert!(flight(0.5, (0., 0.)).1 < -50., "arcs upward");
        assert_eq!(flip(0.), (1., false));
        assert_eq!(flip(1.), (1., true));
        assert!(flip(0.5).0 < 0.05);
        assert_eq!(menu(1.), (0., 1.));
        assert!(near(
            after(0.25, Duration::from_millis(50), Duration::from_millis(100)),
            0.
        ));
        assert!(near(
            after(1., Duration::from_millis(50), Duration::from_millis(100)),
            1.
        ));
    }

    #[test]
    fn expand_settles_at_full_size() {
        let (w, h, opacity) = expand(0.);
        assert!(near(w, 0.62) && near(h, 0.3) && near(opacity, 0.4));
        let (w, h, opacity) = expand(1.);
        assert!(near(w, 1.) && near(h, 1.) && near(opacity, 1.));
        assert!(expand(0.5).0 > 0.62 && expand(0.5).1 < 1.);
    }

    #[test]
    fn confetti_and_shuffle_settle() {
        for piece in 0..CONFETTI_PIECES {
            let (x, y, opacity, _) = confetti(0., piece);
            assert!(near(x, 0.) && near(y, 0.) && near(opacity, 1.));
            let (_, up, ..) = confetti(0.3, piece);
            assert!(up < 0., "pieces fan upward first");
            assert!(near(confetti(1., piece).2, 0.));
        }
        for index in 0..3 {
            assert!(near(shuffle(0., index).0, 0.) && near(shuffle(1., index).0, 0.));
        }
        assert!(shuffle(0.1, 0).0 > 0. && shuffle(0.1, 1).0 < 0.);
    }

    #[test]
    fn rarity_tiers_by_length() {
        assert_eq!(Rarity::of(0), Rarity::Common);
        assert_eq!(Rarity::of(160), Rarity::Rare);
        assert_eq!(Rarity::of(1499), Rarity::Epic);
        assert_eq!(Rarity::of(9999), Rarity::Legendary);
        assert_eq!(stars(0), 1);
        assert_eq!(stars(80), 2);
        assert_eq!(stars(5000), MAX_STARS);
        // Starts entirely past the right edge (top strip is the leftmost)…
        let (start, flash) = shine(0.);
        assert!(shine_x(start, 0.) - SHINE_BAND / 2. > 1. && near(flash, 0.));
        // …and ends entirely past the left edge (bottom strip is the rightmost).
        let (end, flash) = shine(1.);
        assert!(shine_x(end, 1.) + SHINE_BAND / 2. < 0. && near(flash, 0.));
        // Mid-way the band is a diagonal (top strip left of bottom strip) moving down-left.
        let (mid, _) = shine(0.5);
        assert!(shine_x(mid, 0.) < shine_x(mid, 1.));
    }

    #[test]
    fn accents_are_stable_and_theme_specific() {
        assert_eq!(accent(7, false), accent(7, false));
        assert_ne!(accent(7, false), accent(7, true));
        assert_ne!(accent(0, false), accent(1, false));
    }
}
