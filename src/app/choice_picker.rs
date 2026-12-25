//! Controlled single-value selectors backed by GPUI Kit's Combobox.
//! The host owns the value; only a user Change commits it, never popup dismissal.
use super::*;
use gpui_kit::component::tooltip::Tooltip;
use std::rc::Rc;

type SelectHandler = Rc<dyn Fn(&mut Window, &mut App)>;
type ItemRenderer = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;
type ChoicesBuilder = Box<dyn FnOnce(ChoiceList, &mut Window, &mut App) -> ChoiceList>;

#[derive(Clone)]
pub(super) struct ChoiceItem {
    key: SharedString,
    label: SharedString,
    description: SharedString,
    checked: bool,
    disabled: bool,
    two_line: bool,
    selector: Option<SharedString>,
    render: Option<ItemRenderer>,
    on_select: Option<SelectHandler>,
}

impl ChoiceItem {
    pub fn new(label: impl Into<SharedString>) -> Self {
        let label = label.into();
        Self {
            key: label.clone(),
            label,
            description: "".into(),
            checked: false,
            disabled: false,
            two_line: false,
            selector: None,
            render: None,
            on_select: None,
        }
    }

    /// Use a domain ID when labels are not unique (models, services, workspaces).
    pub fn value(mut self, key: impl Into<SharedString>) -> Self {
        self.key = key.into();
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn description(mut self, text: impl Into<SharedString>) -> Self {
        self.description = text.into();
        self
    }
    pub fn selector(mut self, selector: impl Into<SharedString>) -> Self {
        self.selector = Some(selector.into());
        self
    }
    pub fn render(
        mut self,
        render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.render = Some(Rc::new(render));
        self
    }
    pub fn on_select(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
    fn same_content(&self, other: &Self) -> bool {
        self.key == other.key
            && self.label == other.label
            && self.description == other.description
            && self.disabled == other.disabled
            && self.two_line == other.two_line
            && self.selector == other.selector
    }
}

impl SearchableListItem for ChoiceItem {
    type Value = SharedString;
    fn title(&self) -> SharedString {
        self.label.clone()
    }
    fn value(&self) -> &SharedString {
        &self.key
    }
    fn disabled(&self) -> bool {
        self.disabled
    }
    fn matches(&self, query: &str) -> bool {
        let text = format!("{} {} {}", self.label, self.key, self.description).to_lowercase();
        query
            .split_whitespace()
            .all(|word| text.contains(&word.to_lowercase()))
    }
    fn render(&self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let content = if let Some(render) = &self.render {
            render(window, cx)
        } else {
            v_flex()
                .min_w_0()
                .child(div().truncate().child(self.label.clone()))
                .when(!self.description.is_empty(), |row| {
                    row.child(
                        div()
                            .truncate()
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(palette().muted))
                            .child(self.description.clone()),
                    )
                })
                .into_any_element()
        };
        div()
            .id(SharedString::from(format!("choice-content-{}", self.key)))
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            // The virtual list measures its first row. Every option, including
            // a one-line default, must reserve the same content height.
            .h(ui_text_size(if self.two_line { 36. } else { 20. }))
            .line_height(relative(1.25))
            .overflow_hidden()
            .when(!self.description.is_empty(), |row| {
                let text: SharedString = format!("{}\n{}", self.label, self.description).into();
                row.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
            })
            .when_some(self.selector.clone(), |row, selector| {
                row.debug_selector(move || selector.to_string())
            })
            .child(content)
    }
}

#[derive(Default)]
pub(super) struct ChoiceList(Vec<ChoiceItem>);
impl ChoiceList {
    pub fn item(mut self, item: ChoiceItem) -> Self {
        self.0.push(item);
        self
    }
}

struct PickerState {
    combo: Entity<ComboboxState<SearchableVec<ChoiceItem>>>,
    items: Vec<ChoiceItem>,
    disabled: bool,
    _subscription: Subscription,
}

impl PickerState {
    fn new(searchable: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let combo = cx.new(|cx| {
            ComboboxState::new(SearchableVec::new(vec![]), vec![], window, cx)
                .searchable(searchable)
        });
        let subscription =
            cx.subscribe_in(&combo, window, |this: &mut Self, _, event, window, cx| {
                let ComboboxEvent::Change(values) = event else {
                    return;
                };
                if this.disabled {
                    return;
                }
                let Some(value) = values.first() else {
                    return;
                };
                let handler = this
                    .items
                    .iter()
                    .find(|item| item.key == *value && !item.disabled)
                    .and_then(|item| item.on_select.clone());
                if let Some(handler) = handler {
                    handler(window, cx);
                }
            });
        Self {
            combo,
            items: vec![],
            disabled: false,
            _subscription: subscription,
        }
    }
}

#[derive(IntoElement)]
pub(super) struct ChoicePicker {
    id: ElementId,
    style: StyleRefinement,
    size: Size,
    label: SharedString,
    accessibility_label: Option<SharedString>,
    tooltip: Option<SharedString>,
    selector: Option<Rc<dyn Fn() -> String>>,
    disabled: bool,
    searchable: bool,
    appearance: bool,
    menu_width: Length,
    search_placeholder: Option<SharedString>,
    trigger: Option<ItemRenderer>,
    choices: ChoicesBuilder,
}

impl ChoicePicker {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            style: div().h(ui_text_size(28.)).style().clone(),
            size: Size::Small,
            label: "".into(),
            accessibility_label: None,
            tooltip: None,
            selector: None,
            disabled: false,
            searchable: true,
            appearance: true,
            menu_width: Length::Auto,
            search_placeholder: None,
            trigger: None,
            choices: Box::new(|items, _, _| items),
        }
    }
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = label.into();
        self
    }
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }
    pub fn tooltip(mut self, label: impl Into<SharedString>) -> Self {
        self.tooltip = Some(label.into());
        self
    }
    pub fn debug_selector(mut self, selector: impl Fn() -> String + 'static) -> Self {
        self.selector = Some(Rc::new(selector));
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    pub fn searchable(mut self, searchable: bool) -> Self {
        self.searchable = searchable;
        self
    }
    pub fn ghost(mut self) -> Self {
        self.appearance = false;
        self
    }
    pub fn menu_width(mut self, width: impl Into<Length>) -> Self {
        self.menu_width = width.into();
        self
    }
    pub fn search_placeholder(mut self, text: impl Into<SharedString>) -> Self {
        self.search_placeholder = Some(text.into());
        self
    }
    pub fn render_trigger(
        mut self,
        render: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.trigger = Some(Rc::new(render));
        self
    }
    pub fn choices(
        mut self,
        builder: impl FnOnce(ChoiceList, &mut Window, &mut App) -> ChoiceList + 'static,
    ) -> Self {
        self.choices = Box::new(builder);
        self
    }
}

