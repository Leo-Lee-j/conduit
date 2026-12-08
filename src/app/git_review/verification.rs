use super::*;
use crate::{
    review::verification::{self, Record},
    run_configs::RunConfig,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

struct VerificationDialog {
    host: WeakEntity<ConduitApp>,
    config: RunConfig,
    preview: String,
    request: Option<Record>,
    cancel: Option<Arc<AtomicBool>>,
    error: Option<String>,
    _subscription: Subscription,
}

impl Drop for VerificationDialog {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Release);
        }
    }
}

impl ConduitApp {
    pub(in crate::app) fn open_controlled_verification(
        &mut self,
        mut config: RunConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable
            || self.closing
            || self.updater.preparing()
            || self.selected_workspace_path().as_ref() != Some(&config.workspace)
        {
            return;
        }
        if let Some(saved) = self
            .store
            .workflow
            .run_configs
            .iter()
            .find(|c| config.id != 0 && c.id == config.id && c.workspace == config.workspace)
        {
            config = saved.clone();
        }
        let preview = config.preview();
        let host = cx.entity();
        let view = cx.new(|cx| VerificationDialog {
            host: host.downgrade(),
            config,
            preview: preview.as_ref().cloned().unwrap_or_default(),
            error: preview.err().map(|e| e.to_string()),
            request: None,
            cancel: None,
            _subscription: cx.observe(&host, |_, _, cx| cx.notify()),
        });
        window.open_dialog(cx, move |dialog, window, _| {
            let view = view.clone();
            dialog
                .title(label("review.controlled_open"))
                .w(px(
                    (f32::from(window.viewport_size().width) - 48.).clamp(280., 850.)
                ))
                .content(move |content, _, _| content.child(view.clone()))
        });
    }
}

impl VerificationDialog {
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.request.is_some() || self.error.is_some() {
            return;
        }
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let config = self.config.clone();
        let reserved = host.update(cx, |app, cx| {
            if !app.writable
                || app.closing
                || app.updater.preparing()
                || !app
                    .store
                    .workspaces
                    .iter()
                    .any(|w| w.path == config.workspace)
            {
                return Err(label("review.controlled_unavailable").to_owned());
            }
            let request = app.store.reviews.verifications.reserve(&config)?;
            app.persist();
            cx.notify();
            Ok(request)
        });
        let request = match reserved {
            Ok(request) => request,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.request = Some(request.clone());
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        // The job survives dialog closure just long enough to record cancellation
        // and clean up. It never captures a strong reference to the dialog.
        host.update(cx, |_, cx| {
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_executor()
                    .spawn(async move { verification::execute(config, &cancel) })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if !app.writable {
                        app.store.reviews.verifications.release(&request.id);
                        cx.notify();
                    } else if app.store.reviews.verifications.finish(&request, result) {
                        app.persist();
                        cx.notify();
                    }
                });
            })
            .detach();
        });
        cx.notify();
    }
}

pub(super) fn details(record: &Record) -> String {
    let mut text = format!(
        "{}\n{}\n{}\n",
        record.command,
        record.workspace.display(),
        record.cwd
    );
    let Some(result) = &record.result else {
        text.push_str(label("review.controlled_pending"));
        return text;
    };
    text.push_str(&result.outcome.label());
    text.push('\n');
    if let Some(snapshot) = &result.snapshot {
        text.push_str(&conduit::i18n::format(
            "review.snapshot_content",
            &[
                ("root", snapshot.root.display().to_string()),
                ("head", snapshot.head.clone()),
                ("fingerprint", snapshot.fingerprint.clone()),
                ("files", snapshot.files.to_string()),
                ("bytes", snapshot.bytes.to_string()),
            ],
        ));
    }
    let unknown = || label("review.controlled_unknown_value").to_owned();
    text.push_str(&conduit::i18n::format(
        "review.controlled_details",
        &[
            (
                "copy",
                result
                    .copy_root
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(unknown),
            ),
            ("inputs", result.inputs.clone().unwrap_or_else(unknown)),
            (
                "exe",
                result
                    .executable
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(unknown),
            ),
            (
                "args",
                serde_json::to_string(&result.args).unwrap_or_default(),
            ),
            (
                "cwd",
                result
                    .launch_cwd
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(unknown),
            ),
            ("requested", record.requested_at_ms.to_string()),
            (
                "start",
                result
                    .started_at_ms
                    .map(|n| n.to_string())
                    .unwrap_or_else(unknown),
            ),
            ("end", result.finished_at_ms.to_string()),
            (
                "state",
                label(match result.inputs_unchanged {
                    Some(true) => "review.controlled_same",
                    Some(false) => "review.controlled_changed",
                    None => "review.controlled_unknown",
                })
                .into(),
            ),
        ],
    ));
    if let Some(error) = &result.cleanup_error {
        text.push_str(&format!(
            "\n{}: {error}",
            label("review.controlled_cleanup")
        ));
    }
    text.push_str(&format!(
        "\nstdout:\n{}\nstderr:\n{}",
        result.stdout, result.stderr
    ));
    if result.output_truncated {
        text.push_str(&format!("\n{}", label("review.controlled_truncated")));
    }
    text
}

