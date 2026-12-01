use super::{ChatTypography, Theme, chat_markdown_view};
use gpui_kit::base::TextSelection;
use gpui_kit::{
    AppContext, ClipboardItem, Context, IntoElement, Modifiers, MouseButton, ParentElement, Pixels,
    Point, Render, SharedString, Styled, TestAppContext, VisualTestContext, Window, div, point, px,
};

struct Fixture {
    markdown: SharedString,
    numbered: bool,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let typography = ChatTypography {
            body_font: None,
            body_size: 15.,
            line_height: 1.5,
            code_font: "Consolas".into(),
            code_size: 13.,
            code_copy: true,
            syntax_highlight: true,
            code_line_numbers: self.numbered,
        };
        div().w(px(360.)).child(chat_markdown_view(
            "code-fixture".into(),
            self.markdown.clone(),
            &typography,
            "test-code",
            true,
        ))
    }
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
}

fn click(cx: &mut VisualTestContext, position: Point<Pixels>) {
    cx.simulate_mouse_move(position, None, Modifiers::default());
    cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::default());
}

fn copied(cx: &mut VisualTestContext) -> String {
    cx.update(|_, cx| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    })
}

#[gpui_kit::test]
fn fenced_blocks_copy_and_select_only_code_with_or_without_line_numbers(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    for numbered in [false, true] {
        let first = "\tlet first = 1;\n\t\t// 中文";
        let second = "second block";
        let markdown = format!("```rust\n{first}\n```\n\n```\n{second}\n```");
        let second_offset = markdown.find("```\nsecond").unwrap();
        // The GPUI debug selector helper requires a static string. This fixed
        // fixture allocates one selector per test window, not in production.
        let second_selector =
            Box::leak(format!("test-code-lines-{second_offset}-block").into_boxed_str());
        let (_, cx) = cx.add_window_view(|window, cx| {
            let fixture = cx.new(|_| Fixture {
                markdown: markdown.into(),
                numbered,
            });
            gpui_kit::component::Root::new(fixture, window, cx)
        });
        settle(cx);
        let first_bounds = cx.debug_bounds("test-code-lines-0-block").unwrap();
        let second_bounds = cx.debug_bounds(second_selector).unwrap();

        // Clicking one block must not suppress the other block's copy action.
        for (bounds, expected) in [(first_bounds, first), (second_bounds, second)] {
            click(cx, point(bounds.right() - px(24.), bounds.top() + px(17.)));
            assert_eq!(copied(cx), expected);
        }

        let line_height = cx.update(|_, cx| Theme::global(cx).mono_font_size * 1.6);
        let start = point(
            first_bounds.left() + px(if numbered { 39. } else { 17. }),
            first_bounds.top() + px(52.),
        );
        let end = point(first_bounds.right() - px(3.), start.y + line_height);
        cx.simulate_mouse_move(start, None, Modifiers::default());
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        settle(cx);
        assert_eq!(cx.update(TextSelection::selected_text), first);
        cx.update(|window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("sentinel".into()));
            window.dispatch_action(Box::new(gpui_kit::component::input::Copy), cx);
        });
        assert_eq!(copied(cx), first);
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
}