impl Styled for ChoicePicker {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}
impl Sizable for ChoicePicker {
    fn with_size(mut self, size: impl Into<Size>) -> Self {
        self.size = size.into();
        self
    }
}

impl RenderOnce for ChoicePicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let text_style = window.text_style();
        let pixels = |size| ui_text_size(size).to_pixels(window.rem_size());
        let label_width = window
            .text_system()
            .shape_line(
                self.label.clone(),
                pixels(14.),
                &[text_style.to_run(self.label.len())],
                None,
            )
            .width;
        let width = (label_width + pixels(44.)).clamp(pixels(28.), pixels(320.));
        let menu_width = match self.menu_width {
            Length::Auto => width.max(pixels(200.)).into(),
            width => width,
        };
        let mut items = (self.choices)(ChoiceList::default(), window, cx).0;
        let two_line = items.iter().any(|item| !item.description.is_empty());
        for item in &mut items {
            item.two_line = two_line;
        }
        let selected = items
            .iter()
            .find(|item| item.checked)
            .or_else(|| items.iter().find(|item| item.label == self.label))
            .map(|item| item.key.clone());
        let state = window.use_keyed_state(self.id.clone(), cx, |window, cx| {
            PickerState::new(self.searchable, window, cx)
        });
        let combo = state.update(cx, |state, cx| {
            let changed = state.items.len() != items.len()
                || !state
                    .items
                    .iter()
                    .zip(&items)
                    .all(|(a, b)| a.same_content(b));
            if changed || state.combo.read(cx).selected_value() != selected {
                state.combo.update(cx, |combo, cx| {
                    if changed {
                        combo.set_items(SearchableVec::new(items.clone()), window, cx);
                    }
                    combo.set_selected_values(
                        &selected.clone().into_iter().collect::<Vec<_>>(),
                        window,
                        cx,
                    );
                });
            }
            state.items = items;
            state.disabled = self.disabled;
            state.combo.clone()
        });
        let label = self.label;
        let trigger = self.trigger;
        let icon_only = trigger.is_some() && label.is_empty();
        div()
            .id(self.id.clone())
            .w(width)
            .min_w_0()
            .refine_style(&self.style)
            .when_some(self.selector, |row, selector| {
                row.debug_selector(move || selector())
            })
            .when_some(self.tooltip, |row, text| {
                row.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
            })
            .child(
                Combobox::new(&combo)
                    .id(self.id)
                    .with_size(self.size)
                    .w_full()
                    .h_full()
                    // Balance the gap before Combobox's empty trailing slot.
                    .when(icon_only, |combo| combo.pl_1().pr_0())
                    .when_some(self.style.size.height, |combo, height| combo.h(height))
                    .disabled(self.disabled)
                    .appearance(self.appearance)
                    .menu_width(menu_width)
                    .menu_max_h(px(320.))
                    .accessibility_label(self.accessibility_label.unwrap_or_else(|| label.clone()))
                    .when_some(self.search_placeholder, |combo, text| {
                        combo.search_placeholder(text)
                    })
                    .render_trigger(move |_, window, cx| {
                        // An icon-only picker has no room for an empty label plus a
                        // gap; the clipped chevron would read as a stray mark.
                        if label.is_empty() {
                            let icon = match &trigger {
                                Some(render) => render(window, cx),
                                None => Icon::new(IconName::ChevronDown)
                                    .small()
                                    .flex_shrink_0()
                                    .into_any_element(),
                            };
                            return h_flex()
                                .w_full()
                                .justify_center()
                                .child(icon)
                                .into_any_element();
                        }
                        let content = if let Some(render) = &trigger {
                            render(window, cx)
                        } else {
                            div()
                                .min_w_0()
                                .truncate()
                                .child(label.clone())
                                .into_any_element()
                        };
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap_1()
                            .child(div().flex_1().min_w_0().child(content))
                            .child(Icon::new(IconName::ChevronDown).small().flex_shrink_0())
                            .into_any_element()
                    }),
            )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
