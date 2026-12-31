use super::{ChoiceItem, ChoicePicker};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement, IntoElement, Modifiers, MouseButton,
    ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    component::{Root, button::Button, popover::Popover, v_flex},
    div, px,
};
use std::{cell::RefCell, rc::Rc};

struct NestedHarness {
    selected: usize,
    commits: usize,
}

impl Render for NestedHarness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = cx.entity();
        let selected = self.selected;
        div().p_4().child(
            Popover::new("nested-host")
                .trigger(
                    Button::new("nested-trigger")
                        .debug_selector(|| "nested-trigger".into())
                        .label("Models"),
                )
                .content(move |_, _, _| {
                    let host = host.clone();
                    div()
                        .debug_selector(|| "nested-panel".into())
                        .w(px(220.))
                        .child(
                            ChoicePicker::new("nested-provider")
                                .debug_selector(|| "nested-provider".into())
                                .label(format!("Provider {selected}"))
                                .w_full()
                                .searchable(false)
                                .choices(move |mut list, _, _| {
                                    for index in 0..12 {
                                        let host = host.clone();
                                        list = list.item(
                                            ChoiceItem::new(format!("Provider {index}"))
                                                .checked(selected == index)
                                                .selector(format!("nested-option-{index}"))
                                                .on_select(move |_, cx| {
                                                    host.update(cx, |host, cx| {
                                                        host.selected = index;
                                                        host.commits += 1;
                                                        cx.notify();
                                                    });
                                                }),
                                        );
                                    }
                                    list
                                }),
                        )
                }),
        )
    }
}

#[gpui_kit::test]
fn combobox_options_outside_parent_popover_keep_parent_open(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let slot = Rc::new(RefCell::new(None));
    let output = slot.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let host = cx.new(|_| NestedHarness {
            selected: 0,
            commits: 0,
        });
        *output.borrow_mut() = Some(host.clone());
        Root::new(host, window, cx)
    });
    let host = slot.borrow().clone().unwrap();
    draw(cx);
    click(cx, "nested-trigger");
    click(cx, "nested-provider");
    let option = cx.debug_bounds("nested-option-3").unwrap().center();
    assert!(!cx.debug_bounds("nested-panel").unwrap().contains(&option));
    cx.simulate_mouse_down(option, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("nested-panel").is_some());
    cx.simulate_mouse_up(option, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("nested-panel").is_some());
    assert!(cx.debug_bounds("nested-option-3").is_none());
    cx.update(|_, cx| {
        assert_eq!(host.read(cx).selected, 3);
        assert_eq!(host.read(cx).commits, 1);
    });
    click(cx, "nested-provider");
    click(cx, "nested-option-3");
    assert!(cx.debug_bounds("nested-panel").is_some());
    cx.update(|_, cx| assert_eq!(host.read(cx).commits, 1));
    click(cx, "nested-provider");
    let outside = gpui_kit::point(px(700.), px(450.));
    cx.simulate_mouse_down(outside, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("nested-panel").is_none());
    assert!(cx.debug_bounds("nested-option-3").is_none());
}

