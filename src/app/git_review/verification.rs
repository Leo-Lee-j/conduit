use super::*;
use crate::{
    review::verification::{self, Record, requirements::Requirements},
    run_configs::RunConfig,
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Copy)]
struct TrialCheck {
    trial: u64,
    side: usize,
    saved: u64,
}

impl TrialCheck {
    // Resolve again before launch: the parent configuration or child task may have changed.
    fn resolve(&self, app: &ConduitApp) -> Result<(RunConfig, Requirements), String> {
        let changed = || label("workflow.trial_changed").to_owned();
        let workflow = &app.store.workflow;
        let plan = workflow
            .trials
            .iter()
            .find(|t| t.id == self.trial)
            .ok_or_else(changed)?;
        if app.selected_workspace_path().as_ref() != Some(&plan.workspace)
            || plan.source(workflow).is_none()
        {
            return Err(changed());
        }
        let side = plan.sides.get(self.side).ok_or_else(changed)?;
        let session = app
            .store
            .workspaces
            .iter()
            .find(|w| w.path == side.path)
            .and_then(|w| w.sessions.iter().find(|s| side.matches(s) && !s.archived))
            .ok_or_else(changed)?;
        if app.session_busy(session.id)
            || !workflow.tasks.iter().any(|t| {
                Some(t.id) == side.task
                    && !t.archived
                    && t.workspace == side.path
                    && t.sessions.contains(&session.id)
            })
        {
            return Err(changed());
        }
        let mut config = workflow
            .run_configs
            .iter()
            .find(|c| c.workspace == plan.workspace && c.id == self.saved && c.id != 0)
            .cloned()
            .ok_or_else(changed)?;
        config.id = 0;
        config.workspace = side.path.clone();
        let requirements = Requirements::capture(&side.path, Some(session), &workflow.tasks)?;
        Ok((config, requirements))
    }
}

