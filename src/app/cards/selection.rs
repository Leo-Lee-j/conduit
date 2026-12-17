//! Floating "copy / add card" capsule over a transcript text selection.
use super::*;

#[derive(Clone)]
pub(super) struct Menu {
    /// Captured on open: pressing the capsule may clear the live selection.
    text: SharedString,
    position: Point<Pixels>,
    session: Option<u64>,
    seq: u64,
    copied: bool,
}

impl ConduitApp {
    /// Opens the capsule at a window position when the transcript has a selection.
    pub(in crate::app) fn open_selection_menu(
        &mut self,
        session: Option<u64>,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let text = TextSelection::selected_text(window, cx);
        if text.trim().is_empty() {
            self.close_selection_menu(cx);
            return false;
        }
        self.cards.seq = self.cards.seq.wrapping_add(1);
        self.cards.selection = Some(Menu {
            text: text.into(),
            position,
            session,
            seq: self.cards.seq,
            copied: false,
        });
        cx.notify();
        true
    }

    pub(in crate::app) fn cards_selection_open(&self) -> bool {
        self.cards.selection.is_some()
    }

    pub(in crate::app) fn close_selection_menu(&mut self, cx: &mut Context<Self>) {
        if self.cards.selection.take().is_some() {
            cx.notify();
        }
    }

    fn copy_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.cards.selection.as_mut() else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(menu.text.to_string()));
        menu.copied = true;
        let seq = menu.seq;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(700))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .cards
                    .selection
                    .as_ref()
                    .is_some_and(|menu| menu.seq == seq)
                {
                    this.close_selection_menu(cx);
                }
            });
        })
        .detach();
    }

    fn add_selection_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.cards.selection.take() else {
            return;
        };
        let draft = Draft {
            body: menu.text.to_string(),
            format: Format::Plain,
            session: menu.session.and_then(|id| self.card_session(id)),
        };
        if matches!(
            self.add_card(draft, Some(menu.position), window, cx),
            AddOutcome::Added { .. }
        ) {
            // The text has "become" the card that is flying away.
            TextSelection::clear(window, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn selection_menu_overlay(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let menu = self.cards.selection.clone()?;
        let copy_label = conduit::i18n::text_static(if menu.copied {
            "chat.copied"
        } else {
            "cards.copy_selection"
        });
        let add_label = conduit::i18n::text_static("cards.add_selection");
        let reduce_motion = cx.reduce_motion();
        let capsule = h_flex()
            .id("chat-selection-menu")
            .debug_selector(|| "chat-selection-menu".into())
            .occlude()
            // Pressing the capsule must not start a new selection or close it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .relative()
            .gap(px(2.))
            .p(px(3.))
            .rounded_full()
            .border_1()
            .border_color(rgb(palette().border))
            .bg(rgb(palette().surface_strong))
            .shadow_md()
            .child(
                Button::new("chat-selection-copy")
                    .debug_selector(|| "chat-selection-copy".into())
                    .ghost()
                    .small()
                    .rounded_full()
                    .icon(if menu.copied {
                        Icon::new(IconName::Check).text_color(rgb(palette().diff_add_text))
                    } else {
                        Icon::new(IconName::Copy)
                    })
                    .label(copy_label)
                    .accessibility_label(copy_label)
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.copy_selection(window, cx))),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(rgb(palette().border)))
            .child(
                Button::new("chat-selection-card")
                    .debug_selector(|| "chat-selection-card".into())
                    .ghost()
                    .small()
                    .rounded_full()
                    .icon(
                        Icon::new(FullIconName::BookmarkPlus)
                            .text_color(rgb(motion::Rarity::Legendary.frame().0)),
                    )
                    .label(add_label)
                    .accessibility_label(add_label)
                    .cursor_pointer()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.add_selection_card(window, cx)),
                    ),
            )
            .with_animation(
                ("chat-selection-menu", menu.seq),
                Animation::new(motion::MENU),
                move |el, p| {
                    let (offset, opacity) = motion::menu(if reduce_motion { 1. } else { p });
                    el.top(px(offset)).opacity(opacity)
                },
            );
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .anchor(Anchor::BottomLeft)
                    .offset(point(px(-40.), px(-10.)))
                    .snap_to_window_with_margin(px(8.))
                    .child(capsule),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}