struct Harness {
    selected: &'static str,
    generation: usize,
    disabled: bool,
    available: bool,
    commits: Vec<(&'static str, usize)>,
}

impl Render for Harness {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let app = cx.entity().downgrade();
        let selected = self.selected;
        let generation = self.generation;
        let available = self.available;
        v_flex()
            .p_4()
            .gap_4()
            .child(
                ChoicePicker::new("test-choice")
                    .debug_selector(|| "test-choice".into())
                    .w(px(220.))
                    .label("Same name")
                    .accessibility_label("Service")
                    .disabled(self.disabled)
                    .choices(move |mut list, _, _| {
                        for key in ["alpha", "beta", "unavailable"] {
                            if !available && key == "beta" {
                                continue;
                            }
                            let app = app.clone();
                            list = list.item(
                                ChoiceItem::new("Same name")
                                    .value(key)
                                    .description(key)
                                    .checked(selected == key)
                                    .disabled(key == "unavailable")
                                    .selector(format!("test-option-{key}"))
                                    .on_select(move |_, cx| {
                                        let _ = app.update(cx, |app, cx| {
                                            app.selected = key;
                                            app.commits.push((key, generation));
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        list
                    }),
            )
            .child(
                div()
                    .id("outside")
                    .debug_selector(|| "test-outside".into())
                    .w(px(220.))
                    .h(px(40.))
                    .child("Outside"),
            )
    }
}

fn fixture(cx: &mut TestAppContext) -> (Entity<Harness>, &mut VisualTestContext) {
    cx.update(gpui_kit::init);
    let output = Rc::new(RefCell::new(None));
    let slot = output.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        let app = cx.new(|_| Harness {
            selected: "alpha",
            generation: 0,
            disabled: false,
            available: true,
            commits: vec![],
        });
        *slot.borrow_mut() = Some(app.clone());
        Root::new(app, window, cx)
    });
    let app = output.borrow().clone().unwrap();
    draw(cx);
    (app, cx)
}

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let point = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    draw(cx);
}

#[gpui_kit::test]
fn combobox_search_commits_distinct_values_with_duplicate_labels(cx: &mut TestAppContext) {
    let (app, cx) = fixture(cx);
    click(cx, "test-choice");
    cx.simulate_input("beta");
    draw(cx);
    click(cx, "test-option-beta");
    cx.update(|window, cx| {
        assert_eq!(app.read(cx).selected, "beta");
        assert_eq!(app.read(cx).commits, vec![("beta", 0)]);
        let control = window.find("test-choice");
        assert_eq!(control.label(), Some("Service"));
        assert_eq!(control.value(), Some("Same name"));
    });
}

#[gpui_kit::test]
fn combobox_dismissal_and_reselection_do_not_write(cx: &mut TestAppContext) {
    let (app, cx) = fixture(cx);
    click(cx, "test-choice");
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("test-option-alpha").is_none());
    click(cx, "test-choice");
    click(cx, "test-option-alpha");
    assert!(cx.debug_bounds("test-option-alpha").is_none());
    click(cx, "test-choice");
    // Use a point away from the dropdown, which is rendered over the outside row.
    let point = gpui_kit::point(px(500.), px(350.));
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    draw(cx);
    assert!(cx.debug_bounds("test-option-alpha").is_none());
    cx.update(|_, cx| assert!(app.read(cx).commits.is_empty()));
}

#[gpui_kit::test]
fn combobox_reopening_restores_full_list_and_committed_cursor(cx: &mut TestAppContext) {
    let (app, cx) = fixture(cx);
    click(cx, "test-choice");
    cx.simulate_input("beta");
    draw(cx);
    cx.simulate_keystrokes("down enter");
    draw(cx);
    click(cx, "test-choice");
    assert!(cx.debug_bounds("test-option-alpha").is_some());
    assert!(cx.debug_bounds("test-option-beta").is_some());
    // The filtered row was zero, but Enter must still confirm beta on reopening.
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(cx.debug_bounds("test-option-beta").is_none());
    cx.update(|_, cx| assert_eq!(app.read(cx).commits, vec![("beta", 0)]));

    for outside in [false, true] {
        click(cx, "test-choice");
        cx.simulate_input("missing");
        draw(cx);
        assert!(cx.debug_bounds("test-option-beta").is_none());
        if outside {
            let point = gpui_kit::point(px(500.), px(350.));
            cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        } else {
            cx.simulate_keystrokes("escape");
        }
        draw(cx);
        click(cx, "test-choice");
        assert!(cx.debug_bounds("test-option-alpha").is_some());
        assert!(cx.debug_bounds("test-option-beta").is_some());
        cx.simulate_keystrokes("enter");
        draw(cx);
        assert!(cx.debug_bounds("test-option-beta").is_none());
        cx.update(|_, cx| assert_eq!(app.read(cx).commits, vec![("beta", 0)]));
    }
}

#[gpui_kit::test]
fn combobox_refreshes_callbacks_and_rejects_disabled_choices(cx: &mut TestAppContext) {
    let (app, cx) = fixture(cx);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.generation = 7;
            cx.notify();
        })
    });
    draw(cx);
    click(cx, "test-choice");
    click(cx, "test-option-unavailable");
    cx.update(|_, cx| assert!(app.read(cx).commits.is_empty()));
    click(cx, "test-option-beta");
    cx.update(|_, cx| {
        assert_eq!(app.read(cx).commits, vec![("beta", 7)]);
        app.update(cx, |app, cx| {
            app.disabled = true;
            cx.notify();
        });
    });
    draw(cx);
    click(cx, "test-choice");
    assert!(cx.debug_bounds("test-option-beta").is_none());
}

