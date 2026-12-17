//! Model edits are bound to the host epoch and the catalog shown when opened.
use super::*;
use crate::providers::{ModelChannel, ReasoningEffort};
use crate::remote::client::models::Catalog;

pub(super) struct ModelEdit {
    epoch: String,
    catalog: Catalog,
    channel: ModelChannel,
    model: Option<String>,
    effort: Option<ReasoningEffort>,
    search: Entity<InputState>,
    _subscription: Subscription,
}

impl RemoteReader {
    fn can_change_model(&self) -> bool {
        self.writable()
            && self.session.as_ref().is_some_and(|session| {
                session["id"] == self.id && session["state"] == "idle" && session["queued"] == false
            })
            && self.models.as_ref().is_some_and(|catalog| {
                catalog.session_id == self.id
                    && catalog.can_change
                    && self
                        .session
                        .as_ref()
                        .is_some_and(|session| session["engine"] == catalog.engine)
            })
    }

    fn edit_model(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_change_model() {
            return;
        }
        let Some(epoch) = self.epoch.clone() else {
            return;
        };
        let catalog = self.models.as_ref().unwrap().clone();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(text("model_search")));
        let subscription = cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify());
        self.permission_edit = None;
        self.model_edit_revision = self.model_edit_revision.wrapping_add(1);
        self.model_edit = Some(ModelEdit {
            epoch,
            channel: catalog.channel.clone(),
            model: catalog.model.clone(),
            effort: catalog.reasoning_effort,
            catalog,
            search,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn model_edit_current(&self) -> bool {
        self.model_edit.as_ref().is_some_and(|edit| {
            self.epoch.as_deref() == Some(&edit.epoch)
                && self
                    .models
                    .as_ref()
                    .is_some_and(|catalog| catalog.same_choices(&edit.catalog))
        })
    }

    fn choose_model(
        &mut self,
        revision: u64,
        channel: ModelChannel,
        model: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if revision != self.model_edit_revision
            || !self.can_change_model()
            || !self.model_edit_current()
        {
            return;
        }
        let edit = self.model_edit.as_mut().unwrap();
        if !edit.catalog.contains(&channel, model.as_deref()) {
            return;
        }
        edit.channel = channel;
        edit.model = model;
        edit.effort = edit
            .catalog
            .reasoning_for(&edit.channel, edit.model.as_deref())
            .map(|capabilities| capabilities.constrain(edit.effort.unwrap_or_default()));
        self.model_edit_revision = self.model_edit_revision.wrapping_add(1);
        cx.notify();
    }

    fn choose_reasoning(&mut self, revision: u64, effort: ReasoningEffort, cx: &mut Context<Self>) {
        if revision != self.model_edit_revision
            || !self.can_change_model()
            || !self.model_edit_current()
        {
            return;
        }
        let edit = self.model_edit.as_mut().unwrap();
        if edit
            .catalog
            .reasoning_for(&edit.channel, edit.model.as_deref())
            .is_none_or(|capabilities| capabilities.constrain(effort) != effort)
        {
            return;
        }
        edit.effort = Some(effort);
        self.model_edit_revision = self.model_edit_revision.wrapping_add(1);
        cx.notify();
    }

    fn save_model(&mut self, revision: u64, cx: &mut Context<Self>) {
        if revision != self.model_edit_revision
            || !self.can_change_model()
            || !self.model_edit_current()
        {
            return;
        }
        let edit = self.model_edit.as_ref().unwrap();
        if edit.channel == edit.catalog.channel
            && edit.model == edit.catalog.model
            && edit.effort == edit.catalog.reasoning_effort
        {
            return;
        }
        match Command::model(
            &self.system,
            self.models.as_ref().unwrap(),
            &edit.channel,
            edit.model.as_deref(),
            edit.effort,
        ) {
            Ok(command) => self.start_command(command, cx),
            Err(error) => self.notice = Some(error.to_string()),
        }
        cx.notify();
    }

    pub(super) fn model_trigger(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let catalog = self.models.as_ref()?;
        let current_channel = catalog
            .channels
            .iter()
            .find(|channel| channel.id == catalog.channel)
            .unwrap();
        let current_model = current_channel
            .models
            .iter()
            .find(|model| Some(&model.id) == catalog.model.as_ref())
            .map(|model| model.name.clone())
            .unwrap_or_else(|| text("model_default"));
        let mut current_label = format!("{} · {}", current_channel.name, current_model);
        if let Some(effort) = catalog
            .reasoning_effort
            .filter(|e| *e != ReasoningEffort::Default)
        {
            current_label.push_str(&format!(" · {}", effort.label()));
        }
        let provider = Provider::ALL
            .into_iter()
            .find(|p| engine_id(*p) == catalog.engine);
        let view = cx.entity();
        let trigger = Button::new("remote-model-edit")
            .debug_selector(|| "remote-model-edit".into())
            .small()
            .ghost()
            .h(px(26.))
            .px_2()
            .rounded(px(7.))
            .min_w_0()
            .max_w_full()
            .accessibility_label(format!("{} · {current_label}", text("model_change")))
            .tooltip(if catalog.can_change {
                current_label.clone()
            } else {
                text("model_busy")
            })
            .selected(self.model_edit.is_some())
            .disabled(!self.can_change_model())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(crate::app::model_picker::composer_model_label(
                provider,
                current_label,
            ));
        Some(
            Popover::new("remote-model-popover")
                .trigger_style(StyleRefinement::default().min_w_0().max_w_full())
                .anchor(Anchor::BottomRight)
                .offset(px(8.))
                .open(self.model_edit.is_some())
                .on_open_change(cx.listener(|reader, open: &bool, window, cx| {
                    if *open {
                        reader.edit_model(window, cx);
                    } else if reader.pending.is_none() {
                        reader.model_edit = None;
                        cx.notify();
                    }
                }))
                .trigger(trigger)
                .content(move |_, window, cx| {
                    let editor = view.update(cx, |reader, cx| reader.model_editor(cx));
                    Self::settings_popup(editor, window)
                })
                .into_any_element(),
        )
    }

    pub(super) fn model_editor(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let edit = self.model_edit.as_ref()?;
        let mut body = v_flex().gap_2().flex_shrink_0().min_w_0();
        let changed = !self.model_edit_current();
        let revision = self.model_edit_revision;
        let disabled = changed || !self.can_change_model();
        let mut editor = v_flex()
            .id("remote-model-editor")
            .max_h(px(220.))
            .overflow_y_scroll()
            .gap_2();
        if changed {
            editor = editor.child(
                div()
                    .flex_shrink_0()
                    .text_xs()
                    .child(text("models_changed")),
            );
        }
        let mut channels = h_flex()
            .gap_1()
            .flex_wrap()
            .flex_shrink_0()
            .id("remote-model-channels")
            .max_h(px(72.))
            .overflow_y_scroll();
        for (index, channel) in edit.catalog.channels.iter().enumerate() {
            let id = channel.id.clone();
            let selected = id == edit.channel;
            channels = channels.child(
                Button::new(SharedString::from(format!("remote-model-channel-{index}")))
                    .small()
                    .ghost()
                    .label(channel.name.clone())
                    .selected(selected)
                    .disabled(disabled)
                    .on_click(cx.listener(move |reader, _, _, cx| {
                        if !selected {
                            reader.choose_model(revision, id.clone(), None, cx);
                        }
                    })),
            );
        }
        editor = editor.child(channels).child(
            div()
                .flex_shrink_0()
                .child(Input::new(&edit.search).disabled(disabled)),
        );
        let query = edit.search.read(cx).value().trim().to_lowercase();
        let mut choices = v_flex()
            .id("remote-model-choices")
            .flex_shrink_0()
            .max_h(px(144.))
            .overflow_y_scroll()
            .gap_1();
        let id = edit.channel.clone();
        choices = choices.child(
            Button::new("remote-model-default")
                .small()
                .ghost()
                .label(text("model_default"))
                .selected(edit.model.is_none())
                .disabled(disabled)
                .on_click(cx.listener(move |reader, _, _, cx| {
                    reader.choose_model(revision, id.clone(), None, cx)
                })),
        );
        let channel = edit
            .catalog
            .channels
            .iter()
            .find(|channel| channel.id == edit.channel)
            .unwrap();
        let matching = channel
            .models
            .iter()
            .enumerate()
            .filter(|(_, model)| {
                model.id.to_lowercase().contains(&query)
                    || model.name.to_lowercase().contains(&query)
            })
            .collect::<Vec<_>>();
        for (index, model) in matching.iter().take(100) {
            let channel = channel.id.clone();
            let id = model.id.clone();
            choices = choices.child(
                Button::new(SharedString::from(format!("remote-model-option-{index}")))
                    .debug_selector({
                        let index = *index;
                        move || format!("remote-model-option-{index}")
                    })
                    .small()
                    .ghost()
                    .label(if model.name == model.id {
                        model.name.clone()
                    } else {
                        format!("{} · {}", model.name, model.id)
                    })
                    .selected(edit.model.as_ref() == Some(&model.id))
                    .disabled(disabled)
                    .on_click(cx.listener(move |reader, _, _, cx| {
                        reader.choose_model(revision, channel.clone(), Some(id.clone()), cx)
                    })),
            );
        }
        if matching.len() > 100 {
            choices = choices.child(div().text_xs().child(text("model_search_more")));
        }
        if matching.is_empty() {
            choices = choices.child(div().text_xs().child(text("model_no_matches")));
        }
        let selection = channel
            .models
            .iter()
            .find(|model| Some(&model.id) == edit.model.as_ref())
            .map(|model| model.name.clone())
            .unwrap_or_else(|| text("model_default"));
        body = body.child(editor.child(choices));
        if let Some(capabilities) = edit
            .catalog
            .reasoning_for(&edit.channel, edit.model.as_deref())
        {
            let mut reasoning = h_flex()
                .gap_1()
                .flex_wrap()
                .flex_shrink_0()
                .child(div().text_xs().child(text("reasoning")));
            for effort in capabilities.choices() {
                let id = format!("remote-reasoning-{}", effort.wire().unwrap_or("default"));
                reasoning = reasoning.child(
                    Button::new(SharedString::from(id.clone()))
                        .debug_selector(move || id.clone())
                        .small()
                        .ghost()
                        .label(effort.label())
                        .selected(edit.effort == Some(effort))
                        .disabled(disabled)
                        .on_click(cx.listener(move |reader, _, _, cx| {
                            reader.choose_reasoning(revision, effort, cx)
                        })),
                );
            }
            body = body.child(reasoning);
            if capabilities.levels.is_empty() {
                body = body.child(div().text_xs().child(text("reasoning_default_only")));
            }
        }
        Some(
            body.child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .truncate()
                            .child(format!("{} · {}", channel.name, selection)),
                    )
                    .child(
                        Button::new("remote-model-save")
                            .debug_selector(|| "remote-model-save".into())
                            .small()
                            .label(text("model_save"))
                            .disabled(
                                disabled
                                    || (edit.channel == edit.catalog.channel
                                        && edit.model == edit.catalog.model
                                        && edit.effort == edit.catalog.reasoning_effort),
                            )
                            .on_click(
                                cx.listener(move |reader, _, _, cx| {
                                    reader.save_model(revision, cx)
                                }),
                            ),
                    )
                    .child(
                        Button::new("remote-model-cancel")
                            .small()
                            .ghost()
                            .label(text("model_cancel"))
                            .disabled(self.pending.is_some())
                            .on_click(cx.listener(move |reader, _, _, cx| {
                                if reader.pending.is_none()
                                    && reader.model_edit_revision == revision
                                {
                                    reader.model_edit = None;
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
