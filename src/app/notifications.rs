//! Notification presentation and navigation. Business workflows publish through `notify_user`.
use super::plugin_ui::right::{RightBody, RightView};
use super::*;
use crate::notifications::{
    ApprovalCategory, Center, Level, Lifecycle, Notice, Presentation, Record, Source, Target,
    history::History,
};
use conduit::plugins::{builtins, ids::ViewId, state::ViewInstanceKey};
use gpui::Anchor;

mod approvals;
use approvals::ApprovalBinding;
pub(super) use approvals::{approval_message, approval_preview};
use gpui_kit::component::{
    alert::Alert,
    notification::{Notification, NotificationDelivery, NotificationType},
};

struct AppToast;
struct OverflowToast;

pub(super) struct NotificationUi {
    pub center: Center,
    history: History,
    pending: Vec<u64>,
    visible: HashMap<u64, u64>,
    system_visible: HashMap<u64, u64>,
    pub(super) system_preference: Option<bool>,
    pub(super) system_available: bool,
    system_checked_at: Option<Instant>,
    banners: BTreeMap<u64, Record>,
    overflow: usize,
    overflow_shown: usize,
    pub unread_only: bool,
    pub scroll: ListState,
    rows: Vec<u64>,
    list_unread_only: bool,
    list_revision: Option<u64>,
    #[cfg(all(test, feature = "ui-tests"))]
    row_renders: std::cell::Cell<usize>,
    return_focus: Option<FocusHandle>,
    focus: FocusHandle,
    pub view: Option<Entity<NotificationPanel>>,
    rendered_revision: u64,
    last_prune: Instant,
    shutdown: Option<Instant>,
    pub update_state: Option<String>,
    persistence_error: Option<String>,
    load_failed: bool,
    load_error: Option<String>,
    target_error: Option<(u64, String)>,
    // Capabilities for live requests only. Never written to notification history.
    approvals: HashMap<u64, ApprovalBinding>,
}

impl NotificationUi {
    pub(super) fn new(
        writable: bool,
        load_error: Option<String>,
        cx: &mut Context<ConduitApp>,
    ) -> Self {
        let path = Store::path().with_file_name("notifications.json");
        // UI fixtures never share notification history or acquire the production writer lock.
        #[cfg(test)]
        let path = {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            path.with_file_name(format!(
                "notifications-ui-{}.json",
                NEXT.fetch_add(1, Ordering::Relaxed)
            ))
        };
        let (center, history) = History::open(path, writable && !cfg!(test), unix_now());
        Self {
            center,
            history,
            pending: vec![],
            visible: HashMap::new(),
            system_visible: HashMap::new(),
            system_preference: None,
            system_available: false,
            system_checked_at: None,
            banners: BTreeMap::new(),
            overflow: 0,
            overflow_shown: 0,
            unread_only: false,
            scroll: ListState::new(0, ListAlignment::Top, px(160.)),
            rows: Vec::new(),
            list_unread_only: false,
            list_revision: None,
            #[cfg(all(test, feature = "ui-tests"))]
            row_renders: Default::default(),
            return_focus: None,
            focus: cx.focus_handle(),
            view: None,
            rendered_revision: 0,
            last_prune: Instant::now(),
            shutdown: None,
            update_state: None,
            persistence_error: None,
            load_failed: !writable,
            load_error,
            target_error: None,
            approvals: HashMap::new(),
        }
    }
    /// Keep item identities and the reading position while lazily measuring cards.
    fn sync_list(&mut self) {
        let revision = self.center.revision();
        if self.list_revision == Some(revision) && self.list_unread_only == self.unread_only {
            return;
        }
        let rows: Vec<_> = self
            .center
            .records()
            .iter()
            .filter(|record| !self.unread_only || record.read_at.is_none())
            .map(|record| record.id)
            .collect();
        if self.list_unread_only != self.unread_only {
            self.scroll.reset(rows.len());
            self.list_unread_only = self.unread_only;
        } else if self.rows != rows {
            let top = self.scroll.logical_scroll_top();
            let anchor = self.rows.get(top.item_ix);
            let prefix = self
                .rows
                .iter()
                .zip(&rows)
                .take_while(|(a, b)| a == b)
                .count();
            let suffix = self.rows[prefix..]
                .iter()
                .rev()
                .zip(rows[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            self.scroll.splice(
                prefix..self.rows.len() - suffix,
                rows.len() - prefix - suffix,
            );
            if top.item_ix == 0 && top.offset_in_item == px(0.) {
                // At the top, show new arrivals instead of following the old first row.
                self.scroll.scroll_to(ListOffset::default());
            } else if let Some(index) = anchor.and_then(|id| rows.iter().position(|row| row == id))
            {
                self.scroll.scroll_to(ListOffset {
                    item_ix: index,
                    offset_in_item: top.offset_in_item,
                });
            }
        }
        self.rows = rows;
        self.list_revision = Some(revision);
    }

    pub(super) fn finish(&mut self) -> bool {
        let started = *self.shutdown.get_or_insert_with(Instant::now);
        self.history.submit(&self.center, true);
        self.history.poll();
        !self.history.busy() || started.elapsed() >= Duration::from_millis(750)
    }
}

impl Drop for NotificationUi {
    fn drop(&mut self) {
        self.history.submit(&self.center, true);
    }
}

/// Cached between notification changes unless accessibility needs a fresh subtree.
pub(super) struct NotificationPanel {
    app: WeakEntity<ConduitApp>,
    _theme: Subscription,
}
impl Render for NotificationPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.app
            .update(cx, |app, cx| app.notification_list(cx))
            .unwrap_or_else(|_| div().into_any_element())
    }
}

