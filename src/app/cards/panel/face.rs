//! Collectible card faces: glowing frame, serial and stars, type tag, hover
//! shine and the card back.
use super::*;

/// Frame colors, switched to the foil palette for starred cards.
pub(super) fn frame_colors(rarity: Rarity, starred: bool) -> (u32, u32) {
    if starred {
        motion::FOIL
    } else {
        rarity.frame()
    }
}

fn with_alpha(color: u32, alpha: f32) -> Hsla {
    let alpha = (alpha.clamp(0., 1.) * 255.).round() as u32;
    rgba((color << 8) | alpha).into()
}

/// Soft halo in the frame color that fades outward; `strength` 1 is at rest.
pub(super) fn glow(color: u32, strength: f32) -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: with_alpha(color, 0.30 * strength),
            offset: point(px(0.), px(1.)),
            blur_radius: px(4. * strength),
            spread_radius: px(0.),
            inset: false,
        },
        BoxShadow {
            color: with_alpha(color, 0.16 * strength),
            offset: point(px(0.), px(3.)),
            blur_radius: px(12. * strength),
            spread_radius: px(1.),
            inset: false,
        },
    ]
}

/// Outer frame: a thin gradient edge around the inner surface plus a halo.
pub(super) fn frame(rarity: Rarity, starred: bool) -> Div {
    let (edge, light) = frame_colors(rarity, starred);
    div()
        .relative()
        .min_w_0()
        .rounded(px(12.))
        .p(px(1.5))
        .bg(linear_gradient(
            145.,
            linear_color_stop(rgb(light), 0.),
            linear_color_stop(rgb(edge), 1.),
        ))
        .shadow(glow(edge, 1.))
}

/// Inner surface inside the frame.
pub(super) fn surface() -> Div {
    v_flex()
        .relative()
        .size_full()
        .min_w_0()
        .rounded(px(10.5))
        .overflow_hidden()
        .bg(rgb(palette().surface))
}

/// "No.007" and the length stars on the left, the type tag on the right.
pub(super) fn header(
    id: u64,
    stars: usize,
    rarity: Rarity,
    starred: bool,
    format: Format,
    hash: u64,
    large: bool,
) -> Div {
    let (edge, _) = frame_colors(rarity, starred);
    let size = if large { 12. } else { 10. };
    h_flex()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .text_size(ui_text_size(size))
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(palette().faint))
                .child(format!("No.{id:03}")),
        )
        .child(
            h_flex()
                .gap(px(1.))
                .children((0..motion::MAX_STARS).map(move |star| {
                    div()
                        .text_color(rgb(if star < stars { edge } else { palette().border }))
                        .child("★")
                })),
        )
        .child(div().flex_1())
        .child(tag(format, hash, size))
}

/// Card type chip tinted with the card's accent color.
fn tag(format: Format, hash: u64, size: f32) -> Div {
    let (accent, _) = motion::accent(hash, false);
    let dark = theme::is_dark_mode();
    let (bg, fg) = if dark {
        (
            motion::mix(accent, 0x000000, 0.55),
            motion::mix(accent, 0xffffff, 0.45),
        )
    } else {
        (
            motion::mix(accent, 0xffffff, 0.75),
            motion::mix(accent, 0x000000, 0.45),
        )
    };
    let label = conduit::i18n::text_static(match format {
        Format::Markdown => "cards.tag_reply",
        Format::Plain => "cards.tag_excerpt",
    });
    h_flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(3.))
        .px(px(6.))
        .py(px(1.))
        .rounded_full()
        .bg(rgb(bg))
        .text_color(rgb(fg))
        .font_weight(FontWeight::SEMIBOLD)
        .child(
            Icon::new(match format {
                Format::Markdown => FullIconName::Sparkles,
                Format::Plain => FullIconName::Quote,
            })
            .size(px(size))
            .text_color(rgb(fg)),
        )
        .child(label)
}

/// One-shot light sweep plus a brief flash, played when the pointer enters.
pub(super) fn shine(id: u64, seq: u64, starred: bool) -> AnyElement {
    let tint = if starred { motion::FOIL.1 } else { 0xffffff };
    div()
        .debug_selector(move || format!("card-shine-{id}"))
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .overflow_hidden()
        .rounded(px(10.5))
        .with_animation(
            ("card-shine", id * 1_000_003 + seq),
            Animation::new(motion::SHINE),
            move |el, p| {
                let (offset, flash) = motion::shine(p);
                let band = |from: f32, to: f32| {
                    div().flex_1().h_full().bg(linear_gradient(
                        90.,
                        linear_color_stop(with_alpha(tint, from), 0.),
                        linear_color_stop(with_alpha(tint, to), 1.),
                    ))
                };
                let slices = motion::SHINE_SLICES;
                // Each strip carries its segment of a diagonal band; together they
                // read as one diagonal light moving from top-right to bottom-left.
                el.child(div().absolute().size_full().bg(with_alpha(0xffffff, flash)))
                    .children((0..slices).map(|slice| {
                        let y = slice as f32 / slices as f32;
                        let center = motion::shine_x(offset, y + 0.5 / slices as f32);
                        h_flex()
                            .absolute()
                            .top(relative(y))
                            .h(relative(1. / slices as f32 + 0.002))
                            .left(relative(center - motion::SHINE_BAND / 2.))
                            .w(relative(motion::SHINE_BAND))
                            .child(band(0., 0.5))
                            .child(band(0.5, 0.))
                    }))
            },
        )
        .into_any_element()
}

/// Card back used for the empty slot and the first half of a flip.
pub(super) fn back(rarity: Rarity, starred: bool) -> Div {
    let (edge, light) = frame_colors(rarity, starred);
    frame(rarity, starred).size_full().child(
        v_flex()
            .size_full()
            .rounded(px(10.5))
            .border_1()
            .border_color(with_alpha(light, 0.7))
            .bg(linear_gradient(
                200.,
                linear_color_stop(rgb(edge), 0.),
                linear_color_stop(rgb(motion::mix(edge, 0x000000, 0.35)), 1.),
            ))
            .items_center()
            .justify_center()
            .gap_1()
            .child(
                div()
                    .text_size(ui_text_size(28.))
                    .text_color(rgb(light))
                    .child("✦"),
            )
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(light))
                    .child(conduit::i18n::text_static("cards.back_label")),
            ),
    )
}
