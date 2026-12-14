use super::*;
use crate::app::composer::{composer_actions, composer_shell, composer_textarea};
use gpui_kit::component::{checkbox::Checkbox, radio::Radio};
use std::collections::BTreeMap;
#[cfg(all(test, feature = "ui-tests"))]
#[path = "control_tests.rs"]
mod tests;

pub(super) struct ApprovalForm {
    identity: (String, String, String),
    schema: Value,
    questions: Vec<Question>,
}

struct Question {
    data: Value,
    selected: HashSet<usize>,
    custom: Entity<InputState>,
    _subscription: Subscription,
}

impl Question {
    fn answers(&self, cx: &App) -> Vec<String> {
        let mut answers = self.data["options"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(index, _)| self.selected.contains(index))
            .filter_map(|(_, option)| option["label"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let custom = self.custom.read(cx).value().to_string();
        if self.data["custom"] == true && !custom.trim().is_empty() {
            if self.data["multiple"] != true {
                answers.clear();
            }
            if !answers.contains(&custom) {
                answers.push(custom);
            }
        }
        answers
    }
}

impl RemoteReader {
    pub(in crate::app::remote::desktop) fn matches_hosts(&self, hosts: &[SavedHost]) -> bool {
        hosts.iter().any(|saved| {
            saved.profile == self.saved.profile
                && saved.protected_token == self.saved.protected_token
        })
    }

    pub(in crate::app::remote::desktop) fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.suspend(cx);
        self.detached = true;
        self.fresh = None;
        self.form = None;
        self.approval = None;
        self.generation = self.generation.wrapping_add(1);
        self._request = Task::ready(());
        self._timer = Task::ready(());
        self.error = Some(text("disconnected"));
        cx.notify();
    }

    pub(in crate::app::remote::desktop) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.last_render = Instant::now();
        self.ensure_events(cx);
        self.fetch(None, cx);
    }

    pub(super) fn writable(&self) -> bool {
        !self.detached
            && !self.preparing_metadata
            && self.system["writable"] == true
            && self.system["device_permissions"]["control"] != false
            && self.error.is_none()
            && self
                .fresh
                .is_some_and(|when| when.elapsed() < Duration::from_secs(10))
            && self.pending.is_none()
    }

    fn can_send(&self, cx: &App) -> bool {
        self.writable()
            && self.history.state == "ready"
            && self.session.as_ref().is_some_and(|s| {
                s["state"] == "idle" && s["archived"] == false && s["queued"] == false
            })
            && {
                let value = self.input.read(cx).value();
                !value.trim().is_empty() && value.len() <= remote::MAX_TEXT
            }
    }

    fn has_cancellable_run(&self) -> bool {
        self.session.as_ref().is_some_and(|s| {
            s["run_id"].as_str().is_some()
                && matches!(
                    s["state"].as_str(),
                    Some(
                        "running" | "busy" | "pending_save" | "waiting_approval" | "waiting_input"
                    )
                )
        })
    }

    fn can_cancel(&self) -> bool {
        self.writable() && self.has_cancellable_run()
    }

    fn approval_identity(&self) -> Option<(String, String, String)> {
        Some((
            self.epoch.clone()?,
            self.session.as_ref()?["run_id"].as_str()?.to_owned(),
            self.approval.as_ref()?["id"].as_str()?.to_owned(),
        ))
    }

    fn can_approve(&self) -> bool {
        self.writable()
            && self.approval_identity().is_some()
            && self
                .approval
                .as_ref()
                .is_some_and(|a| a["submitted"] == false)
            && self.session.as_ref().is_some_and(|s| {
                matches!(
                    s["state"].as_str(),
                    Some("waiting_approval" | "waiting_input")
                )
            })
    }

