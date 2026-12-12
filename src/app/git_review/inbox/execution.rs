use super::*;
use crate::review::{evidence::Evidence, execution::Execution};

impl ReviewInbox {
    pub(super) fn command_evidence(
        &self,
        key: &str,
        evidence: Option<&Evidence>,
        cx: &Context<Self>,
    ) -> AnyElement {
        v_flex()
            .gap_1()
            .child(self.transcript_evidence(key, evidence, cx))
            .child(self.bound_controlled(key, evidence, cx))
            .into_any_element()
    }

    fn transcript_evidence(
        &self,
        key: &str,
        evidence: Option<&Evidence>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(evidence) = evidence else {
            return div().into_any_element();
        };
        let Some(commands) = &evidence.binding.commands else {
            return div().into_any_element();
        };
        let mut body = v_flex()
            .gap_1()
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .child(conduit::i18n::format(
                        "review.commands_count",
                        &[
                            ("count", commands.records.len().to_string()),
                            ("unavailable", commands.unavailable.to_string()),
                            ("omitted", commands.omitted.to_string()),
                            ("skipped", commands.skipped_messages.to_string()),
                        ],
                    )),
            );
        if commands.user_message.is_none() {
            return body
                .child(label("review.commands_unknown"))
                .into_any_element();
        }
        if commands.records.is_empty() {
            return body
                .child(
                    div()
                        .text_size(ui_text_size(11.))
                        .child(label("review.commands_hint")),
                )
                .into_any_element();
        }
        let key = key.to_owned();
        let expanded = self.expanded_commands.contains(&key);
        let toggle_key = key.clone();
        body = body.child(
            Button::new(SharedString::from(format!("review-commands-{key}")))
                .small()
                .ghost()
                .label(label(if expanded {
                    "review.commands_hide"
                } else {
                    "review.commands_show"
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.expanded_commands.remove(&toggle_key) {
                        this.expanded_commands.insert(toggle_key.clone());
                    }
                    cx.notify();
                })),
        );
        if !expanded {
            return body.into_any_element();
        }
        body = body.child(
            div()
                .text_size(ui_text_size(11.))
                .child(label("review.commands_hint")),
        );
        for (index, record) in commands.records.iter().enumerate() {
            let observed = record
                .observed_at
                .and_then(|time| chrono::DateTime::from_timestamp(time as i64, 0))
                .map(|time| time.format("%Y-%m-%d %H:%M:%S UTC").to_string())
                .unwrap_or_else(|| "?".into());
            let mut row = v_flex()
                .gap_1()
                .p_2()
                .border_1()
                .border_color(rgb(palette().border))
                .child(
                    div()
                        .text_size(ui_text_size(12.))
                        .child(record.command.clone()),
                )
                .child(
                    div()
                        .text_size(ui_text_size(11.))
                        .child(conduit::i18n::format(
                            "review.commands_result",
                            &[
                                ("code", record.exit_code.to_string()),
                                ("status", record.status.label().to_owned()),
                                ("cwd", record.cwd.clone().unwrap_or_else(|| "?".into())),
                                ("time", observed),
                                ("message", record.message.clone()),
                            ],
                        )),
                )
                .child(
                    div().text_size(ui_text_size(11.)).child(
                        record
                            .output
                            .clone()
                            .unwrap_or_else(|| label("review.commands_output_unknown").into()),
                    ),
                );
            if record.output_truncated {
                row = row.child(
                    div()
                        .text_size(ui_text_size(11.))
                        .child(conduit::i18n::format(
                            "review.commands_truncated",
                            &[("bytes", record.output_bytes.to_string())],
                        )),
                );
            }
            if let Some(observation) = &record.observation {
                row = row.child(
                    div()
                        .text_size(ui_text_size(11.))
                        .child(observation.comparison_label()),
                );
                for (phase, capture) in [
                    ("review.snapshot_running", observation.running.as_ref()),
                    ("review.snapshot_completed", observation.completed.as_ref()),
                ] {
                    row = row.child(
                        div()
                            .text_size(ui_text_size(11.))
                            .child(snapshot_label(phase, capture)),
                    );
                }
            } else {
                row = row.child(
                    div()
                        .text_size(ui_text_size(11.))
                        .child(label("review.snapshot_missing")),
                );
            }
            if let Some(source) = evidence.binding.source.clone() {
                let record = record.clone();
                let user = commands.user_message.clone().unwrap_or_default();
                row = row.child(
                    Button::new(SharedString::from(format!(
                        "review-command-source-{key}-{index}"
                    )))
                    .small()
                    .ghost()
                    .label(label("review.commands_open"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_command(&source, &record, &user, window, cx);
                    })),
                );
            }
            body = body.child(row);
        }
        body.into_any_element()
    }

    fn open_command(
        &mut self,
        source: &review::evidence::Source,
        record: &Execution,
        user: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let result = host.update(cx, |app, cx| {
            let valid = app
                .store
                .workspaces
                .iter()
                .find(|w| w.path == self.workspace)
                .and_then(|w| w.sessions.iter().find(|s| s.id == source.session))
                .is_some_and(|s| {
                    s.created_at == source.created_at
                        && s.provider == source.provider
                        && s.native_id == source.native_id
                        && !s.archived
                        && s.transcript.loaded
                        && record.matches_turn(s, user)
                });
            if !valid {
                return Err(label("review.commands_source_missing").to_owned());
            }
            app.open_ai_review_session(
                &self.workspace,
                source.session,
                source.created_at,
                window,
                cx,
            )?;
            app.jump_to_message(source.session, user, cx);
            Ok(())
        });
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }
}

fn snapshot_label(
    phase: &str,
    capture: Option<&review::execution::observation::Capture>,
) -> String {
    let Some(capture) = capture else {
        return format!(
            "{}: {}",
            conduit::i18n::text(phase),
            label("review.snapshot_missing")
        );
    };
    let time = |value: Option<u64>| {
        value
            .and_then(|v| i64::try_from(v).ok())
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| t.format("%Y-%m-%d %H:%M:%S%.3f UTC").to_string())
            .unwrap_or_else(|| "?".into())
    };
    let result = match &capture.state {
        Some(Ok(snapshot)) => conduit::i18n::format(
            "review.snapshot_content",
            &[
                ("root", snapshot.root.display().to_string()),
                ("head", snapshot.head.clone()),
                ("fingerprint", snapshot.fingerprint.clone()),
                ("files", snapshot.files.to_string()),
                ("bytes", snapshot.bytes.to_string()),
            ],
        ),
        Some(Err(error)) => error.label().into(),
        None => label("review.snapshot_missing").into(),
    };
    conduit::i18n::format(
        "review.snapshot_phase",
        &[
            ("phase", conduit::i18n::text(phase)),
            ("event", time(Some(capture.event_at_ms))),
            ("start", time(capture.started_at_ms)),
            ("end", time(capture.finished_at_ms)),
            ("result", result),
        ],
    )
}
