use super::{ChoiceItem, ChoicePicker};
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement, IntoElement, Modifiers, MouseButton,
    ParentElement, Render, Styled, TestAppContext, VisualTestContext, Window,
    component::{Root, v_flex},
    div, px,
};
use std::{cell::RefCell, rc::Rc};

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
