//! Session metadata uses its own version; chat drafts and approval forms stay separate.
use super::*;
use crate::remote::client::commands::SessionEdit;
use gpui_kit::component::menu::PopupMenu;

/// The list version is a chat revision, not the metadata ETag. Bind the menu
/// to what was displayed, then fetch the ETag before submitting any change.
#[derive(Clone, PartialEq, Eq)]
struct MenuTarget {
    id: RemoteSessionId,
    epoch: String,
    created_at: u64,
    title: String,
    pinned: bool,
    version: Option<String>,
}

impl MenuTarget {
    fn current(app: &ConduitApp, id: &RemoteSessionId, cx: &App) -> Option<Self> {
        Self::from_row(
            app,
            id,
            app.remote
                .desktop
                .readers
                .get(id)
                .map(|reader| reader.read(cx)),
        )
    }

    fn from_row(
        app: &ConduitApp,
        id: &RemoteSessionId,
        reader: Option<&RemoteReader>,
    ) -> Option<Self> {
        let host = app.remote.hosts.hosts.get(&id.host)?;
        let system = host.snapshot.system.as_ref()?;
        if app.closing
            || host.status != HostStatus::Ready
            || system["writable"] != true
            || system["device_permissions"]["control"] == false
            || system["session_management"]["version"] != 1
        {
            return None;
        }
        let entry = host
            .snapshot
            .sessions
            .values()
            .flatten()
            .find(|s| s["id"] == id.session && s["archived"] == false)?;
        let mut target = Self {
            id: id.clone(),
            epoch: host.epoch.clone()?,
            created_at: entry["created_at"].as_u64()?,
            title: entry["title"].as_str()?.to_owned(),
            pinned: entry["pinned"].as_bool()?,
            version: None,
        };
        if let Some(reader) = reader {
            if !reader.can_prepare_metadata()
                || reader.saved.profile != host.profile
                || reader.id != id.session
            {
                return None;
            }
            if reader.open
                && let Some(metadata) = &reader.metadata
            {
                if !target.matches(&reader.system, reader.session.as_ref()?, metadata) {
                    return None;
                }
                target.version = Some(metadata["version"].as_str()?.to_owned());
            }
        }
        Some(target)
    }

    fn matches(&self, system: &Value, session: &Value, metadata: &Value) -> bool {
        system["host_epoch"] == self.epoch
            && system["writable"] == true
            && system["device_permissions"]["control"] != false
            && session["id"] == self.id.session
            && session["created_at"] == self.created_at
            && metadata["session_id"] == self.id.session
            && metadata["title"] == self.title
            && metadata["pinned"] == self.pinned
            && metadata["archived"] == false
            && self
                .version
                .as_ref()
                .is_none_or(|v| metadata["version"] == *v)
    }
}

struct MenuSnapshot {
    started: Instant,
    system: Value,
    session: Value,
    metadata: Value,
}

impl ConduitApp {
    pub(in crate::app) fn remote_session_menu(
        &self,
        menu: PopupMenu,
        app: Entity<Self>,
        host: &str,
        session: &str,
        cx: &App,
    ) -> PopupMenu {
        let id = RemoteSessionId {
            host: HostId(host.into()),
            session: session.into(),
        };
        let target = MenuTarget::current(self, &id, cx);
        let enabled = target.is_some();
        let pinned = self
            .remote_session_summary(host, session)
            .is_some_and(|s| s.pinned);
        let item = |label, icon: Icon, edit: Option<SessionEdit>| {
            let app = app.clone();
            let target = target.clone();
            PopupMenuItem::new(conduit::i18n::text_static(label))
                .icon(icon)
                .disabled(!enabled)
                .on_click(move |_, window, cx| {
                    let Some(target) = target.clone() else { return };
                    app.update(cx, |app, cx| {
                        if MenuTarget::current(app, &target.id, cx).as_ref() != Some(&target) {
                            app.notify_feedback(
                                NoticeSource::Remote,
                                NoticeLevel::Warning,
                                text("stale"),
                                None,
                                cx,
                            );
                            return;
                        }
                        if let Some(reader) = app.remote_reader(&target.id, window, cx) {
                            reader.update(cx, |reader, cx| match edit.clone() {
                                Some(edit) => reader.prepare_metadata(target, edit, cx),
                                None => reader.edit_title(target, window, cx),
                            });
                        }
                    });
                })
        };
        menu.min_w(px(150.))
            .item(item(
                if pinned {
                    "sidebar.unpin"
                } else {
                    "sidebar.pin_session"
                },
                Icon::new(if pinned {
                    FullIconName::PinOff
                } else {
                    FullIconName::Pin
                }),
                Some(SessionEdit::Pin(!pinned)),
            ))
            .item(item("sidebar.rename", Icon::new(IconName::Replace), None))
            .item(item(
                "sidebar.archive",
                Icon::new(IconName::Inbox),
                Some(SessionEdit::Archive(true)),
            ))
    }
}

