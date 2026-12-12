//! Session metadata uses its own version; chat drafts and approval forms stay separate.
use super::*;
use crate::remote::client::commands::SessionEdit;

pub(super) struct TitleEdit {
    input: Entity<InputState>,
    epoch: String,
    version: String,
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

    fn edit_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_manage() {
            return;
        }
        let Some((epoch, version)) = self.metadata_identity() else {
            return;
        };
        let title = self.metadata.as_ref().unwrap()["title"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(text("session_title")));
        input.update(cx, |input, cx| input.set_value(title, window, cx));
        self.title_edit = Some(TitleEdit {
            input,
            epoch,
            version,
        });
        cx.notify();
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

    pub(super) fn render_management(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(identity) = self.metadata_identity() else {
            return div().into_any_element();
        };
        let metadata = self.metadata.as_ref().unwrap();
        let disabled = !self.can_manage();
        let pinned = metadata["pinned"] == true;
        let archived = metadata["archived"] == true;
        let pin_identity = identity.clone();
        let archive_identity = identity;
        let mut body = v_flex().gap_2().flex_shrink_0().child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(
                    Button::new("remote-session-rename")
                        .debug_selector(|| "remote-session-rename".into())
                        .small()
                        .ghost()
                        .label(text("rename"))
                        .disabled(disabled)
                        .on_click(
                            cx.listener(|reader, _, window, cx| reader.edit_title(window, cx)),
                        ),
                )
                .child(
                    Button::new("remote-session-pin")
                        .small()
                        .ghost()
                        .label(text(if pinned { "unpin" } else { "pin" }))
                        .disabled(disabled)
                        .on_click(cx.listener(move |reader, _, _, cx| {
                            reader.change_metadata(&pin_identity, SessionEdit::Pin(!pinned), cx)
                        })),
                )
                .child(
                    Button::new("remote-session-archive")
                        .small()
                        .ghost()
                        .label(text(if archived { "restore" } else { "archive" }))
                        .disabled(disabled)
                        .on_click(cx.listener(move |reader, _, _, cx| {
                            reader.change_metadata(
                                &archive_identity,
                                SessionEdit::Archive(!archived),
                                cx,
                            )
                        })),
                ),
        );
        if let Some(edit) = &self.title_edit {
            let expected = (edit.epoch.clone(), edit.version.clone());
            let changed = self.metadata_identity().as_ref() != Some(&expected);
            let input = edit.input.clone();
            body = body
                .child(Input::new(&edit.input).disabled(self.pending.is_some()))
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("remote-title-save")
                                .debug_selector(|| "remote-title-save".into())
                                .small()
                                .label(text("save_title"))
                                .disabled(disabled || changed)
                                .on_click(cx.listener(move |reader, _, _, cx| {
                                    let title = input.read(cx).value().to_string();
                                    reader.change_metadata(
                                        &expected,
                                        SessionEdit::Rename(title),
                                        cx,
                                    );
                                })),
                        )
                        .child(
                            Button::new("remote-title-cancel")
                                .small()
                                .ghost()
                                .label(text("cancel_edit"))
                                .disabled(self.pending.is_some())
                                .on_click(cx.listener(|reader, _, _, cx| {
                                    reader.title_edit = None;
                                    cx.notify();
                                })),
                        ),
                );
            if changed {
                body = body.child(div().text_xs().child(text("metadata_changed")));
            }
        }
        body.into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests;