struct UpdateToastContent {
    app: WeakEntity<ConduitApp>,
    id: u64,
    _subscription: Subscription,
}

impl Render for UpdateToastContent {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.app
            .update(cx, |app, cx| {
                let Some(record) = app.notifications.center.get(self.id) else {
                    return div().into_any_element();
                };
                v_flex()
                    .gap_2()
                    .child(div().text_sm().child(app.notification_message(record)))
                    .when(app.is_ready_update_notification(record), |content| {
                        content.child(app.update_notification_actions(self.id, "toast", cx))
                    })
                    .into_any_element()
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

fn level_icon(level: Level) -> FullIconName {
    match level {
        Level::Info => FullIconName::Info,
        Level::Success => FullIconName::CircleCheck,
        Level::Warning => FullIconName::TriangleAlert,
        Level::Error => FullIconName::CircleX,
    }
}
fn level_color(level: Level) -> u32 {
    match level {
        Level::Info => palette().muted,
        Level::Success => palette().diff_add_text,
        Level::Warning => palette().activity_running,
        Level::Error => palette().danger_text,
    }
}

impl ConduitApp {
    /// Unified entry point: records once, then schedules presentation on the UI thread.
    pub(super) fn notify_user(&mut self, request: Notice, cx: &mut Context<Self>) -> u64 {
        let published = self.notifications.center.publish(request, unix_now());
        if published.changed {
            if published.presentation == Presentation::Banner {
                if let Some(record) = self.notifications.center.get(published.id).cloned() {
                    self.notifications.banners.insert(published.id, record);
                    while self.notifications.banners.len() > crate::notifications::MAX_RECORDS {
                        self.notifications.banners.pop_first();
                    }
                }
            } else {
                self.notifications.banners.remove(&published.id);
            }
            if published.presentation == Presentation::Toast && !self.closing {
                self.notifications.pending.retain(|id| *id != published.id);
                self.notifications.pending.push(published.id);
                // The queue is bounded independently of history retention.
                if self.notifications.pending.len() > crate::notifications::MAX_RECORDS {
                    self.notifications.pending.remove(0);
                    self.notifications.overflow = self.notifications.overflow.saturating_add(1);
                }
            }
            self.refresh_notifications(cx);
        }
        published.id
    }
    pub(super) fn notify_feedback(
        &mut self,
        source: Source,
        level: Level,
        message: impl Into<String>,
        target: Option<Target>,
        cx: &mut Context<Self>,
    ) {
        let title = match level {
            Level::Warning => conduit::i18n::text_static("notifications.operation_unavailable"),
            Level::Error => conduit::i18n::text_static("notifications.operation_failed"),
            _ => source.label(),
        };
        let mut notice = Notice::new(source, level, title, message);
        if let Some(target) = target {
            notice = notice.target(target);
        }
        self.notify_user(notice, cx);
    }
    pub(super) fn notify_composer_warning(
        &mut self,
        message: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .send_target(true)
            .and_then(|id| self.session_notice_target(id))
            .or_else(|| {
                self.composer_target()
                    .map(|target| Target::Workspace(target.workspace))
            });
        self.notify_feedback(Source::Session, Level::Warning, message, target, cx);
    }
    pub(super) fn refresh_notifications(&mut self, cx: &mut Context<Self>) {
        self.expire_notification_approvals();
        self.notifications.sync_list();
        // Live approval/update controls can change height without a history revision.
        // Remeasure lazily: off-screen cards retain size hints, not element trees.
        let scroll = &self.notifications.scroll;
        scroll.remeasure_items(0..scroll.item_count());
        self.notifications.rendered_revision = self.notifications.center.revision();
        if let Some(view) = &self.notifications.view {
            view.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }
    pub(super) fn session_notice_target(&self, id: u64) -> Option<Target> {
        self.store.workspaces.iter().find_map(|workspace| {
            workspace
                .sessions
                .iter()
                .find(|session| session.id == id)
                .map(|session| Target::Session {
                    workspace: workspace.path.clone(),
                    session: id,
                    created_at: session.created_at,
                    native_id: session.native_id.clone(),
                })
        })
    }
    /// Opens a session only when its full identity still matches; shared by
    /// notifications and knowledge cards. Returns false for a missing session.
    pub(super) fn open_session_target(
        &mut self,
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Target::Session { session, .. } = *target else {
            return false;
        };
        let Some(index) = self.notification_session_index(target) else {
            return false;
        };
        window.close_all_dialogs(cx);
        if self.settings_ui.open {
            self.close_settings(window, cx);
        }
        if self.design_ui.mode == design_mode::WorkMode::Coding {
            self.switch(index, Some(session), window, cx);
            true
        } else {
            self.open_activity_session(session, window, cx)
        }
    }
    pub(super) fn notification_session_index(&self, target: &Target) -> Option<usize> {
        let Target::Session {
            workspace,
            session,
            created_at,
            native_id,
        } = target
        else {
            return None;
        };
        self.store.workspaces.iter().position(|candidate| {
            candidate.path == *workspace
                && candidate.sessions.iter().any(|candidate| {
                    candidate.id == *session
                        && candidate.created_at == *created_at
                        && native_id
                            .as_ref()
                            .is_none_or(|expected| candidate.native_id.as_ref() == Some(expected))
                })
        })
    }
    pub(super) fn session_is_visible(&self, id: u64) -> bool {
        if self.settings_ui.open {
            return false;
        }
        match self.design_ui.mode {
            design_mode::WorkMode::Home => return false,
            design_mode::WorkMode::Design => return self.design_chat_is_visible(id),
            design_mode::WorkMode::Coding => {}
        }
        (self.reference_chat() == Some(id) && self.reference_pane_visible())
            || (self.selected_session == Some(id)
                && !self.viewing_subagent()
                && self.active_file.is_none()
                && self.active_diff.is_none()
                && self.main_pane_visible()
                && !self.content_overlay_open()
                && !self.branch_navigation_open())
    }
    pub(super) fn session_is_notification_visible(&self, id: u64) -> bool {
        self.session_is_visible(id) && (!self.store.ui.system_notifications || self.window_active)
    }
    pub(super) fn resolve_notification(&mut self, key: &str, cx: &mut Context<Self>) {
        let before = self.notifications.center.revision();
        self.notifications.center.resolve(key, unix_now());
        let banners = self.notifications.banners.len();
        self.notifications
            .banners
            .retain(|_, record| record.key.as_deref() != Some(key));
        if before != self.notifications.center.revision()
            || banners != self.notifications.banners.len()
        {
            self.refresh_notifications(cx);
        }
    }
    pub(super) fn toggle_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugins.right_is(builtins::NOTIFICATIONS) {
            self.close_right_view(window, cx);
        } else {
            self.open_right_view(&ViewId::new(builtins::NOTIFICATIONS).unwrap(), window, cx);
        }
    }
    pub(super) fn activate_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.notifications.return_focus = window.focused(cx);
        self.notifications.focus.focus(window, cx);
        self.refresh_notifications(cx);
    }
    pub(super) fn deactivate_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.notifications.return_focus.take() {
            focus.focus(window, cx);
        }
    }
    pub(super) fn render_notification_view(
        &mut self,
        _: &ViewInstanceKey,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> RightView {
        let app = cx.weak_entity();
        let view = self
            .notifications
            .view
            .get_or_insert_with(|| {
                cx.new(|cx| NotificationPanel {
                    app,
                    _theme: cx.observe_global::<Theme>(|_, cx| cx.notify()),
                })
            })
            .clone();
        // Keep the panel registered as a live dependency when replaying cached frames.
        // Wheel events notify the panel directly, without rebuilding the surrounding app.
        let _ = view.read(cx);
        // gpui-pre 0.3.9 replays cached drawing and input handlers, but not the
        // accessibility subtree. Rebuild it while assistive technology is active
        // so history rows and their actions remain available on every frame.
        let view = if window.is_a11y_active() {
            view.into_any_element()
        } else {
            view.cached(StyleRefinement::default().size_full())
                .into_any_element()
        };
        let body = div()
            .id("notification-panel")
            .test_support()
            .debug_selector(|| "notification-panel".into())
            .flex_1()
            .min_h_0()
            .w_full()
            .child(view);
        let content = v_flex()
            .size_full()
            .track_focus(&self.notifications.focus)
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|app, _, window, cx| {
                    // A selection must receive Copy even if the composer held focus.
                    if TextSelection::has_selection(window, cx) {
                        app.notifications.focus.focus(window, cx);
                    }
                    if let Some(view) = &app.notifications.view {
                        view.update(cx, |_, cx| cx.notify());
                    }
                }),
            )
            .on_key_down(cx.listener(|app, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    app.close_right_view(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(body);
        RightBody::Content(content.into_any_element()).into()
    }
    fn notification_approval_stats(&self) -> Option<AnyElement> {
        let target = self
            .selected_session
            .and_then(|session| self.session_notice_target(session))?;
        let since = unix_now().saturating_sub(30 * 24 * 60 * 60);
        let rows: Vec<_> = [
            ApprovalCategory::Command,
            ApprovalCategory::NetworkAccess,
            ApprovalCategory::FileChange,
            ApprovalCategory::PermissionExpansion,
            ApprovalCategory::Tool,
        ]
        .into_iter()
        .filter_map(|category| {
            let stats = self
                .notifications
                .center
                .approval_stats(&target, category, since);
            let total = stats.total();
            (total > 0).then(|| {
                conduit::i18n::format(
                    "notifications.approvals.stats_rate",
                    &[
                        ("category", category.label().to_owned()),
                        ("allowed", stats.allowed.to_string()),
                        ("total", total.to_string()),
                        (
                            "rate",
                            (u64::from(stats.allowed) * 100 / u64::from(total)).to_string(),
                        ),
                    ],
                )
            })
        })
        .collect();
        if rows.is_empty() {
            return None;
        }
        let heading = conduit::i18n::text_static("notifications.approvals.stats_heading");
        Some(
            v_flex()
                .id("notification-approval-stats")
                .debug_selector(|| "notification-approval-stats".into())
                .role(Role::Group)
                .aria_label(heading)
                .w_full()
                .min_w_0()
                .px_3()
                .py_2()
                .gap_1()
                .border_t_1()
                .border_color(rgb(palette().border))
                .child(
                    div()
                        .text_size(ui_text_size(11.))
                        .font_medium()
                        .child(heading),
                )
                .children(rows.into_iter().map(|row| {
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(ui_text_size(11.))
                        .child(row)
                }))
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_size(ui_text_size(10.))
                        .text_color(rgb(palette().muted))
                        .child(conduit::i18n::text_static(
                            "notifications.approvals.stats_note",
                        )),
                )
                .into_any_element(),
        )
    }

    fn notification_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.notifications.sync_list();
        let unread_only = self.notifications.unread_only;
        let mut list = v_flex()
            .id("notification-list")
            .role(Role::List)
            .aria_label(if unread_only {
                conduit::i18n::text_static("notifications.unread_notifications")
            } else {
                conduit::i18n::text_static("notifications.notification_history")
            })
            .debug_selector(|| "notification-list".into())
            .flex_1()
            .min_h_0()
            .p_3()
            .overflow_hidden()
            .on_mouse_move(cx.listener(|app, event: &MouseMoveEvent, _, cx| {
                // Invalidate the cached panel so drag selection repaints its highlight.
                if event.pressed_button == Some(MouseButton::Left)
                    && let Some(view) = &app.notifications.view
                {
                    view.update(cx, |_, cx| cx.notify());
                }
            }));
        if self.notifications.rows.is_empty() {
            list = list.child(
                v_flex()
                    .py_8()
                    .gap_2()
                    .items_center()
                    .child(Icon::new(FullIconName::Bell).text_color(rgb(palette().faint)))
                    .child(
                        div()
                            .id("notifications-empty")
                            .role(Role::Label)
                            .aria_value(if unread_only {
                                conduit::i18n::text_static("notifications.no_unread_notifications")
                            } else {
                                conduit::i18n::text_static("notifications.no_notifications_yet")
                            })
                            .text_sm()
                            .text_color(rgb(palette().muted))
                            .child(if unread_only {
                                conduit::i18n::text_static("notifications.no_unread_notifications")
                            } else {
                                conduit::i18n::text_static("notifications.no_notifications_yet")
                            }),
                    ),
            );
        }
        if !self.notifications.rows.is_empty() {
            let app = cx.weak_entity();
            list = list.child(
                gpui_kit::list(self.notifications.scroll.clone(), move |index, _, cx| {
                    app.update(cx, |app, cx| {
                        let Some(record) = app
                            .notifications
                            .rows
                            .get(index)
                            .and_then(|id| app.notifications.center.get(*id))
                        else {
                            return div().into_any_element();
                        };
                        div()
                            .w_full()
                            .pb_1()
                            .child(app.notification_row(record, cx))
                            .into_any_element()
                    })
                    .unwrap_or_else(|_| div().into_any_element())
                })
                .size_full(),
            );
        }
        v_flex()
            .size_full()
            .min_h_0()
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_1()
                    .flex_wrap()
                    .child(
                        Button::new("notifications-all")
                            .debug_selector(|| "notifications-all".into())
                            .small()
                            .ghost()
                            .label(conduit::i18n::text_static("notifications.all"))
                            .selected(!unread_only)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.notifications.unread_only = false;
                                app.refresh_notifications(cx);
                            })),
                    )
                    .child(
                        Button::new("notifications-unread")
                            .debug_selector(|| "notifications-unread".into())
                            .small()
                            .ghost()
                            .label(conduit::i18n::text_static("notifications.unread"))
                            .selected(unread_only)
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.notifications.unread_only = true;
                                app.refresh_notifications(cx);
                            })),
                    )
                    .child(
                        Button::new("notifications-read-all")
                            .debug_selector(|| "notifications-read-all".into())
                            .small()
                            .ghost()
                            .label(conduit::i18n::text_static("notifications.mark_all_as_read"))
                            .disabled(self.notifications.center.unread() == 0)
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.notifications.center.mark_all_read(unix_now());
                                app.dismiss_read_toasts(window, cx);
                                app.refresh_notifications(cx);
                            })),
                    )
                    .child(
                        Button::new("notifications-clear-read")
                            .debug_selector(|| "notifications-clear-read".into())
                            .small()
                            .ghost()
                            .label(conduit::i18n::text_static("notifications.clear_read"))
                            .disabled(!self.notifications.center.has_clearable_read())
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.notifications.center.clear_read();
                                app.dismiss_read_toasts(window, cx);
                                app.refresh_notifications(cx);
                            })),
                    ),
            )
            .when_some(self.notification_approval_stats(), |body, stats| {
                body.child(stats)
            })
            .when_some(self.notifications.history.error.clone(), |body, error| {
                // The pinned Alert has no accessible-name builder. Name its
                // group so the persistent diagnostic can be read on Windows.
                body.child(
                    div()
                        .id("notification-history-diagnostic")
                        .role(Role::Group)
                        .aria_label(error.clone())
                        .child(Alert::warning("notification-history-error", error).small()),
                )
            })
            .child(list)
            .into_any_element()
    }
    fn notification_message(&self, record: &Record) -> String {
        if self.is_ready_update_notification(record) {
            self.update_status()
        } else {
            record.display_message()
        }
    }

    fn update_notification_actions(
        &self,
        id: u64,
        surface: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new(("notification-update-install", id))
                    .debug_selector(move || format!("update-{surface}-install-{id}"))
                    .label(conduit::i18n::text_static(
                        if self.updater.install_requested {
                            "update.install_scheduled"
                        } else {
                            "update.install_now"
                        },
                    ))
                    .tooltip(conduit::i18n::text_static("update.install_and_restart"))
                    .small()
                    .disabled(self.closing || !self.writable || self.updater.install_requested)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        cx.stop_propagation();
                        app.act_on_update_notification(id, true, window, cx);
                    })),
            )
            .child(
                Button::new(("notification-update-later", id))
                    .debug_selector(move || format!("update-{surface}-later-{id}"))
                    .label(conduit::i18n::text_static("update.later"))
                    .small()
                    .ghost()
                    .disabled(self.closing)
                    .on_click(cx.listener(move |_, _, window, cx| {
                        cx.stop_propagation();
                        // Closing a toast during its input handler must be deferred.
                        let app = cx.weak_entity();
                        window.defer(cx, move |window, cx| {
                            let _ = app.update(cx, |app, cx| {
                                app.act_on_update_notification(id, false, window, cx);
                            });
                        });
                    })),
            )
            .into_any_element()
    }

    pub(super) fn act_on_update_notification(
        &mut self,
        id: u64,
        install: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // History and delayed callbacks never authorize a different release.
        if self.closing
            || !self
                .notifications
                .center
                .get(id)
                .is_some_and(|record| self.is_ready_update_notification(record))
        {
            return;
        }
        if install {
            if !self.updater.install_requested {
                self.request_update_install(cx);
            }
        } else {
            self.snooze_update(cx);
            self.read_notification(id, window, cx);
        }
    }

    fn notification_row(&self, record: &Record, cx: &mut Context<Self>) -> AnyElement {
        use gpui_kit::base::TestSupportExt as _;
        #[cfg(all(test, feature = "ui-tests"))]
        self.notifications
            .row_renders
            .set(self.notifications.row_renders.get() + 1);
        let id = record.id;
        let unread = record.read_at.is_none();
        let approval = self.notification_approval_state(id);
        let group = SharedString::from(format!("notification-card-{id}"));
        let time = DateTime::from_timestamp(record.updated_at as i64, 0)
            .map(|time| time.with_timezone(&Local).format("%m-%d %H:%M").to_string())
            .unwrap_or_default();
        let full_time = DateTime::from_timestamp(record.updated_at as i64, 0)
            .map(|time| {
                time.with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M:%S %:z")
                    .to_string()
            })
            .unwrap_or_default();
        let location = match &record.target {
            Some(Target::Session { workspace, .. })
            | Some(Target::Workspace(workspace))
            | Some(Target::ArchivedSessions(workspace)) => {
                format!(" · {}", display_path(workspace))
            }
            _ => String::new(),
        };
        let lifecycle = if let Some(outcome) = record.approval_outcome {
            format!(" · {}", outcome.label())
        } else {
            match record.lifecycle {
                Lifecycle::Active => conduit::i18n::text_static("notifications.pending"),
                Lifecycle::Resolved => conduit::i18n::text_static("notifications.ended"),
                Lifecycle::Recorded => "",
            }
            .into()
        };
        let count = if record.occurrences > 1 {
            conduit::i18n::format(
                "notifications.times",
                &[("arg0", format!("{}", record.occurrences))],
            )
        } else {
            String::new()
        };
        v_flex()
            .id(("notification-record", id))
            .group(group.clone())
            .role(Role::ListItem)
            .aria_label(format!(
                "{} · {}",
                record.display_title(),
                if unread { conduit::i18n::text_static("notifications.unread") } else { conduit::i18n::text_static("notifications.read") }
            ))
            .debug_selector(move || format!("notification-record-{id}"))
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .p_2()
            .gap_1()
            .rounded_lg()
            .border_1()
            .border_color(rgb(palette().border))
            .bg(rgb(palette().surface))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        h_flex()
                            .debug_selector(move || format!("notification-icon-{id}"))
                            .size(px(16.))
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(level_icon(record.level))
                                    .small()
                                    .text_color(rgb(level_color(record.level))),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(move || format!("notification-title-{id}"))
                            .min_w_0()
                            .flex_1()
                            .text_sm()
                            .font_semibold()
                            .cursor_text()
                            .child(gpui_kit::base::SelectableText::new(
                                ("notification-title-text", id),
                                record.display_title(),
                            )),
                    )
                    .when(unread, |row| {
                        row.child(
                            div()
                                .flex_shrink_0()
                                .text_size(ui_text_size(11.))
                                .text_color(rgb(palette().text))
                                .child(conduit::i18n::text_static("notifications.unread")),
                        )
                    })
                    .when(!unread && record.lifecycle != Lifecycle::Active, |row| {
                        row.child(
                            Button::new(("notification-remove", id))
                                .debug_selector(move || format!("notification-remove-{id}"))
                                .self_start()
                                .small()
                                .compact()
                                .ghost()
                                .icon(FullIconName::X)
                                .opacity(0.)
                                .group_hover(group.clone(), |style| style.opacity(1.))
                                .focus_visible(|style| style.opacity(1.))
                                .tooltip(conduit::i18n::text_static("notifications.remove_notification"))
                                .accessibility_label(conduit::i18n::text_static("notifications.remove_notification"))
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    app.notifications.center.remove_read(id);
                                    app.dismiss_read_toasts(window, cx);
                                    app.refresh_notifications(cx);
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .id(("notification-message", id))
                    .debug_selector(move || format!("notification-message-{id}"))
                    .role(Role::Label)
                    .aria_value(self.notification_message(record))
                    .min_w_0()
                    .overflow_x_hidden()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(palette().text))
                    .cursor_text()
                    .child(gpui_kit::base::SelectableText::new(
                        ("notification-message-text", id),
                        self.notification_message(record),
                    )),
            )
            .when(self.is_ready_update_notification(record), |row| {
                row.child(self.update_notification_actions(id, "history", cx))
            })
            .child(
                div()
                    .id(("notification-source", id))
                    .role(Role::Label)
                    .aria_value(format!(
                        "{}{location}{lifecycle}{count}",
                        record.source.label()
                    ))
                    .text_size(ui_text_size(10.))
                    .text_color(rgb(palette().muted))
                    .child(format!(
                        "{}{location}{lifecycle}{count}",
                        record.source.label()
                    )),
            )
            .when(
                self.notifications
                    .target_error
                    .as_ref()
                    .is_some_and(|(target, _)| *target == id),
                |row| {
                    row.child(
                        div()
                            .id(("notification-target-error", id))
                            .role(Role::Label)
                            .aria_value(self.notifications.target_error.as_ref().unwrap().1.clone())
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(palette().muted))
                            .child(self.notifications.target_error.as_ref().unwrap().1.clone()),
                    )
                },
            )
            .child(
                h_flex()
                    .debug_selector(move || format!("notification-footer-{id}"))
                    .w_full()
                    .min_w_0()
                    .h(px(24.))
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id(("notification-time", id))
                            .test_support()
                            .debug_selector(move || format!("notification-time-{id}"))
                            .role(Role::Label)
                            .aria_value(full_time.clone())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(ui_text_size(10.))
                            .text_color(rgb(palette().muted))
                            .opacity(0.)
                            .group_hover(group, |style| style.opacity(1.))
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(full_time.clone())
                                    .build(window, cx)
                            })
                            .child(time),
                    )
                    .child(
                        h_flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_1()
                            .when_some(approval, |row, (allow_once, submitted)| {
                                row.child(
                                    Button::new(("notification-allow", id))
                                        .debug_selector(move || format!("notification-allow-{id}"))
                                        .small()
                                        .ghost()
                                        .label(if submitted {
                                            conduit::i18n::text_static("notifications.submitting")
                                        } else {
                                            conduit::i18n::text_static("notifications.allow_once")
                                        })
                                        .accessibility_label(if submitted {
                                            conduit::i18n::text_static("notifications.submitting_approval")
                                        } else {
                                            conduit::i18n::text_static("notifications.allow_this_request")
                                        })
                                        .tooltip(if allow_once {
                                            conduit::i18n::text_static("notifications.allow_this_request_only")
                                        } else {
                                            conduit::i18n::text_static("notifications.this_request_does_not_support_one_time")
                                        })
                                        .disabled(submitted || !allow_once)
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            app.decide_notification(id, true, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new(("notification-deny", id))
                                        .debug_selector(move || format!("notification-deny-{id}"))
                                        .small()
                                        .ghost()
                                        .label(conduit::i18n::text_static("notifications.deny"))
                                        .accessibility_label(conduit::i18n::text_static("notifications.deny_this_request"))
                                        .disabled(submitted)
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            app.decide_notification(id, false, window, cx);
                                        })),
                                )
                            })
                            .when(unread && approval.is_none(), |row| {
                                row.child(
                                    Button::new(("notification-read", id))
                                        .debug_selector(move || format!("notification-read-{id}"))
                                        .small()
                                        .ghost()
                                        .label(conduit::i18n::text_static("notifications.mark_as_read"))
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            app.read_notification(id, window, cx)
                                        })),
                                )
                            })
                            .when(record.target.is_some(), |row| {
                                row.child(
                                    Button::new(("notification-open", id))
                                        .debug_selector(move || format!("notification-open-{id}"))
                                        .small()
                                        .ghost()
                                        .label(conduit::i18n::text_static("notifications.view"))
                                        .on_click(cx.listener(move |app, _, window, cx| {
                                            app.open_notification(id, window, cx)
                                        })),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
    fn read_notification(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.notifications.center.mark_read(id, unix_now());
        self.dismiss_read_toasts(window, cx);
        self.refresh_notifications(cx);
    }
    pub(super) fn open_notification(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.closing {
            return;
        }
        let target = self
            .notifications
            .center
            .get(id)
            .and_then(|record| record.target.clone());
        self.read_notification(id, window, cx);
        self.notifications.target_error = None;
        let remote_target = matches!(&target, Some(Target::RemoteSession { .. }));
        let valid = match target {
            Some(target @ Target::RemoteSession { .. }) => {
                #[cfg(feature = "remote")]
                {
                    self.open_remote_notification(&target, window, cx)
                }
                #[cfg(not(feature = "remote"))]
                {
                    let _ = target;
                    false
                }
            }
            Some(target @ Target::Session { .. }) => self.open_session_target(&target, window, cx),
            Some(Target::ArchivedSessions(ref path) | Target::Workspace(ref path)) => {
                window.close_all_dialogs(cx);
                if self.settings_ui.open {
                    self.close_settings(window, cx);
                }
                if self.open_notification_workspace(path, window, cx) {
                    if matches!(target, Some(Target::ArchivedSessions(_))) {
                        self.show_archived = true;
                        self.collapsed_workspaces.remove(path);
                        self.refresh_sidebar();
                    } else {
                        self.show_git_navigation(cx);
                    }
                    true
                } else {
                    false
                }
            }
            Some(Target::Settings) => {
                while window.active_dialog_count(cx) > usize::from(self.settings_ui.open) {
                    window.close_dialog(cx);
                }
                self.open_settings(window, cx);
                true
            }
            Some(Target::Updates) => {
                while window.active_dialog_count(cx) > usize::from(self.settings_ui.open) {
                    window.close_dialog(cx);
                }
                self.open_about_dialog(window, cx);
                true
            }
            None => true,
        };
        if !valid {
            self.notifications.target_error = Some((
                id,
                conduit::i18n::text_static(if remote_target {
                    "remote_desktop.notice_unavailable"
                } else {
                    "notifications.target_no_longer_exists"
                })
                .into(),
            ));
            self.open_right_view(&ViewId::new(builtins::NOTIFICATIONS).unwrap(), window, cx);
        }
        self.refresh_notifications(cx);
    }
    fn dismiss_read_toasts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let remove_system: Vec<_> = self
            .notifications
            .system_visible
            .keys()
            .copied()
            .filter(|id| {
                self.notifications.center.get(*id).is_none_or(|record| {
                    record.read_at.is_some() || record.lifecycle == Lifecycle::Resolved
                })
            })
            .collect();
        for id in remove_system {
            self.notifications.system_visible.remove(&id);
            window.remove_notification1::<AppToast>(id, cx);
        }
        let remove: Vec<_> = self
            .notifications
            .visible
            .keys()
            .copied()
            .filter(|id| {
                self.notifications.center.get(*id).is_none_or(|record| {
                    record.read_at.is_some() || record.lifecycle == Lifecycle::Resolved
                })
            })
            .collect();
        for id in remove {
            self.notifications.visible.remove(&id);
            window.remove_notification1::<AppToast>(id, cx);
        }
        if self.notifications.center.unread() == 0 && self.notifications.overflow_shown > 0 {
            self.notifications.overflow = 0;
            self.notifications.overflow_shown = 0;
            window.remove_notification::<OverflowToast>(cx);
        }
    }
    pub(super) fn notification_banner(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = v_flex().w_full().flex_shrink_0();
        for record in self.notifications.banners.values().rev().take(3) {
            let id = record.id;
            let message = format!("{}：{}", record.display_title(), record.display_message());
            let alert = match record.level {
                Level::Info => Alert::info(("notification-banner", id), message),
                Level::Success => Alert::success(("notification-banner", id), message),
                Level::Warning => Alert::warning(("notification-banner", id), message),
                Level::Error => Alert::error(("notification-banner", id), message),
            }
            .banner()
            .small();
            let alert = if record.lifecycle != Lifecycle::Active {
                alert.on_close(cx.listener(move |app, _, _, cx| {
                    app.notifications.banners.remove(&id);
                    cx.notify();
                }))
            } else {
                alert
            };
            rows = rows.child(alert);
        }
        rows.into_any_element()
    }
    pub(super) fn poll_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expire_notification_approvals();
        let persistence_error = if self.notifications.load_failed {
            let mut error = conduit::i18n::text_static(
                "notifications.application_data_could_not_be_loaded_original",
            )
            .to_string();
            if let Some(detail) = &self.notifications.load_error {
                error.push('\n');
                error.push_str(detail);
            }
            Some(error)
        } else {
            self.persistence.error.clone()
        };
        if persistence_error != self.notifications.persistence_error {
            if let Some(error) = &persistence_error {
                self.notify_user(
                    Notice::new(
                        Source::Persistence,
                        Level::Error,
                        conduit::i18n::text_static("notifications.data_saving_unavailable"),
                        error.clone(),
                    )
                    .key(
                        "application-persistence",
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos()
                            .to_string(),
                    )
                    .active()
                    .presentation(Presentation::Banner),
                    cx,
                );
            } else {
                self.resolve_notification("application-persistence", cx);
            }
            self.notifications.persistence_error = persistence_error;
        }
        let stale: Vec<_> = self
            .notifications
            .center
            .records()
            .iter()
            .filter(|record| record.lifecycle == Lifecycle::Active)
            .filter_map(|record| match &record.target {
                Some(target @ Target::Session { .. })
                    if self.notification_session_index(target).is_none() =>
                {
                    record.key.clone()
                }
                _ => None,
            })
            .collect();
        for key in stale {
            self.resolve_notification(&key, cx);
        }
        let center = &self.notifications.center;
        self.notifications.banners.retain(|id, _| {
            center
                .get(*id)
                .is_none_or(|record| record.lifecycle != Lifecycle::Resolved)
        });
        if self.notifications.last_prune.elapsed() >= Duration::from_secs(60) {
            self.notifications.center.prune(unix_now());
            self.notifications.last_prune = Instant::now();
        }
        if self.notifications.history.poll()
            || self.notifications.rendered_revision != self.notifications.center.revision()
        {
            self.refresh_notifications(cx);
        }
        self.notifications
            .history
            .submit(&self.notifications.center, self.closing);
        self.dismiss_read_toasts(window, cx);
        if self.closing || self.startup.is_some() {
            return;
        }
        let system_preference = self.store.ui.system_notifications;
        let preference_changed = self.notifications.system_preference != Some(system_preference);
        self.notifications.system_preference = Some(system_preference);
        if preference_changed {
            cx.notify();
        }
        if !system_preference {
            self.notifications.system_available = false;
            self.notifications.system_checked_at = None;
        } else if preference_changed
            || self
                .notifications
                .system_checked_at
                .is_none_or(|checked| checked.elapsed() >= Duration::from_secs(30))
        {
            let available = system_notifications_available();
            self.notifications.system_checked_at = Some(Instant::now());
            if available != self.notifications.system_available {
                self.notifications.system_available = available;
                cx.notify();
            }
        }
        let use_system = notification_delivery_uses_system(
            system_preference,
            self.notifications.system_available,
        );
        if use_system {
            // Switching channels must not leave old in-app pop-ups on screen.
            let remove: Vec<_> = self.notifications.visible.keys().copied().collect();
            for id in remove {
                self.notifications.visible.remove(&id);
                window.remove_notification1::<AppToast>(id, cx);
            }
            window.remove_notification::<OverflowToast>(cx);
            self.notifications.overflow = 0;
            self.notifications.overflow_shown = 0;
        } else {
            // Revoke already-posted system toasts when the preference is turned off or
            // Windows no longer permits delivery. New reminders use the in-app fallback.
            let remove: Vec<_> = self.notifications.system_visible.keys().copied().collect();
            for id in remove {
                self.notifications.system_visible.remove(&id);
                window.remove_notification1::<AppToast>(id, cx);
            }
        }
        for id in std::mem::take(&mut self.notifications.pending) {
            let Some(record) = self.notifications.center.get(id).cloned() else {
                continue;
            };
            if record.read_at.is_some() || record.lifecycle == Lifecycle::Resolved {
                continue;
            }
            if !use_system
                && !self.notifications.visible.contains_key(&id)
                && self.notifications.visible.len() >= 2
            {
                // Keep result toasts queued until a visible slot is released.
                // Dropping them here makes completed background operations silent.
                self.notifications.pending.push(id);
                continue;
            }
            let revision = record.revision;
            if !use_system {
                self.notifications.visible.insert(id, revision);
            }
            let view = cx.weak_entity();
            let close_view = view.clone();
            let mut preview: String = record.display_message().chars().take(180).collect();
            if preview.len() < record.message.len() {
                preview.push('…');
            }
            let action_view = view.clone();
            let has_target = record.target.is_some();
            let ready_update = !use_system && self.is_ready_update_notification(&record);
            let note = Notification::new()
                .with_type(match record.level {
                    Level::Info => NotificationType::Info,
                    Level::Success => NotificationType::Success,
                    Level::Warning => NotificationType::Warning,
                    Level::Error => NotificationType::Error,
                })
                .when(!ready_update, |note| note.message(preview))
                .id1::<AppToast>(id)
                .title(record.display_title())
                .placement(Anchor::BottomRight)
                .delivery(NotificationDelivery::InApp)
                .on_click(move |_, window, cx| {
                    // The toast invokes this while its Notification entity is updating.
                    // Marking it read removes the toast, so wait until that update ends.
                    let view = view.clone();
                    window.defer(cx, move |window, cx| {
                        let _ = view.update(cx, |app, cx| app.open_notification(id, window, cx));
                    });
                })
                .on_close(move |_, cx| {
                    let _ = close_view.update(cx, |app, _| {
                        if app.notifications.visible.get(&id) == Some(&revision) {
                            app.notifications.visible.remove(&id);
                        }
                    });
                });
            let note = if ready_update {
                let app = cx.entity();
                let content = cx.new(|cx| UpdateToastContent {
                    app: app.downgrade(),
                    id,
                    _subscription: cx.observe(&app, |_, _, cx| cx.notify()),
                });
                note.content(move |_, _, _| content.clone().into_any_element())
                    .autohide(false)
            } else if has_target {
                note.action(move |_, _, _| {
                    let action_view = action_view.clone();
                    Button::new(("notification-action", id))
                        .small()
                        .label(conduit::i18n::text_static("notifications.view"))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            let action_view = action_view.clone();
                            window.defer(cx, move |window, cx| {
                                let _ = action_view
                                    .update(cx, |app, cx| app.open_notification(id, window, cx));
                            });
                        })
                })
                .autohide(true)
            } else {
                note
            };
            if use_system {
                window.push_notification(note.system(), cx);
                self.notifications.system_visible.insert(id, revision);
            } else {
                window.push_notification(note, cx);
            }
        }
        if use_system {
            // A system-only delivery should not create a second, in-app overflow toast.
            return;
        }
        if self.notifications.overflow > self.notifications.overflow_shown {
            self.notifications.overflow_shown = self.notifications.overflow;
            let count = self.notifications.center.unread();
            let view = cx.weak_entity();
            window.push_notification(
                Notification::info(conduit::i18n::format(
                    "notifications.unread_notifications_click_to_view",
                    &[("count", format!("{}", count))],
                ))
                .id::<OverflowToast>()
                .placement(Anchor::BottomRight)
                .delivery(NotificationDelivery::InApp)
                .on_click(move |_, window, cx| {
                    let _ = view.update(cx, |app, cx| {
                        if !(app.plugins.right_is(builtins::NOTIFICATIONS)) {
                            app.toggle_notifications(window, cx);
                        }
                    });
                }),
                cx,
            );
        }
    }
}

#[cfg(test)]
fn system_notifications_available() -> bool {
    // The UI test platform records system delivery without contacting Windows.
    true
}

#[cfg(all(not(test), target_os = "windows"))]
fn system_notifications_available() -> bool {
    crate::system_notifications::enabled()
}

#[cfg(all(not(test), not(target_os = "windows")))]
fn system_notifications_available() -> bool {
    false
}

fn notification_delivery_uses_system(preference: bool, available: bool) -> bool {
    preference && available
}

#[cfg(test)]
mod notification_delivery_tests {
    use super::notification_delivery_uses_system;

    #[test]
    fn disabled_or_unavailable_system_notifications_fall_back_to_in_app() {
        assert!(!notification_delivery_uses_system(false, true));
        assert!(!notification_delivery_uses_system(true, false));
        assert!(notification_delivery_uses_system(true, true));
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
