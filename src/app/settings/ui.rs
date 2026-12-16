//! The one visual system shared by every settings page.
//!
//! A page is a stack of sections. Each section has a muted heading outside one
//! bordered surface, and its rows are separated by hairlines. Rows put the
//! label (and an optional one-line description) on the left and the control on
//! the right; they never carry decorative icons. Pages rendered through the
//! component library get the same treatment from [`settings_section`].
use super::*;

/// Divider and border colour for every settings surface and row separator.
pub(super) fn settings_divider() -> Rgba {
    settings_group_border()
}

/// Scrollable body of a custom page, matching the insets and section rhythm
/// of pages rendered through `SettingPage`.
pub(super) fn settings_page_body(id: &'static str) -> Stateful<Div> {
    v_flex()
        .id(id)
        .debug_selector(move || id.into())
        .size_full()
        .min_h_0()
        .min_w_0()
        .overflow_y_scroll()
        .px(settings_content_inset())
        .pt_4()
        .pb_8()
        .gap_8()
        .text_size(ui_text_size(14.))
}

/// The muted heading above a section's surface, with optional trailing actions.
pub(super) fn settings_section_heading(
    title: impl Into<SharedString>,
    actions: Option<AnyElement>,
) -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .min_h(ui_text_size(24.))
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(ui_text_size(13.))
                .font_semibold()
                .text_color(rgb(palette().muted))
                .child(title.into()),
        )
        .children(actions)
}

/// A titled section: heading outside, content below.
pub(super) fn settings_block(
    title: Option<SharedString>,
    actions: Option<AnyElement>,
    content: impl IntoElement,
) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .when(title.is_some() || actions.is_some(), |block| {
            block.child(settings_section_heading(title.unwrap_or_default(), actions))
        })
        .child(content)
}

/// One bordered surface with hairline separators between its rows.
pub(super) fn settings_list(rows: impl IntoIterator<Item = AnyElement>) -> Div {
    let mut list = v_flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(px(6.))
        .border_1()
        .border_color(settings_divider())
        .bg(rgb(palette().surface));
    for (index, row) in rows.into_iter().enumerate() {
        list = list.child(
            div()
                .w_full()
                .min_w_0()
                .when(index > 0, |row| {
                    row.border_t_1().border_color(settings_divider())
                })
                .child(row),
        );
    }
    list
}

/// The frame of one row: label on the left, control on the right.
pub(super) fn settings_list_row() -> Div {
    h_flex()
        .w_full()
        .min_w_0()
        .min_h(ui_text_size(56.))
        .px_4()
        .py_3()
        .gap_4()
        .items_center()
}

/// A row's label and optional description.
pub(super) fn settings_row_text(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .min_w_0()
                .text_size(ui_text_size(14.))
                .text_color(rgb(palette().text))
                .child(title.into()),
        )
        .when_some(description, |text, description| {
            text.child(
                div()
                    .min_w_0()
                    .mt_0p5()
                    .text_size(ui_text_size(12.))
                    .line_height(relative(1.5))
                    .text_color(rgb(palette().muted))
                    .child(description),
            )
        })
}

/// A complete label/description/control row.
pub(super) fn settings_row(
    title: impl Into<SharedString>,
    description: Option<SharedString>,
    control: Option<AnyElement>,
) -> AnyElement {
    settings_list_row()
        .child(settings_row_text(title, description))
        .children(control.map(|control| div().flex_shrink_0().child(control)))
        .into_any_element()
}

/// A muted note inside a list, used for empty and error states.
pub(super) fn settings_list_note(text: impl Into<SharedString>) -> AnyElement {
    settings_list_row()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(ui_text_size(13.))
                .text_color(rgb(palette().muted))
                .child(text.into()),
        )
        .into_any_element()
}