#[gpui_kit::test]
fn combobox_keyboard_and_catalog_replacement_keep_host_selection(cx: &mut TestAppContext) {
    let (app, cx) = fixture(cx);
    click(cx, "test-choice");
    cx.simulate_input("beta");
    draw(cx);
    cx.simulate_keystrokes("down enter");
    draw(cx);
    cx.update(|_, cx| {
        assert_eq!(app.read(cx).selected, "beta");
        app.update(cx, |app, cx| {
            app.available = false;
            app.selected = "alpha";
            cx.notify();
        });
    });
    draw(cx);
    click(cx, "test-choice");
    assert!(cx.debug_bounds("test-option-alpha").is_some());
    assert!(cx.debug_bounds("test-option-beta").is_none());
    cx.simulate_keystrokes("enter");
    draw(cx);
    assert!(cx.debug_bounds("test-option-alpha").is_none());
    cx.update(|_, cx| assert_eq!(app.read(cx).commits.len(), 1));
}

struct LayoutHarness {
    custom: bool,
}

impl Render for LayoutHarness {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let custom = self.custom;
        div().p_4().child(
            ChoicePicker::new("layout-picker")
                .debug_selector(|| "layout-picker".into())
                .label("Provider default")
                .menu_width(px(240.))
                .choices(move |mut list, _, _| {
                    for index in 0..24 {
                        let title = format!("Model {index}");
                        let description = if index == 0 {
                            String::new()
                        } else {
                            "上下文 272K · A long description that must stay on one line".into()
                        };
                        let mut item = ChoiceItem::new(title.clone())
                            .checked(index == 0)
                            .description(description.clone())
                            .selector(format!("layout-option-{index}"));
                        if custom {
                            item = item.render(move |_, _| {
                                gpui_kit::component::h_flex()
                                    .w_full()
                                    .gap_2()
                                    .child(div().flex_shrink_0().child("◎"))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .child(div().truncate().child(title.clone()))
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_size(super::ui_text_size(11.))
                                                    .child(description.clone()),
                                            ),
                                    )
                                    .into_any_element()
                            });
                        }
                        list = list.item(item);
                    }
                    list
                }),
        )
    }
}

#[gpui_kit::test]
fn combobox_mixed_rows_keep_equal_heights_through_search_scroll_and_font_scaling(
    cx: &mut TestAppContext,
) {
    use gpui_kit::{ScrollDelta, ScrollWheelEvent, point, size};
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let host = cx.new(|_| LayoutHarness { custom: false });
        Root::new(host, window, cx)
    });
    cx.simulate_resize(size(px(600.), px(500.)));
    for font_size in [14., 20.] {
        cx.update(|window, cx| {
            gpui_kit::component::Theme::update(cx, |theme| theme.font_size = px(font_size));
            window.set_rem_size(px(font_size));
        });
        draw(cx);
        click(cx, "layout-picker");
        let first = cx.debug_bounds("layout-option-0").unwrap();
        let second = cx.debug_bounds("layout-option-1").unwrap();
        let third = cx.debug_bounds("layout-option-2").unwrap();
        assert_eq!(first.size.height, second.size.height);
        assert!(first.bottom() <= second.top());
        assert!(second.bottom() <= third.top());
        assert!(second.size.height >= px(36. * font_size / super::DEFAULT_UI_FONT_SIZE));
        cx.simulate_event(ScrollWheelEvent {
            position: second.center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-1500.))),
            ..Default::default()
        });
        draw(cx);
        assert!(cx.debug_bounds("layout-option-23").is_some());
        cx.simulate_input("Model 1");
        draw(cx);
        assert!(cx.debug_bounds("layout-option-0").is_none());
        cx.simulate_keystrokes("escape");
        draw(cx);
    }
}

#[gpui_kit::test]
fn combobox_custom_model_rows_reserve_space_after_single_line_default(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let host = cx.new(|_| LayoutHarness { custom: true });
        Root::new(host, window, cx)
    });
    draw(cx);
    click(cx, "layout-picker");
    let first = cx.debug_bounds("layout-option-0").unwrap();
    let second = cx.debug_bounds("layout-option-1").unwrap();
    let third = cx.debug_bounds("layout-option-2").unwrap();
    assert_eq!(first.size.height, second.size.height);
    assert!(first.bottom() <= second.top());
    assert!(second.bottom() <= third.top());
}
