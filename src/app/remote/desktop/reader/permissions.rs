use super::*;
use crate::domain::PermissionLevel;
use crate::remote::client::permissions::Permissions;

pub(super) struct PermissionEdit {
    epoch: String,
    state: Permissions,
    selected: PermissionLevel,
}

impl RemoteReader {
    fn can_change_permission(&self) -> bool {
        self.writable()
            && self.session.as_ref().is_some_and(|session| {
                session["id"] == self.id
                    && session["state"] == "idle"
                    && session["queued"] == false
                    && session["archived"] == false
            })
            && self.permissions.as_ref().is_some_and(|state| {
                state.session_id == self.id
                    && state.can_change
                    && !state.confined
                    && self
                        .session
                        .as_ref()
                        .is_some_and(|session| session["engine"] == state.engine)
            })
    }

    fn permission_edit_current(&self) -> bool {
        self.permission_edit.as_ref().is_some_and(|edit| {
            self.epoch.as_deref() == Some(&edit.epoch)
                && self
                    .permissions
                    .as_ref()
                    .is_some_and(|state| state.same_selection(&edit.state))
        })
    }

    fn edit_permission(&mut self, cx: &mut Context<Self>) {
        if !self.can_change_permission() {
            return;
        }
        let Some(epoch) = self.epoch.clone() else {
            return;
        };
        let state = self.permissions.as_ref().unwrap().clone();
        self.model_edit = None;
        self.permission_edit = Some(PermissionEdit {
            epoch,
            selected: state.permission,
            state,
        });
        self.permission_edit_revision = self.permission_edit_revision.wrapping_add(1);
        cx.notify();
    }

    fn choose_permission(
        &mut self,
        revision: u64,
        permission: PermissionLevel,
        cx: &mut Context<Self>,
    ) {
        if revision != self.permission_edit_revision
            || !self.can_change_permission()
            || !self.permission_edit_current()
        {
            return;
        }
        let edit = self.permission_edit.as_mut().unwrap();
        if !edit.state.choices.contains(&permission) {
            return;
        }
        edit.selected = permission;
        self.permission_edit_revision = self.permission_edit_revision.wrapping_add(1);
        cx.notify();
    }

    fn save_permission(&mut self, revision: u64, cx: &mut Context<Self>) {
        if revision != self.permission_edit_revision
            || !self.can_change_permission()
            || !self.permission_edit_current()
        {
            return;
        }
        let edit = self.permission_edit.as_ref().unwrap();
        if edit.selected == edit.state.permission {
            return;
        }
        match Command::permission(&self.system, &edit.state, edit.selected) {
            Ok(command) => self.start_command(command, cx),
            Err(error) => self.notice = Some(error.to_string()),
        }
        cx.notify();
    }

    pub(super) fn permission_trigger(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.permissions.as_ref()?;
        let warning = state.permission == PermissionLevel::FullAccess;
        let label = state.permission.label();
        Some(
            Button::new("remote-permission-edit")
                .debug_selector(|| "remote-permission-edit".into())
                .small()
                .ghost()
                .h(px(28.))
                .min_w_0()
                .max_w(ui_text_size(150.))
                .accessibility_label(format!("{} · {label}", text("execution_permission")))
                .tooltip(text(if state.confined {
                    "permission_confined"
                } else {
                    "permission_change"
                }))
                .selected(self.permission_edit.is_some())
                .disabled(!self.can_change_permission())
                .on_click(cx.listener(|reader, _, _, cx| {
                    cx.stop_propagation();
                    if reader.permission_edit_current() {
                        reader.permission_edit = None;
                        cx.notify();
                    } else {
                        reader.edit_permission(cx);
                    }
                }))
                .child(self.permission_glyph.render(
                    "remote-permission-glyph",
                    warning,
                    14.,
                    cx,
                    |warning, scale, offset, opacity| {
                        div()
                            .absolute()
                            .size_full()
                            .left_0()
                            .top(px(offset))
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(opacity)
                            .child(
                                Icon::new(if warning {
                                    FullIconName::TriangleAlert
                                } else {
                                    FullIconName::Shield
                                })
                                .size(px(14. * scale))
                                .text_color(rgb(if warning {
                                    palette().warning_text
                                } else {
                                    palette().faint
                                })),
                            )
                            .into_any_element()
                    },
                ))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(if warning {
                            palette().warning_text
                        } else {
                            palette().muted
                        }))
                        .child(label),
                )
                .child(
                    Icon::new(IconName::ChevronDown)
                        .small()
                        .text_color(rgb(palette().faint)),
                )
                .into_any_element(),
        )
    }

    pub(super) fn permission_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.permission_edit.as_ref()?;
        let mut body = v_flex().gap_2().flex_shrink_0().min_w_0();
        let revision = self.permission_edit_revision;
        let current = self.permission_edit_current();
        let disabled = !self.can_change_permission() || !current;
        body = body.child(div().text_xs().child(text(if current {
            "permission_help"
        } else {
            "permission_changed"
        })));
        let mut choices = h_flex().gap_1().flex_wrap();
        for level in &edit.state.choices {
            let level = *level;
            let id = format!(
                "remote-permission-{}",
                serde_json::to_value(level).unwrap().as_str().unwrap()
            );
            choices = choices.child(
                Button::new(SharedString::from(id.clone()))
                    .debug_selector(move || id.clone())
                    .small()
                    .ghost()
                    .label(level.label())
                    .selected(edit.selected == level)
                    .disabled(disabled)
                    .on_click(cx.listener(move |reader, _, _, cx| {
                        reader.choose_permission(revision, level, cx)
                    })),
            );
        }
        body = body.child(choices).child(
            div()
                .text_xs()
                .whitespace_normal()
                .text_color(rgb(if edit.selected == PermissionLevel::FullAccess {
                    palette().danger_text
                } else {
                    palette().muted
                }))
                .child(
                    edit.selected
                        .description_for(edit.state.provider().unwrap()),
                ),
        );
        Some(
            body.child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("remote-permission-save")
                            .debug_selector(|| "remote-permission-save".into())
                            .small()
                            .label(text("model_save"))
                            .disabled(disabled || edit.selected == edit.state.permission)
                            .on_click(cx.listener(move |reader, _, _, cx| {
                                reader.save_permission(revision, cx)
                            })),
                    )
                    .child(
                        Button::new("remote-permission-cancel")
                            .small()
                            .ghost()
                            .label(text("model_cancel"))
                            .disabled(self.pending.is_some())
                            .on_click(cx.listener(move |reader, _, _, cx| {
                                if reader.pending.is_none()
                                    && reader.permission_edit_revision == revision
                                {
                                    reader.permission_edit = None;
                                    cx.notify();
                                }
                            })),
                    ),
            )
            .into_any_element(),
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