    fn begin(&mut self, action: Action, cx: &mut Context<Self>) {
        let allowed = match &action {
            Action::Send(_) => self.can_send(cx),
            Action::Cancel => self.can_cancel(),
            Action::Decide(allow) => {
                self.can_approve()
                    && (!allow
                        || self.approval.as_ref().is_some_and(|a| {
                            a["kind"] == "decision"
                                && a["allow_once"] == true
                                && a["supported"] == true
                        }))
            }
            Action::Answer(_) => self.can_approve() && self.answers(cx).is_some(),
        };
        if !allowed {
            return;
        }
        let ticket = self.approval.as_ref().and_then(|a| a["id"].as_str());
        match Command::new(&self.system, self.session.as_ref().unwrap(), ticket, action) {
            Ok(command) => self.start_command(command, cx),
            Err(error) => self.notice = Some(error.to_string()),
        }
        cx.notify();
    }

    pub(super) fn start_command(&mut self, command: Command, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = Some(Pending {
            command,
            draft_revision: self.draft_revision,
            progress: Progress::Queued,
        });
        self.notice = None;
        self.check_command(true, cx);
    }

    pub(super) fn check_command(&mut self, first: bool, cx: &mut Context<Self>) {
        if self.command_busy || self.detached {
            return;
        }
        let Some(pending) = &self.pending else {
            return;
        };
        if pending.progress == Progress::NeedsReview {
            return;
        }
        let command = pending.command.clone();
        let saved = self.saved.clone();
        self.command_busy = true;
        self._command = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let client = saved.client().map_err(|e| e.to_string())?;
                    let token = saved.token()?;
                    command
                        .advance(&client, &token, first)
                        .map_err(|e| e.to_string())
                })
                .await;
            let _ = this.update(cx, |reader, cx| {
                reader.command_busy = false;
                reader.finish_command(result, cx);
            });
        });
    }

    pub(super) fn finish_command(
        &mut self,
        result: Result<Progress, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        let metadata = pending.command.edits_metadata();
        let review = pending.progress != Progress::NeedsReview
            && matches!(result, Ok(Progress::NeedsReview));
        match result {
            Ok(Progress::Succeeded) => {
                if let Some(sent) = pending.command.sent_text() {
                    self.clear_draft = Some((sent.to_owned(), pending.draft_revision));
                } else if pending.command.edits_metadata() {
                    if pending.command.renames_session() {
                        self.title_edit = None;
                    }
                    self.metadata = None;
                } else if pending.command.edits_model() {
                    self.model_edit = None;
                    self.models = None;
                } else if pending.command.edits_permission() {
                    self.permission_edit = None;
                    self.permissions = None;
                } else {
                    self.form = None;
                    self.approval = None;
                }
                self.pending = None;
                self.notice = None;
            }
            Ok(Progress::Failed(error)) => {
                self.pending = None;
                self.notice = Some(error);
            }
            Ok(progress) => {
                pending.progress = progress;
                self.notice = None;
            }
            Err(error) => self.notice = Some(format!("{} · {error}", text("confirming"))),
        }
        if self.pending.is_none() {
            self.fresh = None;
            self.generation = self.generation.wrapping_add(1);
            if self.open {
                self.fetch(None, cx);
            }
        }
        if metadata && (self.pending.is_none() || review) {
            self.metadata_feedback(
                if review {
                    Some(text("review_command"))
                } else {
                    self.notice.clone()
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(super) fn apply_draft_clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((sent, revision)) = self.clear_draft.take()
            && revision == self.draft_revision
            && self.input.read(cx).value().as_str() == sent
        {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    pub(super) fn sync_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(identity) = self.approval_identity() else {
            self.form = None;
            return;
        };
        let approval = self.approval.as_ref().unwrap();
        if approval["kind"] != "question"
            || approval["supported"] != true
            || approval["submitted"] == true
        {
            self.form = None;
            return;
        }
        let schema = &approval["questions"];
        if self
            .form
            .as_ref()
            .is_some_and(|f| f.identity == identity && f.schema == *schema)
        {
            return;
        }
        let questions = schema
            .as_array()
            .into_iter()
            .flatten()
            .take(50)
            .enumerate()
            .map(|(index, question)| {
                let custom = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(text("custom_answer"))
                        .masked(question["secret"] == true)
                });
                let expected = identity.clone();
                let subscription =
                    cx.subscribe(&custom, move |reader, input, event: &InputEvent, cx| {
                        if matches!(event, InputEvent::Change)
                            && !input.read(cx).value().trim().is_empty()
                            && let Some(form) =
                                reader.form.as_mut().filter(|f| f.identity == expected)
                            && let Some(question) = form.questions.get_mut(index)
                            && question.data["multiple"] != true
                        {
                            question.selected.clear();
                        }
                        cx.notify();
                    });
                Question {
                    data: question.clone(),
                    selected: HashSet::new(),
                    custom,
                    _subscription: subscription,
                }
            })
            .collect();
        self.form = Some(ApprovalForm {
            identity,
            schema: schema.clone(),
            questions,
        });
    }

    fn answers(&self, cx: &App) -> Option<BTreeMap<String, Vec<String>>> {
        let form = self.form.as_ref()?;
        if Some(form.identity.clone()) != self.approval_identity() || form.questions.is_empty() {
            return None;
        }
        let mut answers = BTreeMap::new();
        for question in &form.questions {
            let values = question.answers(cx);
            if values.is_empty()
                || values.len() > 100
                || values.iter().map(String::len).sum::<usize>() > 8192
                || values.iter().any(|v| v.trim().is_empty())
            {
                return None;
            }
            if answers
                .insert(question.data["id"].as_str()?.to_owned(), values)
                .is_some()
            {
                return None;
            }
        }
        (answers.values().flatten().map(String::len).sum::<usize>() <= remote::MAX_TEXT)
            .then_some(answers)
    }

    fn render_remote_composer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let app = self.app.as_ref().and_then(|app| app.upgrade());
        let app = app.as_ref().map(|app| app.read(cx));
        let input = self.input.read(cx);
        let focused = input.focus_handle(cx).is_focused(window);
        let editor = match app {
            Some(app) => composer_textarea(
                &self.input,
                &app.chat_typography(),
                !self.detached,
                input.value().is_empty(),
            ),
            None => Textarea::new(&self.input).disabled(self.detached),
        };
        let epoch = self.epoch.clone();
        let version = self.session.as_ref().map(|s| s["version"].clone());
        let run = self.session.as_ref().map(|s| s["run_id"].clone());
        // Mouse and keyboard use the same snapshot checks and remote command path.
        let send_epoch = epoch.clone();
        let send = move |reader: &mut Self, cx: &mut Context<Self>| {
            if reader.epoch == send_epoch
                && reader.session.as_ref().map(|s| &s["version"]) == version.as_ref()
            {
                let value = reader.input.read(cx).value().to_string();
                reader.begin(Action::Send(value), cx);
            }
        };
        let stop = move |reader: &mut Self, cx: &mut Context<Self>| {
            if reader.epoch == epoch
                && reader.session.as_ref().map(|s| &s["run_id"]) == run.as_ref()
            {
                reader.begin(Action::Cancel, cx);
            }
        };
        let send_key = send.clone();
        let stop_key = stop.clone();
        let running = self.has_cancellable_run();
        let label = text(if running { "stop" } else { "send" });
        let action = Button::new("remote-composer-action")
            .debug_selector(move || {
                if running {
                    "remote-stop"
                } else {
                    "remote-send"
                }
                .into()
            })
            .accessibility_label(label.clone())
            .tooltip(label)
            .focus_ring(true)
            .when(!running, |button| button.primary())
            .child(self.action_glyph.render(
                "remote-composer-glyph",
                running,
                16.,
                cx,
                |stop, scale, offset, opacity| {
                    div()
                        .absolute()
                        .size_full()
                        .left_0()
                        .top(px(offset))
                        .flex()
                        .items_center()
                        .justify_center()
                        .opacity(opacity)
                        .child(if stop {
                            Icon::new(FullIconName::Square)
                                .size(px(12. * scale))
                                .text_color(rgb(palette().danger_text))
                        } else {
                            Icon::new(IconName::ArrowUp).size(px(16. * scale))
                        })
                        .into_any_element()
                },
            ))
            .disabled(if running {
                !self.can_cancel()
            } else {
                !self.can_send(cx)
            })
            .on_click(cx.listener(move |reader, _, _, cx| {
                cx.stop_propagation();
                if running {
                    stop(reader, cx);
                } else {
                    send(reader, cx);
                }
            }));
        composer_shell("remote-composer", focused)
            .debug_selector(|| "remote-composer".into())
            .on_action(cx.listener(move |reader, _: &SendPrompt, window, cx| {
                cx.stop_propagation();
                if !reader.input.update(cx, |input, cx| {
                    input.marked_text_range(window, cx).is_some()
                }) {
                    send_key(reader, cx);
                }
            }))
            .on_action(cx.listener(move |reader, _: &StopReply, _, cx| {
                cx.stop_propagation();
                stop_key(reader, cx);
            }))
            .on_action(cx.listener(|reader, _: &Newline, window, cx| {
                cx.stop_propagation();
                if !reader.detached {
                    reader
                        .input
                        .update(cx, |input, cx| input.insert("\n", window, cx));
                }
            }))
            .on_click(cx.listener(|reader, _, window, cx| {
                if !reader.detached {
                    reader.input.read(cx).focus_handle(cx).focus(window, cx);
                }
            }))
            .child(
                div()
                    .key_context("ConduitComposer")
                    .px(px(crate::app::chat::CHAT_CARD_INSET_X) - Size::Medium.input_px())
                    .pt(px(4.))
                    .child(editor.aria_label(text("draft"))),
            )
            .child(
                composer_actions()
                    .id("remote-composer-actions")
                    .debug_selector(|| "remote-composer-actions".into())
                    .children(self.permission_trigger(cx))
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .justify_end()
                            .children(self.model_trigger(cx)),
                    )
                    .child(
                        action
                            .small()
                            .compact()
                            .w(px(30.))
                            .h(px(30.))
                            .flex_shrink_0()
                            .rounded_full(),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn render_controls(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let full_width = self
            .app
            .as_ref()
            .and_then(|app| app.upgrade())
            .is_some_and(|app| app.read(cx).store.ui.full_width_content);
        let editor = self.model_editor(cx).or_else(|| self.permission_editor(cx));
        let mut controls = v_flex()
            .w_full()
            .min_w_0()
            .when(!full_width, |controls| {
                controls
                    .max_w(px(crate::app::chat::CHAT_CONTENT_MAX_WIDTH))
                    .mx_auto()
            })
            .gap_2()
            .flex_shrink_0()
            .when(
                self.system["device_permissions"]["control"] == false,
                |body| {
                    body.child(
                        div()
                            .id("remote-read-only")
                            .debug_selector(|| "remote-read-only".into())
                            .text_xs()
                            .whitespace_normal()
                            .child(conduit::i18n::text("remote.device_read_only_hint")),
                    )
                },
            )
            .when_some(editor, |controls, editor| {
                controls.child(
                    div()
                        .id("remote-composer-settings")
                        .debug_selector(|| "remote-composer-settings".into())
                        .min_w_0()
                        .max_h((window.viewport_size().height * 0.45).min(px(360.)))
                        .overflow_y_scroll()
                        .border_1()
                        .border_color(rgb(palette().border))
                        .rounded(px(8.))
                        .p_2()
                        .child(editor),
                )
            })
            .child(self.render_remote_composer(window, cx));
        if self.preparing_metadata {
            controls = controls.child(div().text_xs().child(text("syncing")));
        }
        if let Some(pending) = &self.pending {
            controls = controls.child(div().text_xs().child(text(match pending.progress {
                Progress::Saving => "saving_command",
                Progress::NeedsReview => "review_command",
                _ => "confirming",
            })));
            if pending.progress == Progress::NeedsReview {
                controls = controls.child(
                    Button::new("remote-checked-result")
                        .small()
                        .label(text("checked_result"))
                        .on_click(cx.listener(|reader, _, _, cx| {
                            reader.pending = None;
                            reader.fresh = None;
                            reader.generation = reader.generation.wrapping_add(1);
                            reader.fetch(None, cx);
                        })),
                );
            }
        }
        if let Some(notice) = &self.notice {
            controls = controls.child(div().text_xs().child(notice.clone()));
        }
        if self.input.read(cx).value().len() > remote::MAX_TEXT {
            controls = controls.child(div().text_xs().child(text("text_limit")));
        }
        controls.into_any_element()
    }

    pub(super) fn render_approval(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let approval = self.approval.as_ref()?;
        let identity = self.approval_identity()?;
        let disabled = !self.can_approve();
        let mut body = v_flex()
            .gap_2()
            .p_3()
            .border_1()
            .border_color(rgb(palette().border))
            .child(
                div()
                    .font_semibold()
                    .child(approval["title"].as_str().unwrap_or_default().to_owned()),
            )
            .child(
                div()
                    .whitespace_normal()
                    .child(approval["detail"].as_str().unwrap_or_default().to_owned()),
            );
        if approval["supported"] != true {
            body = body.child(text("unsupported_approval"));
        } else if let Some(form) = &self.form {
            for (qi, question) in form.questions.iter().enumerate() {
                let mut field = v_flex().gap_2().child(
                    question.data["question"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                );
                for (oi, option) in question.data["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(100)
                    .enumerate()
                {
                    let label = option["label"].as_str().unwrap_or_default().to_owned();
                    let content = v_flex().child(label.clone()).child(
                        div().text_xs().child(
                            option["description"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned(),
                        ),
                    );
                    let selected = question.selected.contains(&oi);
                    let id = SharedString::from(format!("remote-choice-{qi}-{oi}"));
                    let expected = identity.clone();
                    let on_change = cx.listener(move |reader, _: &bool, window, cx| {
                        if !reader.can_approve()
                            || reader.approval_identity().as_ref() != Some(&expected)
                        {
                            return;
                        }
                        let Some(q) = reader.form.as_mut().and_then(|f| f.questions.get_mut(qi))
                        else {
                            return;
                        };
                        if q.data["multiple"] == true {
                            if !q.selected.remove(&oi) {
                                q.selected.insert(oi);
                            }
                        } else {
                            q.selected.clear();
                            q.selected.insert(oi);
                            q.custom
                                .update(cx, |input, cx| input.set_value("", window, cx));
                        }
                        cx.notify();
                    });
                    let option = if question.data["multiple"] == true {
                        Checkbox::new(id)
                            .accessibility_label(label)
                            .checked(selected)
                            .disabled(disabled)
                            .child(content)
                            .on_change(on_change)
                            .into_any_element()
                    } else {
                        Radio::new(id)
                            .accessibility_label(label)
                            .checked(selected)
                            .disabled(disabled)
                            .child(content)
                            .on_change(on_change)
                            .into_any_element()
                    };
                    field = field.child(option);
                }
                if question.data["custom"] == true {
                    field = field.child(
                        Input::new(&question.custom)
                            .aria_label(text("custom_answer"))
                            .disabled(disabled),
                    );
                }
                body = body.child(field);
            }
            let expected = identity.clone();
            body = body.child(
                Button::new("remote-answer")
                    .label(text("submit_answer"))
                    .disabled(disabled || self.answers(cx).is_none())
                    .on_click(cx.listener(move |reader, _, _, cx| {
                        if reader.approval_identity().as_ref() == Some(&expected)
                            && let Some(answers) = reader.answers(cx)
                        {
                            reader.begin(Action::Answer(answers), cx);
                        }
                    })),
            );
        }
        let expected = identity.clone();
        let mut actions = h_flex().gap_2().child(
            Button::new("remote-deny")
                .label(text("deny"))
                .disabled(disabled)
                .on_click(cx.listener(move |reader, _, _, cx| {
                    if reader.approval_identity().as_ref() == Some(&expected) {
                        reader.begin(Action::Decide(false), cx);
                    }
                })),
        );
        if approval["kind"] == "decision"
            && approval["allow_once"] == true
            && approval["supported"] == true
        {
            actions = actions.child(
                Button::new("remote-allow")
                    .label(text("allow"))
                    .disabled(disabled)
                    .on_click(cx.listener(move |reader, _, _, cx| {
                        if reader.approval_identity().as_ref() == Some(&identity) {
                            reader.begin(Action::Decide(true), cx);
                        }
                    })),
            );
        }
        Some(body.child(actions).into_any_element())
    }
}