struct VerificationDialog {
    trial: Option<TrialCheck>,
    host: WeakEntity<ConduitApp>,
    config: RunConfig,
    preview: String,
    requirements: Option<Requirements>,
    previous: Option<(String, String)>,
    comparison: Option<Task<()>>,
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
    fn verification_requirements(&self, workspace: &Path) -> Result<Requirements, String> {
        if self.selected_workspace_path().as_deref() != Some(workspace) {
            return Err(label("review.controlled_requirements_changed").into());
        }
        let source = self
            .selected_session
            .map(|id| {
                self.store
                    .workspaces
                    .iter()
                    .find(|w| w.path == workspace)
                    .and_then(|w| w.sessions.iter().find(|s| s.id == id && !s.archived))
                    .ok_or_else(|| label("review.controlled_requirements_changed").to_owned())
            })
            .transpose()?;
        Requirements::capture(workspace, source, &self.store.workflow.tasks)
    }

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
        let requirements = self.verification_requirements(&config.workspace);
        self.verification_preview(config, requirements, None, window, cx);
    }

    pub(in crate::app) fn open_trial_verification(
        &mut self,
        trial: u64,
        side: usize,
        saved: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let check = TrialCheck { trial, side, saved };
        let (config, requirements) = check.resolve(self)?;
        self.verification_preview(config, Ok(requirements), Some(check), window, cx);
        Ok(())
    }

    fn verification_preview(
        &self,
        config: RunConfig,
        requirements: Result<Requirements, String>,
        trial: Option<TrialCheck>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let preview = config.preview();
        let error = preview
            .as_ref()
            .err()
            .map(ToString::to_string)
            .or_else(|| requirements.as_ref().err().cloned());
        let previous = self.store.reviews.verifications.latest(&config);
        let comparison = previous.map(|record| {
            let reason = requirements.as_ref().map_or_else(
                |e| Some(e.clone()),
                |req| {
                    record
                        .mismatch(&config, req)
                        .map(|key| label(key).to_owned())
                },
            );
            let state = reason.unwrap_or_else(|| {
                if record.result.as_ref().is_some_and(|r| r.snapshot.is_some()) {
                    label("workflow.check_comparing").into()
                } else {
                    record.applicability(None).label()
                }
            });
            (record.id.clone(), state)
        });
        let host = cx.entity();
        let view = cx.new(|cx| VerificationDialog {
            trial,
            host: host.downgrade(),
            config,
            preview: preview.as_ref().cloned().unwrap_or_default(),
            error,
            requirements: requirements.ok(),
            previous: comparison,
            comparison: None,
            request: None,
            cancel: None,
            _subscription: cx.observe(&host, |_, _, cx| cx.notify()),
        });
        if let Some(record) =
            previous.filter(|r| r.result.as_ref().is_some_and(|v| v.snapshot.is_some()))
        {
            view.update(cx, |view, cx| {
                if view
                    .requirements
                    .as_ref()
                    .is_some_and(|req| record.mismatch(&view.config, req).is_none())
                {
                    view.compare(record.clone(), cx);
                }
            });
        }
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

fn watch_preview(workspace: &Path, dirty: Arc<AtomicBool>) -> Option<notify::RecommendedWatcher> {
    use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
    let mut watcher = RecommendedWatcher::new(move |event: notify::Result<notify::Event>| {
        if !matches!(event, Ok(ref e) if matches!(e.kind, EventKind::Access(_)) && !e.need_rescan()) {
            dirty.store(true, Ordering::Release);
        }
    }, Config::default().with_follow_symlinks(false)).ok()?;
    watcher.watch(workspace, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}

impl VerificationDialog {
    fn compare(&mut self, record: Record, cx: &mut Context<Self>) {
        self.previous = Some((record.id.clone(), label("workflow.check_comparing").into()));
        cx.notify();
        let workspace = self.config.workspace.clone();
        let cwd = workspace.join(&self.config.cwd);
        self.comparison = Some(cx.spawn(async move |this, cx| {
            let dirty = Arc::new(AtomicBool::new(false));
            let signal = dirty.clone();
            let (snapshot, watch) = cx
                .background_executor()
                .spawn(async move {
                    // Subscribe before reading to catch changes while the scan is in flight.
                    let watch = watch_preview(&workspace, signal);
                    (crate::git::observation::read(&workspace, &cwd), watch)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let state = match snapshot {
                    Ok(snapshot) => record.applicability(Some(&snapshot)).label(),
                    Err(reason) => format!(
                        "{} · {}",
                        record.applicability(None).label(),
                        reason.label()
                    ),
                };
                let time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
                let checked =
                    conduit::i18n::format("review.evidence_checked_at", &[("time", time)]);
                let hint = if watch.is_none() {
                    label("workflow.check_unwatched")
                } else {
                    ""
                };
                view.previous = Some((record.id, format!("{state}{checked}{hint}")));
                cx.notify();
            });
            let Some(_watch) = watch else {
                return;
            };
            // Only invalidate; never rescan or run a verification automatically.
            while !dirty.load(Ordering::Acquire) {
                cx.background_executor()
                    .timer(Duration::from_millis(350))
                    .await;
            }
            let _ = this.update(cx, |view, cx| {
                if let Some((_, state)) = &mut view.previous {
                    *state = label("workflow.check_dirty").into();
                    cx.notify();
                }
            });
        }));
    }

    fn current(&self, app: &ConduitApp) -> bool {
        if let Some(check) = self.trial {
            return check.resolve(app).is_ok_and(|(config, req)| {
                Some(&req) == self.requirements.as_ref()
                    && config.workspace == self.config.workspace
                    && verification::configuration(&config)
                        == verification::configuration(&self.config)
            });
        }
        self.requirements.is_some()
            && app.verification_requirements(&self.config.workspace).ok() == self.requirements
            && (self.config.id == 0
                || app.store.workflow.run_configs.iter().any(|saved| {
                    saved.workspace == self.config.workspace
                        && saved.id == self.config.id
                        && verification::configuration(saved)
                            == verification::configuration(&self.config)
                }))
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.request.is_some() || self.error.is_some() {
            return;
        }
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let config = self.config.clone();
        let requirements = self.requirements.clone();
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
            if !self.current(app) {
                return Err(label("workflow.check_reopen").to_owned());
            }
            let request = app
                .store
                .reviews
                .verifications
                .reserve(&config, requirements)?;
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
        self.comparison = None;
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

pub(in crate::app) fn details(record: &Record) -> String {
    let mut text = format!(
        "{}\n{}\n{}\n",
        record.command,
        record.workspace.display(),
        record.cwd
    );
    text.push_str(&record.requirements.as_ref().map_or_else(
        || label("review.controlled_requirements_unknown").to_owned(),
        Requirements::details,
    ));
    text.push('\n');
    let Some(result) = &record.result else {
        text.push_str(label("review.controlled_pending"));
        return text;
    };
    text.push_str(&result.outcome.label());
    text.push('\n');
    if let Some(stage) = result.failure_stage {
        text.push_str(&conduit::i18n::format(
            "review.controlled_failure_stage",
            &[("stage", stage.label())],
        ));
        text.push('\n');
    }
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
        let preview = self.preview.clone();
        let changed =
            self.request.is_none() && self.error.is_none() && app.is_none_or(|a| !self.current(a));
        let history = self.previous.as_ref().and_then(|(id, state)| {
            let record = app?
                .store
                .reviews
                .verifications
                .records()
                .iter()
                .find(|r| r.id == *id)?;
            let outcome = record.result.as_ref().map_or_else(
                || label("review.controlled_pending").into(),
                |r| r.outcome.label(),
            );
            let time = chrono::DateTime::from_timestamp_millis(record.requested_at_ms as i64)
                .map(|t| {
                    t.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string()
                })
                .unwrap_or_default();
            let refresh = state != label("workflow.check_comparing")
                && record.result.as_ref().is_some_and(|r| r.snapshot.is_some())
                && self
                    .requirements
                    .as_ref()
                    .is_some_and(|req| record.mismatch(&self.config, req).is_none());
            Some((
                format!(
                    "{} · {time} · {outcome}\n{state}",
                    label("workflow.check_previous")
                ),
                refresh,
            ))
        });
        let preview_selector = preview.clone();
        v_flex()
            .id("controlled-verification-dialog")
            .debug_selector(|| "controlled-verification-dialog".into())
            .w_full()
            .gap_2()
            .max_h(px(
                (f32::from(window.viewport_size().height) - 200.).max(160.)
            ))
            .overflow_y_scroll()
            .child(div().font_medium().child(self.config.name.clone()))
            .when(self.trial.is_some(), |body| {
                body.child(label("workflow.trial_check_hint"))
                    .child(display_path(&self.config.workspace.join(&self.config.cwd)))
            })
            .child(
                div()
                    .id("controlled-verification-preview")
                    .debug_selector(move || {
                        format!("controlled-verification-preview-{preview_selector}")
                    })
                    .test_support()
                    .role(gpui_kit::Role::Group)
                    .text_size(ui_text_size(12.))
                    .child(preview),
            )
            .child(
                div()
                    .text_size(ui_text_size(11.))
                    .child(label("review.controlled_hint")),
            )
            .when(self.request.is_none(), |body| {
                body.when_some(self.requirements.as_ref(), |body, requirements| {
                    body.child(
                        div()
                            .text_size(ui_text_size(11.))
                            .child(requirements.details()),
                    )
                })
            })
            .when_some(self.error.clone(), |body, error| {
                body.child(div().text_color(rgb(palette().danger_text)).child(error))
            })
            .when(changed, |body| {
                body.child(div().child(label("workflow.check_reopen")))
            })
            .when(!changed && self.request.is_none(), |body| {
                body.when_some(history, |body, (history, refresh)| {
                    body.child(div().text_size(ui_text_size(12.)).child(history))
                        .when(refresh, |body| {
                            body.child(
                                Button::new("verification-refresh")
                                    .small()
                                    .label(label("workflow.check_refresh"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let Some(host) = this.host.upgrade() else {
                                            return;
                                        };
                                        let app = host.read(cx);
                                        if this.current(app)
                                            && let Some(record) =
                                                app.store.reviews.verifications.latest(&this.config)
                                            && this
                                                .previous
                                                .as_ref()
                                                .is_some_and(|(id, _)| id == &record.id)
                                        {
                                            this.compare(record.clone(), cx);
                                        }
                                    })),
                            )
                        })
                })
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
                    .disabled(
                        changed || !writable || self.request.is_some() || self.error.is_some(),
                    )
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
    use gpui_kit::{
        AppContext as _, ElementId, Modifiers, MouseButton, TestAppContext, VisualTestContext, px,
    };
    use std::os::windows::process::CommandExt;

    fn git(root: &std::path::Path, args: &[&str]) {
        let output = std::process::Command::new(crate::git::resolve_git().unwrap())
            .args(args)
            .current_dir(root)
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn task(root: &std::path::Path) -> crate::workflow::WorkItem {
        serde_json::from_value(serde_json::json!({
            "id":3, "workspace":root, "title":"Fix", "goal":"Keep drafts",
            "branch":null, "sessions":[1], "criteria":[{"id":7,"text":"Cancel preserves the draft","done":false}],
            "status":"Active", "archived":false, "created_at":10, "acceptance_revision":2
        })).unwrap()
    }

    fn config(root: &std::path::Path) -> RunConfig {
        RunConfig {
            id: 0,
            workspace: root.into(),
            name: "Explicit check".into(),
            cwd: String::new(),
            env: vec![],
            ready: None,
            template: Template::Command {
                program: "missing-verification-program.exe".into(),
                args: vec![],
            },
        }
    }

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
    fn controlled_trial_preview_binds_child_session_and_rechecks_the_original_config(
        cx: &mut TestAppContext,
    ) {
        use crate::{
            domain::{Provider, Workspace},
            git::BranchContext,
            workflow::trials::Trial,
        };
        let (host, cx, root) = fixture(cx, "trial-check-source");
        cx.update(|window, cx| {
            host.update(cx, |app, cx| {
                app.startup = None;
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                let source = task(&root);
                let mut plan = Trial::plan(
                    12,
                    &source,
                    BranchContext {
                        current_ref: Some("refs/heads/main".into()),
                        head: Some("a".repeat(40)),
                    },
                    [Provider::Claude, Provider::Codex],
                )
                .unwrap();
                let mut parent = config(&root);
                parent.id = 8;
                app.store.workflow.run_configs.push(parent);
                for (i, side) in plan.sides.iter_mut().enumerate() {
                    let mut session = app.session(1).unwrap().clone();
                    session.id = 100 + i as u64;
                    session.provider = side.engine;
                    side.session = Some((session.id, session.created_at));
                    let mut child = side.fork_task(&source, 10);
                    child.id = 20 + i as u64;
                    child.sessions.push(session.id);
                    side.task = Some(child.id);
                    app.store.workflow.tasks.push(child);
                    app.store.workspaces.push(Workspace {
                        path: side.path.clone(),
                        sessions: vec![session],
                    });
                }
                app.store.workflow.tasks.push(source);
                app.store.workflow.trials.push(plan.clone());
                for side in 0..2 {
                    let check = super::TrialCheck {
                        trial: 12,
                        side,
                        saved: 8,
                    };
                    let (config, req) = check.resolve(app).unwrap();
                    assert_eq!(config.workspace, plan.sides[side].path);
                    assert_eq!(config.id, 0);
                    assert_eq!(req.session.unwrap().id, 100 + side as u64);
                    assert_eq!(req.tasks[0].identity.task, 20 + side as u64);
                }
                app.open_trial_verification(12, 0, 8, window, cx).unwrap();
                assert!(app.store.reviews.verifications.records().is_empty());
                assert_eq!(app.store.workflow.run_configs[0].workspace, root);
                app.store.workflow.run_configs.clear();
                cx.notify();
            })
        });
        draw(cx);
        click(cx, "controlled-verification-start");
        cx.update(|window, cx| {
            assert!(
                host.read(cx)
                    .store
                    .reviews
                    .verifications
                    .records()
                    .is_empty()
            );
            window.close_dialog(cx);
        });
    }

    #[gpui_kit::test]
    fn controlled_verification_requires_click_and_writable_state_and_persists_failure(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::scoped("en");
        let (app, cx, root) = fixture(cx, "controlled-verification-ui");
        git(&root, &["init", "-q"]);
        std::fs::write(root.join("input.txt"), "fixture\n").unwrap();
        git(&root, &["add", "input.txt"]);
        git(
            &root,
            &[
                "-c",
                "user.name=fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "-qm",
                "fixture",
            ],
        );
        cx.simulate_resize(gpui_kit::size(px(1100.), px(1000.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                app.store.workflow.tasks.push(task(&root));
                app.open_controlled_verification(config(&root), window, cx);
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
                assert_eq!(
                    record.result.as_ref().unwrap().failure_stage,
                    Some(crate::review::verification::FailureStage::CommandLaunch)
                );
                let captured = record.requirements.clone().unwrap();
                assert_eq!(captured.tasks.len(), 1);
                assert_eq!(captured.tasks[0].identity.revision, 2);
                assert_eq!(captured.tasks[0].goal, "Keep drafts");
                assert!(!app.store.workflow.tasks[0].criteria[0].done);
                let id = record.id.clone();
                app.store.workflow.tasks[0].goal = "New goal after execution".into();
                assert_eq!(
                    app.store.reviews.verifications.records()[0]
                        .requirements
                        .as_ref(),
                    Some(&captured)
                );
                let details = super::details(&app.store.reviews.verifications.records()[0]);
                assert!(
                    details.contains("Keep drafts")
                        && details.contains("Cancel preserves the draft")
                );
                assert!(details.contains("Failure occurred during: command preparation or launch"));
                assert!(!details.contains("%{") && !details.contains("New goal after execution"));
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

    #[gpui_kit::test]
    fn controlled_verification_rejects_changed_requirements_until_preview_is_reopened(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::scoped("en");
        let (app, cx, root) = fixture(cx, "controlled-requirements-preview");
        cx.simulate_resize(gpui_kit::size(px(1100.), px(1000.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                app.store.workflow.tasks.push(task(&root));
                app.open_controlled_verification(config(&root), window, cx);
            })
        });
        draw(cx);
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.store.workflow.tasks[0].criteria[0].text = "New requirement".into();
                app.store.workflow.tasks[0].acceptance_revision += 1;
                cx.notify();
            })
        });
        draw(cx);
        click(cx, "controlled-verification-start");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                assert!(app.store.reviews.verifications.records().is_empty());
                window.close_dialog(cx);
                app.open_controlled_verification(config(&root), window, cx);
                // Acceptance marks are independent of the requirement contents.
                app.store.workflow.tasks[0].criteria[0].done = true;
                cx.notify();
            })
        });
        draw(cx);
        click(cx, "controlled-verification-start");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let records = app.store.reviews.verifications.records();
                assert_eq!(records.len(), 1);
                let requirements = records[0].requirements.as_ref().unwrap();
                assert_eq!(requirements.tasks[0].identity.revision, 3);
                assert_eq!(requirements.tasks[0].criteria[0].1, "New requirement");
                assert!(app.store.workflow.tasks[0].criteria[0].done);
                window.close_dialog(cx);
                app.persistence.flush();
                app.writable = false;
            })
        });
    }

    #[gpui_kit::test]
    fn controlled_verification_rejects_changed_source_and_oversized_requirements(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::scoped("en");
        let (host, cx, root) = fixture(cx, "controlled-requirements-source");
        cx.update(|_, cx| {
            host.update(cx, |app, _| {
                app.persistence.flush();
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                app.store.workflow.tasks.push(task(&root));
            });
            for change in 0..5 {
                let requirements = host.read(cx).verification_requirements(&root).unwrap();
                let view = cx.new(|cx| super::VerificationDialog {
                    trial: None,
                    host: host.downgrade(),
                    config: config(&root),
                    preview: String::new(),
                    requirements: Some(requirements),
                    previous: None,
                    comparison: None,
                    request: None,
                    cancel: None,
                    error: None,
                    _subscription: cx.observe(&host, |_, _, cx| cx.notify()),
                });
                let saved = host.read(cx).store.workspaces[0].sessions[0].clone();
                let selected = host.read(cx).selected_workspace;
                host.update(cx, |app, _| match change {
                    0 => app.selected_session = None,
                    1 => app.store.workspaces[0].sessions[0].created_at += 1,
                    2 => app.store.workspaces[0].sessions[0].archived = true,
                    3 => app.selected_workspace = None,
                    _ => {
                        app.store.workflow.tasks[0].goal =
                            "x".repeat(crate::review::verification::requirements::MAX_BYTES)
                    }
                });
                view.update(cx, |view, cx| view.start(cx));
                assert!(view.read(cx).request.is_none());
                assert!(view.read(cx).error.is_some());
                host.update(cx, |app, _| {
                    assert!(app.store.reviews.verifications.records().is_empty());
                    app.store.workspaces[0].sessions[0] = saved;
                    app.selected_workspace = selected;
                    app.selected_session = Some(1);
                    app.store.workflow.tasks[0] = task(&root);
                });
            }
            host.update(cx, |app, _| {
                app.persistence.flush();
                app.writable = false;
            });
        });
    }
}
