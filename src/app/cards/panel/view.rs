//! Binder grid, flip-to-inspect view and panel layout.
use super::*;

const TILE_HEIGHT: f32 = 176.;

impl CardsPanel {
    fn star_icon(&self, id: u64, starred: bool, size: f32) -> AnyElement {
        let icon = Icon::new(FullIconName::Star).size(px(size));
        let icon = if starred {
            icon.text_color(rgb(motion::FOIL.0))
        } else {
            icon.text_color(rgb(palette().faint))
        };
        match self.star_pop {
            Some((target, seq)) if target == id && starred => icon
                .with_animation(
                    ("card-star-pop", seq),
                    Animation::new(motion::STAR),
                    move |icon, p| {
                        let (turn, scale) = motion::star(p);
                        icon.rotate(radians(turn)).size(px(size * scale))
                    },
                )
                .into_any_element(),
            _ => icon.into_any_element(),
        }
    }

    fn star_button(&self, row: &Row, writable: bool, cx: &mut Context<Self>) -> Button {
        let id = row.id;
        let starred = row.starred;
        let tooltip = conduit::i18n::text_static(if starred {
            "cards.unstar"
        } else {
            "cards.star"
        });
        Button::new(("card-star", id))
            .debug_selector(move || format!("card-star-{id}"))
            .ghost()
            .xsmall()
            .compact()
            .size(px(22.))
            .rounded_full()
            .tooltip(tooltip)
            .accessibility_label(tooltip)
            .cursor_pointer()
            .disabled(!writable)
            .child(self.star_icon(id, starred, 13.))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_star(id, !starred, cx);
            }))
    }

    fn render_tile(&self, row: Row, writable: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = row.id;
        let group = SharedString::from(format!("card-{id}"));
        let (edge, _) = face::frame_colors(row.rarity, row.starred);
        let star = self.star_button(&row, writable, cx);
        let star = if row.starred {
            star
        } else {
            star.opacity(0.)
                .group_hover(group.clone(), |style| style.opacity(1.))
                .focus_visible(|style| style.opacity(1.))
        };
        let session = row
            .session
            .as_ref()
            .map(|(_, session, _)| format!("#{session}"));
        let inner = face::surface()
            .gap(px(6.))
            .px(px(10.))
            .pt(px(8.))
            .pb(px(6.))
            .child(face::header(
                id,
                row.stars,
                row.rarity,
                row.starred,
                row.format,
                row.hash,
                false,
            ))
            .child(
                div()
                    .min_w_0()
                    .text_size(ui_text_size(13.))
                    .line_height(relative(1.3))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(palette().text))
                    .line_clamp(2)
                    .child(row.heading.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .text_size(ui_text_size(11.))
                    .line_height(relative(1.5))
                    .italic()
                    .text_color(rgb(palette().muted))
                    .line_clamp(4)
                    .child(row.preview.clone()),
            )
            .child(
                h_flex()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .text_size(ui_text_size(10.))
                    .text_color(rgb(palette().faint))
                    .when_some(session, |footer, session| {
                        footer.child(
                            h_flex()
                                .gap(px(2.))
                                .items_center()
                                .child(Icon::new(FullIconName::MessageSquare).size(px(10.)))
                                .child(session),
                        )
                    })
                    .child(div().flex_1())
                    .child(card_date(row.created_at, false))
                    .child(star),
            )
            .when_some(
                self.shine
                    .filter(|(target, _)| *target == id && !cx.reduce_motion()),
                |inner, (_, seq)| inner.child(face::shine(id, seq, row.starred)),
            );
        let tile = face::frame(row.rarity, row.starred)
            .id(("card", id))
            .debug_selector(move || format!("card-{id}"))
            .group(group)
            .flex_1()
            .min_w_0()
            .h(px(TILE_HEIGHT))
            .cursor_pointer()
            .hover(move |style| style.top(px(-3.)).shadow(face::glow(edge, 1.7)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    let seq = this.next_seq();
                    this.shine = Some((id, seq));
                    cx.notify();
                }
            }))
            .child(inner)
            .on_click(cx.listener(move |this, _, window, cx| this.inspect(id, window, cx)));
        let reduce_motion = cx.reduce_motion();
        let tile = match self.reveal {
            Some((target, seq)) if target == id && !reduce_motion => tile
                .with_animation(
                    ("card-reveal", seq),
                    Animation::new(motion::REVEAL),
                    move |tile, p| tile.shadow(face::glow(edge, 1. + 1.5 * motion::reveal(p))),
                )
                .into_any_element(),
            _ => tile.into_any_element(),
        };
        match self.removing {
            Some((target, seq)) if target == id => div()
                .relative()
                .flex_1()
                .min_w_0()
                .child(tile)
                .with_animation(
                    ("card-remove", seq),
                    Animation::new(motion::REMOVE),
                    |el, p| {
                        let (opacity, offset) = motion::remove(p);
                        el.opacity(opacity).left(px(offset))
                    },
                )
                .into_any_element(),
            _ => tile,
        }
    }

    fn render_body(&self, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(body) = &row.body else {
            return div().into_any_element();
        };
        match row.format {
            Format::Plain => div()
                .text_size(ui_text_size(13.))
                .line_height(relative(1.6))
                .cursor_text()
                .child(gpui_kit::base::SelectableText::new(
                    SharedString::from(format!("card-text-{}", row.id)),
                    body.clone(),
                ))
                .into_any_element(),
            Format::Markdown => {
                let Some(app) = self.app.upgrade() else {
                    return div().into_any_element();
                };
                let typography = app.read(cx).chat_typography();
                let state = window.use_keyed_state(
                    SharedString::from(format!("card-markdown-{}", row.id)),
                    cx,
                    |_, cx| gpui_kit::base::text::TextViewState::markdown(body, cx),
                );
                state.update(cx, |state, cx| state.set_text(body, cx));
                div()
                    .min_w_0()
                    .child(typography::styled_markdown_view(
                        gpui_kit::component::text::TextView::new(&state),
                        &typography,
                        &format!("card-code-{}", row.id),
                        true,
                        None,
                    ))
                    .into_any_element()
            }
        }
    }

    fn render_editor(&self, editor: &Editor, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .gap_2()
            .child(
                Input::new(&editor.title)
                    .h(px(28.))
                    .text_size(ui_text_size(12.))
                    .aria_label(conduit::i18n::text_static("cards.title_placeholder")),
            )
            .child(
                Textarea::new(&editor.body)
                    .text_size(ui_text_size(12.))
                    .aria_label(conduit::i18n::text_static("cards.body")),
            )
            .when_some(editor.error, |form, error| {
                form.child(
                    div()
                        .text_size(ui_text_size(11.))
                        .text_color(rgb(palette().danger_text))
                        .child(conduit::i18n::text_static(error)),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_1()
                    .child(
                        Button::new("card-edit-cancel")
                            .ghost()
                            .small()
                            .label(conduit::i18n::text_static("cards.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editor = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("card-edit-save")
                            .primary()
                            .small()
                            .label(conduit::i18n::text_static("cards.save"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_edit(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn tool_button(id: (&'static str, u64), icon: FullIconName, tooltip: &'static str) -> Button {
        let tooltip = conduit::i18n::text_static(tooltip);
        let selector = format!("{}-{}", id.0, id.1);
        Button::new(id)
            .debug_selector(move || selector.clone())
            .ghost()
            .small()
            .compact()
            .icon(icon)
            .tooltip(tooltip)
            .accessibility_label(tooltip)
            .cursor_pointer()
    }

    /// A tile-sized light face growing to fill the pane; the full card follows.
    fn render_expand(row: &Row, seq: u64) -> AnyElement {
        let (rarity, starred, hash, format, id, stars) = (
            row.rarity,
            row.starred,
            row.hash,
            row.format,
            row.id,
            row.stars,
        );
        let (heading, preview) = (row.heading.clone(), row.preview.clone());
        h_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .justify_center()
            .child(
                div()
                    .debug_selector(|| "card-expand".into())
                    .min_w_0()
                    .with_animation(
                        ("card-expand", seq),
                        Animation::new(motion::EXPAND),
                        move |el, p| {
                            let (width, height, opacity) = motion::expand(p);
                            el.w(relative(width))
                                .h(relative(height))
                                .opacity(opacity)
                                .child(
                                    face::frame(rarity, starred).size_full().child(
                                        face::surface()
                                            .px(px(14.))
                                            .py(px(12.))
                                            .gap(px(10.))
                                            .child(face::header(
                                                id, stars, rarity, starred, format, hash, true,
                                            ))
                                            .child(
                                                div()
                                                    .text_size(ui_text_size(16.))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(rgb(palette().text))
                                                    .line_clamp(2)
                                                    .child(heading.clone()),
                                            )
                                            .child(
                                                div()
                                                    .min_h_0()
                                                    .overflow_hidden()
                                                    .text_size(ui_text_size(12.))
                                                    .line_height(relative(1.5))
                                                    .italic()
                                                    .text_color(rgb(palette().muted))
                                                    .child(preview.clone()),
                                            ),
                                    ),
                                )
                        },
                    ),
            )
            .into_any_element()
    }

    /// Lightweight faces drawn while the card flips; the full card follows.
    fn render_flip(row: &Row, seq: u64) -> AnyElement {
        let (rarity, starred, hash, format, id, stars) = (
            row.rarity,
            row.starred,
            row.hash,
            row.format,
            row.id,
            row.stars,
        );
        let heading = row.heading.clone();
        // Width is a fraction of this container, which must not grow with content.
        h_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .justify_center()
            .child(
                div()
                    .debug_selector(|| "card-flip".into())
                    .h_full()
                    .min_w_0()
                    .overflow_hidden()
                    .with_animation(
                        ("card-flip", seq),
                        Animation::new(motion::FLIP),
                        move |el, p| {
                            let (width, front) = motion::flip(p);
                            let face = if front {
                                face::frame(rarity, starred).size_full().child(
                                    face::surface()
                                        .px(px(14.))
                                        .py(px(12.))
                                        .gap(px(10.))
                                        .child(face::header(
                                            id, stars, rarity, starred, format, hash, true,
                                        ))
                                        .child(
                                            div()
                                                .text_size(ui_text_size(16.))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(palette().text))
                                                .line_clamp(2)
                                                .child(heading.clone()),
                                        ),
                                )
                            } else {
                                face::back(rarity, starred)
                            };
                            // The face keeps full width, centered in the narrowing
                            // clip box, so it turns edge-on instead of reflowing.
                            let scale = 1. / width;
                            el.relative().w(relative(width)).child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .h_full()
                                    .w(relative(scale))
                                    .left(relative((1. - scale) / 2.))
                                    .child(face),
                            )
                        },
                    ),
            )
            .into_any_element()
    }

    fn render_inspect(
        &self,
        rows: &[Row],
        writable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let inspect = self.inspecting?;
        let position = rows.iter().position(|row| row.id == inspect.id)?;
        let row = &rows[position];
        let id = row.id;
        let previous = position.checked_sub(1).map(|i| rows[i].id);
        let next = rows.get(position + 1).map(|row| row.id);
        let nav = h_flex()
            .px_2()
            .pb_2()
            .gap_1()
            .items_center()
            .flex_shrink_0()
            .child(
                Button::new("card-inspect-back")
                    .debug_selector(|| "card-inspect-back".into())
                    .ghost()
                    .small()
                    .icon(IconName::ArrowLeft)
                    .label(conduit::i18n::text_static("cards.back_to_deck"))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.close_inspect(cx))),
            )
            .child(div().flex_1())
            .child(
                Self::tool_button(
                    ("card-prev", id),
                    FullIconName::ChevronLeft,
                    "cards.previous",
                )
                .disabled(previous.is_none())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(previous) = previous {
                        this.open_card(previous, false, false, window, cx);
                    }
                })),
            )
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .text_color(rgb(palette().faint))
                    .child(format!("{} / {}", position + 1, rows.len())),
            )
            .child(
                Self::tool_button(("card-next", id), FullIconName::ChevronRight, "cards.next")
                    .disabled(next.is_none())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(next) = next {
                            this.inspect(next, window, cx);
                        }
                    })),
            );
        let phase = if cx.reduce_motion() {
            Phase::Full
        } else {
            inspect.phase(cx.background_executor().now())
        };
        let card = match phase {
            Phase::Shuffle => Self::render_shuffle(row, inspect.seq),
            Phase::Expand => Self::render_expand(row, inspect.seq),
            Phase::Flip => Self::render_flip(row, inspect.seq),
            Phase::Full => self.render_inspected_card(row, writable, window, cx),
        };
        Some(
            v_flex()
                .debug_selector(|| "card-inspect".into())
                .flex_1()
                .min_h_0()
                .min_w_0()
                .child(nav)
                .child(
                    // Wide Markdown (long code lines, tables) must scroll inside
                    // the card instead of widening the panel. The glow extends
                    // 12px beyond the frame, so we need 14px padding to avoid clipping.
                    div()
                        .flex_1()
                        .min_h_0()
                        .min_w_0()
                        .overflow_hidden()
                        .px(px(14.))
                        .pb(px(16.))
                        .flex()
                        .child(card),
                )
                .into_any_element(),
        )
    }

    /// Three card backs shuffling in place before a drawn card is revealed.
    fn render_shuffle(row: &Row, seq: u64) -> AnyElement {
        let (rarity, starred) = (row.rarity, row.starred);
        h_flex()
            .debug_selector(|| "card-shuffle".into())
            .flex_1()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .justify_center()
            .child(
                div()
                    .relative()
                    .w(relative(0.62))
                    .h(relative(0.7))
                    .children((0..3).map(move |index| {
                        div()
                            .absolute()
                            .size_full()
                            .child(face::back(rarity, starred && index == 2))
                            .with_animation(
                                ("card-shuffle", seq * 4 + index as u64),
                                Animation::new(motion::SHUFFLE),
                                move |el, p| {
                                    let (dx, dy) = motion::shuffle(p, index);
                                    el.left(px(dx)).top(px(dy))
                                },
                            )
                    })),
            )
            .into_any_element()
    }

    fn render_inspected_card(
        &self,
        row: &Row,
        writable: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = row.id;
        let body = match self.editor.as_ref().filter(|editor| editor.id == id) {
            Some(editor) => self.render_editor(editor, cx),
            None => self.render_body(row, window, cx),
        };
        let session =
            row.session.clone().map(|(title, session, available)| {
                let title = if title.is_empty() {
                    conduit::i18n::text_static("cards.untitled_session").to_owned()
                } else {
                    title
                };
                h_flex()
                    .id(("card-session", id))
                    .debug_selector(move || format!("card-session-{id}"))
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded_full()
                    .bg(rgb(palette().surface_hover))
                    .when(available, |link| {
                        link.cursor_pointer()
                            .hover(|style| style.text_color(rgb(palette().text)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_session(id, window, cx)
                            }))
                    })
                    .when(!available, |link| link.opacity(0.6))
                    .child(Icon::new(FullIconName::MessageSquare).size(px(11.)))
                    .child(div().min_w_0().truncate().child(title))
                    .child(div().flex_shrink_0().child(format!("#{session}")))
                    .when(!available, |link| {
                        link.child(
                            div()
                                .flex_shrink_0()
                                .child(conduit::i18n::text_static("cards.session_missing")),
                        )
                    })
            });
        let card = face::frame(row.rarity, row.starred)
            .id(("card-inspected", id))
            .debug_selector(move || format!("card-inspected-{id}"))
            .size_full()
            .min_w_0()
            .child(
                face::surface()
                    .px(px(14.))
                    .py(px(12.))
                    .gap(px(10.))
                    .child(face::header(
                        id,
                        row.stars,
                        row.rarity,
                        row.starred,
                        row.format,
                        row.hash,
                        true,
                    ))
                    .child(
                        div()
                            .text_size(ui_text_size(16.))
                            .line_height(relative(1.3))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(palette().text))
                            .child(row.heading.clone()),
                    )
                    .child(div().h(px(1.)).flex_shrink_0().bg(rgb(palette().border)))
                    .child(
                        div()
                            .id(("card-body", id))
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .w_full()
                            .overflow_x_hidden()
                            .overflow_y_scroll()
                            .child(div().w_full().min_w_0().child(body)),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .items_center()
                            .flex_shrink_0()
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(palette().faint))
                            .when_some(session, |footer, session| footer.child(session))
                            .when(row.session.is_none(), |footer| footer.child(div().flex_1()))
                            .child(div().flex_shrink_0().child(card_date(row.created_at, true)))
                            .child(self.star_button(row, writable, cx))
                            .child(
                                Self::tool_button(
                                    ("card-edit", id),
                                    FullIconName::Pencil,
                                    "cards.edit",
                                )
                                .disabled(!writable)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| this.start_edit(id, window, cx),
                                )),
                            )
                            .child(
                                Self::tool_button(
                                    ("card-delete", id),
                                    FullIconName::Trash,
                                    "cards.delete",
                                )
                                .disabled(!writable)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| this.delete(id, window, cx),
                                )),
                            ),
                    ),
            );
        match self.removing {
            Some((target, seq)) if target == id => div()
                .relative()
                .size_full()
                .child(card)
                .with_animation(
                    ("card-remove", seq),
                    Animation::new(motion::REMOVE),
                    |el, p| {
                        let (opacity, offset) = motion::remove(p);
                        el.opacity(opacity).left(px(offset))
                    },
                )
                .into_any_element(),
            _ => card.into_any_element(),
        }
    }

    fn render_empty(&self, searching: bool) -> AnyElement {
        v_flex()
            .debug_selector(|| "cards-empty".into())
            .flex_1()
            .items_center()
            .justify_center()
            .gap_3()
            .px_4()
            .text_center()
            .child(
                div()
                    .w(px(120.))
                    .h(px(160.))
                    .opacity(if searching { 0.5 } else { 0.9 })
                    .child(face::back(Rarity::Legendary, false)),
            )
            .child(
                div()
                    .text_size(ui_text_size(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(palette().muted))
                    .child(conduit::i18n::text_static(if searching {
                        "cards.no_match"
                    } else {
                        "cards.empty_title"
                    })),
            )
            .when(!searching, |empty| {
                empty.child(
                    div()
                        .text_size(ui_text_size(12.))
                        .line_height(relative(1.5))
                        .text_color(rgb(palette().faint))
                        .child(conduit::i18n::text_static("cards.empty_hint")),
                )
            })
            .into_any_element()
    }

    fn render_header(&self, total: usize, starred: usize, cx: &mut Context<Self>) -> Div {
        sidebar::navigation_header()
            .gap_2()
            .child(
                div()
                    .text_size(ui_text_size(16.))
                    .font_semibold()
                    .text_color(rgb(palette().text))
                    .child(conduit::i18n::text_static("cards.title")),
            )
            .child(
                div()
                    .debug_selector(|| "cards-count".into())
                    .px(px(6.))
                    .rounded_full()
                    .bg(rgb(palette().surface_hover))
                    .text_size(ui_text_size(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(palette().muted))
                    .child(conduit::i18n::format(
                        "cards.count",
                        &[("count", total.to_string()), ("foil", starred.to_string())],
                    )),
            )
            .child(div().flex_1())
            .child(
                Button::new("cards-draw")
                    .debug_selector(|| "cards-draw".into())
                    .ghost()
                    .small()
                    .compact()
                    .icon(FullIconName::Dices)
                    .disabled(total == 0)
                    .tooltip(conduit::i18n::text_static("cards.draw"))
                    .accessibility_label(conduit::i18n::text_static("cards.draw"))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.draw_random(window, cx))),
            )
            .child(
                Button::new("cards-starred-only")
                    .debug_selector(|| "cards-starred-only".into())
                    .ghost()
                    .small()
                    .compact()
                    .icon(
                        Icon::new(FullIconName::Star).when(self.starred_only, |icon| {
                            icon.text_color(rgb(motion::FOIL.0))
                        }),
                    )
                    .selected(self.starred_only)
                    .tooltip(conduit::i18n::text_static("cards.starred_only"))
                    .accessibility_label(conduit::i18n::text_static("cards.starred_only"))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.starred_only = !this.starred_only;
                        cx.notify();
                    })),
            )
    }

    fn render_grid(
        &mut self,
        rows: Vec<Row>,
        writable: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let columns = self.columns(cx);
        self.grid_columns = columns;
        let mut lines = Vec::new();
        let mut rows = rows.into_iter().peekable();
        while rows.peek().is_some() {
            let tiles: Vec<_> = rows
                .by_ref()
                .take(columns)
                .map(|row| self.render_tile(row, writable, cx))
                .collect();
            let missing = columns - tiles.len();
            lines.push(
                h_flex()
                    .gap(px(10.))
                    .flex_shrink_0()
                    .children(tiles)
                    .children((0..missing).map(|_| div().flex_1())),
            );
        }
        div()
            .id("cards-list")
            .debug_selector(|| "cards-list".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .flex()
            .flex_col()
            .gap(px(12.))
            .px_2()
            .pt(px(6.))
            .pb_3()
            .children(lines)
            .into_any_element()
    }
}

