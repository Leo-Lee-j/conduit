//! Search stays inside the dropdown and never edits the conversation draft.
use super::*;
use gpui_kit::component::popover::PopoverState;

actions!(design_conversation_menu, [Previous, Next, Open]);

pub(super) struct ConversationMenu {
    app: Entity<ConduitApp>,
    project: u64,
    epoch: u64,
    popover: WeakEntity<PopoverState>,
    search: Entity<InputState>,
    selected: usize,
    scroll: ScrollHandle,
    copied: bool,
    delete_target: Option<u64>,
    _subscription: Subscription,
}

struct Row {
    id: u64,
    title: String,
    native_id: Option<String>,
    current: bool,
}

impl ConversationMenu {
    pub(super) fn new(
        app: Entity<ConduitApp>,
        project: u64,
        epoch: u64,
        popover: WeakEntity<PopoverState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Only the search field owns these keys: Enter on a copy button must
        // copy its ID, rather than navigating to the highlighted conversation.
        cx.bind_keys([
            KeyBinding::new("up", Previous, Some("DesignConversationMenu > Input")),
            KeyBinding::new("down", Next, Some("DesignConversationMenu > Input")),
            KeyBinding::new("enter", Open, Some("DesignConversationMenu > Input")),
        ]);
        let search = cx.new(|cx| {
            InputState::new(window, cx).placeholder(label("design.search_conversations"))
        });
        search.read(cx).focus_handle(cx).focus(window, cx);
        let subscription = cx.subscribe(&search, |menu, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                menu.selected = 0;
                menu.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
        });
        Self {
            app,
            project,
            epoch,
            popover,
            search,
            selected: 0,
            scroll: ScrollHandle::new(),
            copied: false,
            delete_target: None,
            _subscription: subscription,
        }
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let app = self.app.read(cx);
        if !app.design_board_view_matches(self.project, self.epoch) {
            return vec![];
        }
        let query = self.search.read(cx).value().trim().to_lowercase();
        app.design_project()
            .into_iter()
            .flat_map(DesignProject::conversations)
            .filter_map(|id| app.session(id))
            .filter(|session| !session.archived && !session.is_subagent)
            .filter_map(|session| {
                let title = if session.title.trim().is_empty() {
                    label("files.new_session").to_owned()
                } else {
                    session.title.clone()
                };
                let native_id = session.native_id.clone().filter(|id| !id.trim().is_empty());
                let matches = title.to_lowercase().contains(&query)
                    || format!("#{}", session.id).contains(&query)
                    || native_id
                        .as_ref()
                        .is_some_and(|id| id.to_lowercase().contains(&query));
                matches.then_some(Row {
                    id: session.id,
                    title,
                    native_id,
                    current: app.selected_session == Some(session.id),
                })
            })
            .collect()
    }

    fn dismiss(&self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self
            .popover
            .update(cx, |state, cx| state.dismiss(window, cx));
    }

    fn select(&self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        if !app.design_board_view_matches(self.project, self.epoch)
            || !app.can_enter_mode(WorkMode::Design)
            || app.composer_save_pending()
            || !app
                .session(id)
                .is_some_and(|s| !s.archived && !s.is_subagent)
            || !app
                .design_project()
                .is_some_and(|p| p.owns_conversation(id))
        {
            return;
        }
        self.dismiss(window, cx);
        self.app.update(cx, |app, cx| {
            app.select_project_conversation(self.project, Some(id), window, cx);
        });
    }

    fn copy(&mut self, id: u64, cx: &mut Context<Self>) {
        let app = self.app.read(cx);
        if !app.design_board_view_matches(self.project, self.epoch)
            || !app
                .design_project()
                .is_some_and(|p| p.owns_conversation(id))
        {
            return;
        }
        if let Some(native_id) = app
            .session(id)
            .filter(|s| !s.archived && !s.is_subagent)
            .and_then(|s| s.native_id.as_ref())
            .filter(|id| !id.trim().is_empty())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(native_id.clone()));
            self.copied = true;
            cx.notify();
        }
    }

    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.rows(cx).len();
        if count > 0 {
            self.selected = if forward {
                (self.selected + 1).min(count - 1)
            } else {
                self.selected.saturating_sub(1)
            };
            self.scroll.scroll_to_item(self.selected);
            cx.notify();
        }
    }

    fn remove(&mut self, id: u64, archive: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.app.update(cx, |app, cx| {
            if app.design_board_view_matches(self.project, self.epoch) {
                app.remove_design_conversation(id, archive, window, cx);
            }
        });
        self.delete_target = None;
        self.selected = self.selected.min(self.rows(cx).len().saturating_sub(1));
        self.search.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }
}