pub(super) struct TitleEdit {
    input: Entity<InputState>,
    target: MenuTarget,
}

impl RemoteReader {
    fn metadata_identity(&self) -> Option<(String, String)> {
        Some((
            self.epoch.clone()?,
            self.metadata.as_ref()?["version"].as_str()?.into(),
        ))
    }

    fn can_manage(&self) -> bool {
        self.writable()
            && self
                .metadata
                .as_ref()
                .is_some_and(|value| value["session_id"] == self.id)
    }

    fn can_prepare_metadata(&self) -> bool {
        !self.detached
            && !self.preparing_metadata
            && self.pending.is_none()
            && (!self.open
                || self.system["device_permissions"]["control"] != false
                    && self.system["writable"] != false)
    }

    fn edit_title(&mut self, target: MenuTarget, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_prepare_metadata() {
            return;
        }
        let input = self
            .title_edit
            .as_ref()
            .filter(|edit| edit.target == target)
            .map(|edit| edit.input.clone())
            .unwrap_or_else(|| {
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(text("session_title"))
                        .default_value(target.title.clone())
                })
            });
        input.read(cx).focus_handle(cx).focus(window, cx);
        self.title_edit = Some(TitleEdit {
            input: input.clone(),
            target,
        });
        let view = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let input = input.clone();
            dialog
                .w(px(420.))
                .title(conduit::i18n::text_static("sessions.rename_session"))
                .content(move |content, _, _| {
                    let cancel = view.clone();
                    let save = view.clone();
                    content.child(
                        v_flex().gap_3().child(Input::new(&input).h(px(32.))).child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .child(
                                    Button::new("remote-title-cancel")
                                        .ghost()
                                        .small()
                                        .label(text("cancel_edit"))
                                        .on_click(move |_, window, cx| {
                                            cancel.update(cx, |reader, _| reader.title_edit = None);
                                            window.close_dialog(cx);
                                        }),
                                )
                                .child(
                                    Button::new("remote-title-save")
                                        .debug_selector(|| "remote-title-save".into())
                                        .small()
                                        .primary()
                                        .label(text("save_title"))
                                        .on_click(move |_, window, cx| {
                                            save.update(cx, |reader, cx| {
                                                if let Some(edit) = &reader.title_edit {
                                                    let title =
                                                        edit.input.read(cx).value().to_string();
                                                    reader.prepare_metadata(
                                                        edit.target.clone(),
                                                        SessionEdit::Rename(title),
                                                        cx,
                                                    );
                                                }
                                            });
                                            window.close_dialog(cx);
                                        }),
                                ),
                        ),
                    )
                })
        });
    }

    fn change_metadata(
        &mut self,
        expected: &(String, String),
        edit: SessionEdit,
        cx: &mut Context<Self>,
    ) {
        if !self.can_manage() || self.metadata_identity().as_ref() != Some(expected) {
            return;
        }
        match Command::metadata(&self.system, self.metadata.as_ref().unwrap(), edit) {
            Ok(command) => self.start_command(command, cx),
            Err(_) => self.notice = Some(text("title_invalid")),
        }
        cx.notify();
    }

    fn prepare_metadata(&mut self, target: MenuTarget, edit: SessionEdit, cx: &mut Context<Self>) {
        if !self.can_prepare_metadata()
            || self.saved.profile.id != target.id.host
            || self.id != target.id.session
        {
            self.metadata_feedback(Some(text("stale")), cx);
            return;
        }
        self.preparing_metadata = true;
        self.notice = None;
        let saved = self.saved.clone();
        let id = self.id.clone();
        let started = Instant::now();
        self._command = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let client = saved.client().map_err(|e| e.to_string())?;
                    let token = saved.token()?;
                    let session = client.session(&id, &token).map_err(|e| e.to_string())?;
                    let metadata = client.metadata(&id, &token).map_err(|e| e.to_string())?;
                    let system = client
                        .get_json("/system", &token)
                        .map_err(|e| e.to_string())?;
                    Ok(MenuSnapshot {
                        started,
                        system,
                        session,
                        metadata,
                    })
                })
                .await;
            let _ = this.update(cx, |reader, cx| {
                reader.preparing_metadata = false;
                if reader.detached {
                    return;
                }
                let result =
                    result.and_then(|snapshot| reader.menu_command(&target, edit, &snapshot, cx));
                match result {
                    Ok(command) => reader.start_command(command, cx),
                    Err(error) => reader.metadata_feedback(Some(error), cx),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn menu_command(
        &self,
        target: &MenuTarget,
        edit: SessionEdit,
        snapshot: &MenuSnapshot,
        cx: &App,
    ) -> Result<Command, String> {
        let app = self
            .app
            .as_ref()
            .and_then(|app| app.upgrade())
            .ok_or_else(|| text("disconnected"))?;
        if !self.can_prepare_metadata()
            || snapshot.started.elapsed() >= Duration::from_secs(10)
            || MenuTarget::from_row(app.read(cx), &target.id, Some(self)).is_none_or(|mut row| {
                // Changing the visible tab may add or remove a reader snapshot.
                // The original menu ETag, if available, is checked against the host below.
                row.version = target.version.clone();
                row != *target
            })
            || !target.matches(&snapshot.system, &snapshot.session, &snapshot.metadata)
        {
            return Err(text(if matches!(edit, SessionEdit::Rename(_)) {
                "metadata_changed"
            } else {
                "stale"
            }));
        }
        Command::metadata(&snapshot.system, &snapshot.metadata, edit)
            .map_err(|_| text("title_invalid"))
    }

    pub(super) fn metadata_feedback(&self, error: Option<String>, cx: &mut Context<Self>) {
        let Some(app) = self.app.clone() else { return };
        let profile = self.saved.profile.clone();
        let title = self.title().unwrap_or_else(|| self.id.clone());
        cx.defer(move |cx| {
            let _ = app.update(cx, |app, cx| {
                app.refresh_remote_host(&profile.id.0, cx);
                if let Some(error) = error {
                    app.notify_feedback(
                        NoticeSource::Remote,
                        NoticeLevel::Warning,
                        format!("{} · {title} · {error}", profile.name),
                        None,
                        cx,
                    );
                }
            });
        });
    }

    // Archived sessions are opened from the workspace manager, not the sidebar.
    pub(super) fn restore_archived(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.metadata.as_ref()?["archived"] != true {
            return None;
        }
        let identity = self.metadata_identity()?;
        Some(
            h_flex()
                .items_center()
                .gap_2()
                .child(div().text_xs().child(text("archived_sessions")))
                .child(
                    Button::new("remote-session-restore")
                        .debug_selector(|| "remote-session-restore".into())
                        .small()
                        .ghost()
                        .label(text("restore"))
                        .disabled(!self.can_manage())
                        .on_click(cx.listener(move |reader, _, _, cx| {
                            reader.change_metadata(&identity, SessionEdit::Archive(false), cx)
                        })),
                )
                .into_any_element(),
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