impl Render for CardsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let search = self.search_input(window, cx);
        let query = search.read(cx).value().to_string();
        let (total, writable, rows) = self.rows(&query, cx);
        let starred = self
            .app
            .upgrade()
            .map(|app| {
                app.read(cx)
                    .store
                    .cards
                    .cards
                    .iter()
                    .filter(|c| c.starred)
                    .count()
            })
            .unwrap_or(0);
        let searching = !query.trim().is_empty() || self.starred_only;
        let header = self.render_header(total, starred, cx);
        let content = match self.render_inspect(&rows, writable, window, cx) {
            Some(inspect) => inspect,
            None => {
                self.inspecting = None;
                if rows.is_empty() {
                    self.render_empty(searching && total > 0)
                } else {
                    self.render_grid(rows, writable, cx)
                }
            }
        };
        sidebar::navigation_pane()
            .debug_selector(|| "cards-panel".into())
            .track_focus(&self.focus)
            .on_key_down(
                cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.on_key(event, window, cx)
                }),
            )
            .child(header)
            .when(self.inspecting.is_none(), |pane| {
                pane.child(
                    div().px_2().pb_2().flex_shrink_0().child(
                        Input::new(&search)
                            .h(px(28.))
                            .text_size(ui_text_size(12.))
                            .aria_label(conduit::i18n::text_static("cards.search")),
                    ),
                )
            })
            .child(content)
    }
}