// Protects the rendering/selection boundary: tabs must have visible width,
// while a copied selection must retain the original tabs and Unicode bytes.
#[gpui_kit::test]
fn tab_indented_code_keeps_alignment_and_original_selection(cx: &mut TestAppContext) {
    use super::NumberedCode;
    use gpui_kit::{App, InteractiveElement, TextLayout, prelude::FluentBuilder};
    use std::{cell::RefCell, rc::Rc};

    struct SourceFixture {
        source: SharedString,
        wrap: bool,
        layout: Rc<RefCell<TextLayout>>,
        focus: gpui_kit::FocusHandle,
    }
    impl Render for SourceFixture {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let highlights = super::super::code_highlight::highlight_names("java", &self.source)
                .into_iter()
                .filter_map(|(range, name)| {
                    Theme::global(cx)
                        .highlight_theme
                        .style
                        .syntax
                        .style(name)
                        .map(|style| (range, style))
                })
                .collect();
            let code = NumberedCode::new("tab-source", self.source.clone(), highlights, None);
            *self.layout.borrow_mut() = code.text.layout().clone();
            div()
                .id("tab-source-fixture")
                .track_focus(&self.focus)
                .w(px(280.))
                .font_family("Consolas")
                .text_size(px(13.))
                .line_height(px(20.))
                .when(!self.wrap, |view| view.whitespace_nowrap())
                .child(code)
        }
    }

    cx.update(gpui_kit::init);
    let source = "\t@Resource\n    @Resource\n \t\tString 名称 = \"a long value that wraps in the narrow preview\";\n\treturn 名称;";
    for wrap in [false, true] {
        let layout = Rc::new(RefCell::new(TextLayout::default()));
        let captured = layout.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let fixture = cx.new(|cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                SourceFixture {
                    source: source.into(),
                    wrap,
                    layout: captured,
                    focus,
                }
            });
            gpui_kit::component::Root::new(fixture, window, cx)
        });
        settle(cx);
        let layout = layout.borrow().clone();
        let text = layout.text();
        let resources: Vec<_> = text.match_indices("@Resource").map(|(i, _)| i).collect();
        assert_eq!(resources.len(), 2);
        let first = layout.position_for_index(resources[0]).unwrap();
        let second = layout.position_for_index(resources[1]).unwrap();
        assert_eq!(first.x, second.x, "a tab aligns with four spaces");
        assert!(
            first.x > layout.bounds().left(),
            "indentation must be visible"
        );
        let string = layout
            .position_for_index(text.find("String").unwrap())
            .unwrap();
        assert!(string.x > first.x, "nested mixed indentation must advance");

        let drag = |cx: &mut VisualTestContext, start, end| {
            cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
            cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
            settle(cx);
        };
        let start = layout.position_for_index(0).unwrap() + point(px(0.), px(8.));
        let end = layout.position_for_index(text.len()).unwrap() + point(px(1.), px(8.));
        drag(cx, start, end);
        assert_eq!(cx.update(TextSelection::selected_text), source);
        cx.update(|window, cx| {
            window.dispatch_action(Box::new(gpui_kit::component::input::Copy), cx);
        });
        assert_eq!(copied(cx), source);

        cx.update(|window, cx: &mut App| TextSelection::clear(window, cx));
        let offset = text.find("String").unwrap();
        let start = layout.position_for_index(offset).unwrap() + point(px(0.), px(8.));
        let end = layout
            .position_for_index(offset + "String 名称".len())
            .unwrap()
            + point(px(0.), px(8.));
        drag(cx, start, end);
        assert_eq!(cx.update(TextSelection::selected_text), "String 名称");
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
fn streaming_code_updates_copy_content_and_preserves_mermaid_routing(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let output = slot.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        let fixture = cx.new(|_| Fixture {
            markdown: "```rust\nbefore".into(),
            numbered: false,
        });
        *output.borrow_mut() = Some(fixture.clone());
        gpui_kit::component::Root::new(fixture, window, cx)
    });
    let fixture = slot.borrow().as_ref().unwrap().clone();
    settle(cx);
    let bounds = cx.debug_bounds("test-code-lines-0-block").unwrap();
    click(cx, point(bounds.right() - px(24.), bounds.top() + px(17.)));
    assert_eq!(copied(cx), "before");
    cx.update(|_, cx| {
        fixture.update(cx, |fixture, cx| {
            fixture.markdown = "```rust\nafter 中文\n```\n\n```mermaid\ngraph TD\n A-->B".into();
            fixture.numbered = true;
            cx.notify();
        })
    });
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(3));
    settle(cx);
    assert!(cx.debug_bounds("mermaid-block").is_some());
    let bounds = cx.debug_bounds("test-code-lines-0-block").unwrap();
    click(cx, point(bounds.right() - px(24.), bounds.top() + px(17.)));
    assert_eq!(copied(cx), "after 中文");
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
}