impl Render for VerificationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.host.upgrade();
        let app = host.as_ref().map(|h| h.read(cx));
        let record = self.request.as_ref().and_then(|request| {
            app.as_ref()?
                .store
                .reviews
                .verifications
                .records()
                .iter()
                .find(|r| r.id == request.id)
        });
        let active = record.is_some_and(|r| {
            app.as_ref()
                .is_some_and(|a| a.store.reviews.verifications.active(&r.id))
        });
        let writable = app
            .as_ref()
            .is_some_and(|a| a.writable && !a.closing && !a.updater.preparing());
        v_flex()
            .id("controlled-verification-dialog")
            .w_full()
            .gap_2()
            .max_h(px(
                (f32::from(window.viewport_size().height) - 200.).max(160.)
            ))
            .overflow_y_scroll()
            .child(div().font_medium().child(self.config.name.clone()))
            .child(
                div()
                    .text_size(ui_text_size(12.))
                    .child(self.preview.clone()),
            )
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .child(label("review.controlled_hint")),
            )
            .when_some(self.error.clone(), |body, error| {
                body.child(div().text_color(rgb(palette().danger_text)).child(error))
            })
            .when_some(
                app.as_ref().and_then(|a| a.persistence.error.clone()),
                |body, error| body.child(div().child(error)),
            )
            .when_some(record, |body, record| {
                body.child(div().text_size(ui_text_size(11.)).child(details(record)))
            })
            .child(
                Button::new("controlled-verification-start")
                    .small()
                    .label(label("review.controlled_start"))
                    .disabled(!writable || self.request.is_some() || self.error.is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
            )
            .when(active, |body| {
                body.child(
                    Button::new("controlled-verification-cancel")
                        .small()
                        .label(label("review.controlled_cancel"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(cancel) = &this.cancel {
                                cancel.store(true, Ordering::Release);
                            }
                            cx.notify();
                        })),
                )
            })
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use crate::{
        app::queue::tests::fixture,
        review::verification::Outcome,
        run_configs::{RunConfig, Template},
    };
    use gpui_kit::component::WindowExt;
    use gpui_kit::{ElementId, Modifiers, MouseButton, TestAppContext, VisualTestContext, px};

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
    fn click(cx: &mut VisualTestContext, id: impl Into<ElementId>) {
        let id = id.into();
        let bounds = cx.update(|window, _| {
            gpui_kit::base::test_support::find(window, &[], &id)
                .expect("verification control is rendered")
                .bounds()
        });
        cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
        draw(cx);
    }

    #[gpui_kit::test]
    fn controlled_verification_requires_click_and_writable_state_and_persists_failure(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::scoped("en");
        let (app, cx, root) = fixture(cx, "controlled-verification-ui");
        cx.simulate_resize(gpui_kit::size(px(1100.), px(1000.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                let config = RunConfig {
                    id: 0,
                    workspace: root.clone(),
                    name: "Explicit check".into(),
                    cwd: String::new(),
                    env: vec![],
                    ready: None,
                    template: Template::Command {
                        program: "missing-verification-program.exe".into(),
                        args: vec![],
                    },
                };
                app.open_controlled_verification(config, window, cx);
            })
        });
        draw(cx);
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                assert!(app.store.reviews.verifications.records().is_empty());
                app.writable = false;
                cx.notify();
            })
        });
        draw(cx);
        click(cx, "controlled-verification-start");
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                assert!(app.store.reviews.verifications.records().is_empty());
                app.writable = true;
                cx.notify();
            })
        });
        draw(cx);
        click(cx, "controlled-verification-start");
        cx.run_until_parked();
        let id = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let records = app.store.reviews.verifications.records();
                assert_eq!(records.len(), 1);
                let record = &records[0];
                assert!(matches!(
                    record.result.as_ref().unwrap().outcome,
                    Outcome::Failed(_)
                ));
                assert!(record.result.as_ref().unwrap().started_at_ms.is_none());
                let id = record.id.clone();
                assert!(app.store.reviews.comments.is_empty());
                assert!(app.store.reviews.viewed.is_empty());
                assert!(app.session_control.runs.is_empty());
                window.close_dialog(cx);
                app.open_review_inbox(window, cx);
                id
            })
        });
        draw(cx);
        click(
            cx,
            gpui_kit::SharedString::from(format!("controlled-expand-{id}")),
        );
        click(
            cx,
            gpui_kit::SharedString::from(format!("controlled-remove-{id}")),
        );
        cx.update(|_, cx| {
            app.update(cx, |app, _| {
                assert!(app.store.reviews.verifications.records().is_empty());
                app.persistence.flush();
                app.writable = false;
            })
        });
    }
}
