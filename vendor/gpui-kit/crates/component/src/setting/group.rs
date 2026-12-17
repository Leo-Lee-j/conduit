use std::rc::Rc;

use gpui::{
    AnyElement, App, Hsla, IntoElement, ParentElement as _, SharedString, StyleRefinement, Styled,
    Window, prelude::FluentBuilder as _,
};

use crate::{
    ActiveTheme, Icon, StyledExt,
    group_box::{GroupBox, GroupBoxVariant, GroupBoxVariants},
    label::Label,
    setting::{RenderOptions, SettingItem},
    v_flex,
};

/// A setting group that can contain multiple setting items.
#[derive(Clone)]
pub struct SettingGroup {
    style: StyleRefinement,
    content_style: StyleRefinement,
    item_style: Option<StyleRefinement>,
    item_icon: Option<Icon>,
    item_dividers: Option<Hsla>,
    footer: Option<Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>>,
    variant: Option<GroupBoxVariant>,
    title_in_content: bool,

    pub(super) title: Option<SharedString>,
    pub(super) description: Option<SharedString>,
    pub(super) items: Vec<SettingItem>,
}

impl Styled for SettingGroup {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl SettingGroup {
    /// Create a new setting group.
    pub fn new() -> Self {
        Self {
            style: StyleRefinement::default(),
            content_style: StyleRefinement::default(),
            item_style: None,
            item_icon: None,
            item_dividers: None,
            footer: None,
            variant: None,
            title_in_content: false,
            title: None,
            description: None,
            items: Vec::new(),
        }
    }

    /// Set the label of the setting group, default is None.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Place the group title and description inside the content surface.
    pub fn title_in_content(mut self, inside: bool) -> Self {
        self.title_in_content = inside;
        self
    }

    /// Set the description of the setting group, default is None.
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Set the variant of the group surface, overriding the variant set via
    /// `Settings::with_group_variant` for this group, default is None (use the
    /// settings-level variant).
    ///
    /// For example, `GroupBoxVariant::Normal` presents the items directly,
    /// without the card surface a global `Outline` or `Fill` default draws
    /// around the group.
    pub fn variant(mut self, variant: GroupBoxVariant) -> Self {
        self.variant = Some(variant);
        self
    }

    /// Style the shared content surface beneath the group heading.
    pub fn content_style(mut self, style: &StyleRefinement) -> Self {
        self.content_style = style.clone();
        self
    }

    /// Frame each visible item independently; search and reset keep their identities.
    pub fn item_style(mut self, style: &StyleRefinement) -> Self {
        self.item_style = Some(style.clone());
        self
    }

    /// Default leading icon for rows that do not provide their own icon.
    pub fn item_icon(mut self, icon: impl Into<Icon>) -> Self {
        self.item_icon = Some(icon.into());
        self
    }

    /// Separate styled items with a top border of `color` instead of gaps, so
    /// the group reads as one list. Only applies with [`Self::item_style`].
    pub fn item_dividers(mut self, color: impl Into<Hsla>) -> Self {
        self.item_dividers = Some(color.into());
        self
    }

    /// Render supporting content below, and outside, the group's surface.
    ///
    /// The footer aligns with the group title and renders as small muted text,
    /// like a description. It scrolls with the group and follows its search
    /// visibility; it does not add an independently searchable item or a
    /// sidebar entry, and a group needs at least one item to be shown.
    pub fn footer<F, E>(mut self, footer: F) -> Self
    where
        E: IntoElement,
        F: Fn(&mut Window, &mut App) -> E + 'static,
    {
        self.footer = Some(Rc::new(move |window, cx| {
            footer(window, cx).into_any_element()
        }));
        self
    }

    /// Add a setting item to the group.
    pub fn item(mut self, item: SettingItem) -> Self {
        self.items.push(item);
        self
    }

    /// Add multiple setting items to the group.
    pub fn items<I>(mut self, items: I) -> Self
    where
        I: IntoIterator<Item = SettingItem>,
    {
        self.items.extend(items);
        self
    }

    /// Return true if any of the setting items in the group match the given query.
    pub(super) fn is_match(&self, query: &str, cx: &App) -> bool {
        self.items.iter().any(|item| item.is_match(query, cx))
    }

    pub(super) fn is_resettable(&self, query: &str, cx: &App) -> bool {
        self.items
            .iter()
            .any(|item| item.is_match(query, cx) && item.is_resettable(cx))
    }

    pub(crate) fn render(
        self,
        query: &str,
        options: &RenderOptions,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement {
        let title_inside = self.title_in_content;
        let mut children = Vec::with_capacity(self.items.len() + usize::from(title_inside));
        if title_inside {
            if let Some(title) = self.title.clone() {
                let heading = v_flex()
                    .w_full()
                    .gap_1()
                    .pb_3()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        crate::label::Label::new(title)
                            .font_semibold()
                            .text_color(cx.theme().foreground),
                    )
                    .when_some(self.description.clone(), |this, description| {
                        this.child(
                            crate::label::Label::new(description)
                                .text_sm()
                                .text_color(cx.theme().muted_foreground),
                        )
                    });
                children.push(heading.into_any_element());
            }
        }
        let mut visible_item_ix = 0;
        for (item_ix, item) in self.items.iter().enumerate() {
            if !item.is_match(&query, cx) {
                continue;
            }
            let item = item.clone().render_item_with_icon(
                &options.with_item_ix(item_ix),
                self.item_icon.clone(),
                window,
                cx,
            );
            let item = if let Some(style) = self.item_style.as_ref() {
                crate::v_flex()
                    .w_full()
                    .min_w_0()
                    .refine_style(style)
                    .when_some(
                        self.item_dividers.filter(|_| visible_item_ix > 0),
                        |row, color| row.border_t_1().border_color(color),
                    )
                    .child(item)
                    .into_any_element()
            } else if title_inside {
                crate::v_flex()
                    .w_full()
                    .min_w_0()
                    .py_2()
                    .when(visible_item_ix > 0, |row| {
                        row.border_t_1().border_color(cx.theme().border)
                    })
                    .child(item)
                    .into_any_element()
            } else {
                item.into_any_element()
            };
            children.push(item);
            visible_item_ix += 1;
        }
        let title = self.title.clone();
        GroupBox::new()
            .id(SharedString::from(format!("group-{}", options.group_ix())))
            .with_variant(self.variant.unwrap_or(options.group_variant()))
            .when_some(title.filter(|_| !title_inside), |this, title| {
                this.title(v_flex().gap_1().child(title).when_some(
                    self.description.clone(),
                    |this, description| {
                        this.child(
                            Label::new(description)
                                .text_sm()
                                .text_color(cx.theme().muted_foreground),
                        )
                    },
                ))
            })
            .gap_4()
            .content_style(self.content_style)
            .children(children)
            .when_some(self.footer, |this, footer| this.footer(footer(window, cx)))
            .refine_style(&self.style)
    }

    pub(crate) fn reset(&self, query: &str, window: &mut Window, cx: &mut App) {
        for item in &self.items {
            if item.is_match(query, cx) {
                item.reset(window, cx);
            }
        }
    }
}