impl Render for ConversationMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows(cx);
        let app = self.app.read(cx);
        let ready = app.design_board_view_matches(self.project, self.epoch)
            && app.can_enter_mode(WorkMode::Design)
            && !app.composer_save_pending();
        let can_create = ready && app.writable;
        let mut list = v_flex()
            .id("design-conversations-results")
            .debug_selector(|| "design-conversations-results".into())
            .max_h((window.viewport_size().height - px(260.)).clamp(px(80.), px(340.)))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .gap_1();
        for (index, row) in rows.iter().enumerate() {
            let id = row.id;
            let row_label = row.title.clone();
            let manageable = app.can_manage_design_conversation(id, cx);
            list = list.child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap_1()
                    .items_center()
                    .rounded(px(6.))
                    .when(index == self.selected, |r| {
                        r.bg(rgb(palette().surface_hover))
                    })
                    .child(
                        Button::new(("design-chat-history", id))
                            .debug_selector(move || format!("design-chat-history-{id}"))
                            .ghost()
                            .flex_1()
                            .min_w_0()
                            .h(px(34.))
                            .px_2()
                            .disabled(!ready)
                            .accessibility_label(row_label.clone())
                            .tooltip(row_label.clone())
                            .child(
                                h_flex()
                                    .w_full()
                                    .min_w_0()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_left()
                                            .truncate()
                                            .child(row_label),
                                    )
                                    .when(row.current, |r| {
                                        r.child(Icon::new(IconName::Check).small())
                                    }),
                            )
                            .on_click(
                                cx.listener(move |menu, _, window, cx| menu.select(id, window, cx)),
                            ),
                    )
                    .child(
                        Button::new(("design-chat-copy-id", id))
                            .debug_selector(move || format!("design-chat-copy-id-{id}"))
                            .small()
                            .ghost()
                            .icon(IconName::Copy)
                            .disabled(row.native_id.is_none())
                            .accessibility_label(label("sidebar.copy_session_id"))
                            .tooltip(label(if row.native_id.is_some() {
                                "sidebar.copy_session_id"
                            } else {
                                "design.session_id_pending"
                            }))
                            .on_click(cx.listener(move |menu, _, _, cx| {
                                cx.stop_propagation();
                                menu.copy(id, cx);
                            })),
                    )
                    .child(
                        Button::new(("design-chat-archive", id))
                            .debug_selector(move || format!("design-chat-archive-{id}"))
                            .small()
                            .ghost()
                            .icon(FullIconName::Archive)
                            .disabled(!manageable)
                            .accessibility_label(label("sidebar.archive"))
                            .tooltip(label("sidebar.archive"))
                            .on_click(cx.listener(move |menu, _, window, cx| {
                                cx.stop_propagation();
                                menu.remove(id, true, window, cx);
                            })),
                    )
                    .child(
                        Button::new(("design-chat-delete", id))
                            .debug_selector(move || format!("design-chat-delete-{id}"))
                            .small()
                            .ghost()
                            .icon(FullIconName::Trash)
                            .disabled(!manageable)
                            .accessibility_label(label("sessions.delete_session"))
                            .tooltip(label("sessions.delete_session"))
                            .on_click(cx.listener(move |menu, _, _, cx| {
                                cx.stop_propagation();
                                menu.delete_target = Some(id);
                                cx.notify();
                            })),
                    ),
            );
            if self.delete_target == Some(id) {
                list = list.child(
                    v_flex()
                        .gap_2()
                        .px_2()
                        .py_2()
                        .debug_selector(|| "design-chat-delete-confirmation".into())
                        .child(div().text_xs().child(conduit::i18n::format(
                            "sessions.permanently_delete_and_its_messages_this_cannot",
                            &[("title", row.title.clone())],
                        )))
                        .child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("design-chat-delete-cancel")
                                        .debug_selector(|| "design-chat-delete-cancel".into())
                                        .small()
                                        .ghost()
                                        .label(label("git_branches.cancel"))
                                        .on_click(cx.listener(|menu, _, _, cx| {
                                            menu.delete_target = None;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("design-chat-delete-confirm")
                                        .debug_selector(|| "design-chat-delete-confirm".into())
                                        .small()
                                        .danger()
                                        .label(label("sessions.delete_session"))
                                        .disabled(!manageable)
                                        .on_click(cx.listener(move |menu, _, window, cx| {
                                            menu.remove(id, false, window, cx)
                                        })),
                                ),
                        ),
                );
            }
        }
        v_flex()
            .id("design-conversations-menu")
            .debug_selector(|| "design-conversations-menu".into())
            .key_context("DesignConversationMenu")
            .w((window.viewport_size().width - px(64.)).clamp(px(0.), px(380.)))
            .gap_2()
            .on_action(cx.listener(|menu, _: &Previous, _, cx| menu.step(false, cx)))
            .on_action(cx.listener(|menu, _: &Next, _, cx| menu.step(true, cx)))
            .on_action(cx.listener(|menu, _: &Open, window, cx| {
                if let Some(row) = menu.rows(cx).get(menu.selected) {
                    menu.select(row.id, window, cx);
                }
            }))
            .child(
                div()
                    .debug_selector(|| "design-conversations-search".into())
                    .child(Input::new(&self.search).h(px(30.))),
            )
            .child(list)
            .when(rows.is_empty(), |menu| {
                menu.child(
                    div()
                        .debug_selector(|| "design-conversations-empty".into())
                        .px_2()
                        .py_3()
                        .text_sm()
                        .text_color(rgb(palette().muted))
                        .child(label("design.no_matching_conversations")),
                )
            })
            .child(
                h_flex()
                    .items_center()
                    .border_t_1()
                    .border_color(rgb(palette().border))
                    .pt_2()
                    .child(
                        Button::new("design-chat-new")
                            .debug_selector(|| "design-chat-new".into())
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label(label("design.new_conversation"))
                            .disabled(!can_create)
                            .on_click(cx.listener(|menu, _, window, cx| {
                                menu.dismiss(window, cx);
                                menu.app.update(cx, |app, cx| {
                                    if app.design_board_view_matches(menu.project, menu.epoch)
                                        && let Some(index) = app.selected_workspace
                                    {
                                        app.new_design_conversation(index, window, cx);
                                    }
                                });
                            })),
                    )
                    .child(div().flex_1())
                    .when(self.copied, |footer| {
                        footer.child(
                            div()
                                .debug_selector(|| "design-conversations-copied".into())
                                .text_xs()
                                .text_color(rgb(palette().muted))
                                .child(label("chat.copied")),
                        )
                    }),
            )
    }
}
