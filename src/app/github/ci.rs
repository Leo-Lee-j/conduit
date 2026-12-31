use super::*;
use crate::github::ci::{LogSource, Preview};

#[derive(Default)]
pub(super) struct LogUi {
    open: Option<OpenLog>,
}

struct OpenLog {
    index: usize,
    source: LogSource,
    ticket: Arc<AtomicBool>,
    state: LogState,
    _task: Task<()>,
}

enum LogState {
    Loading,
    Failed(String),
    Ready {
        text: Option<Entity<TextareaState>>,
        truncated: bool,
    },
}

impl Drop for OpenLog {
    fn drop(&mut self) {
        self.ticket.store(true, Ordering::Release);
    }
}

impl LogUi {
    pub(super) fn clear(&mut self) {
        self.open = None;
    }
}

impl PullRequestPanel {
    fn start_log(
        &mut self,
        index: usize,
        source: &LogSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.loading
            || self.error.is_some()
            || self.tab != 0
            || self
                .snapshot
                .as_ref()
                .and_then(|pr| pr.log_source(index))
                .as_ref()
                != Some(source)
            || !self.host.upgrade().is_some_and(|host| {
                let app = host.read(cx);
                !app.closing
                    && app
                        .store
                        .workspaces
                        .iter()
                        .any(|w| w.path == self.workspace)
            })
        {
            return;
        }
        if self
            .job_log
            .open
            .as_ref()
            .is_some_and(|open| open.index == index && &open.source == source)
        {
            self.job_log.clear();
            cx.notify();
            return;
        }
        let workspace = self.workspace.clone();
        let ticket = Arc::new(AtomicBool::new(false));
        let worker_ticket = ticket.clone();
        let worker_source = source.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let cancel = worker_ticket.clone();
            let result = cx
                .background_executor()
                .spawn(async move { crate::github::ci::load(&workspace, &worker_source, &cancel) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.finish_log(&worker_ticket, result, window, cx);
            });
        });
        self.job_log.open = Some(OpenLog {
            index,
            source: source.clone(),
            ticket,
            state: LogState::Loading,
            _task: task,
        });
        cx.notify();
    }

    fn finish_log(
        &mut self,
        ticket: &Arc<AtomicBool>,
        result: anyhow::Result<Preview>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.job_log.open.as_mut() else {
            return;
        };
        if ticket.load(Ordering::Acquire)
            || !Arc::ptr_eq(ticket, &open.ticket)
            || self
                .snapshot
                .as_ref()
                .and_then(|pr| pr.log_source(open.index))
                .as_ref()
                != Some(&open.source)
        {
            return;
        }
        open.state = match result {
            Ok(preview) => LogState::Ready {
                text: (!preview.text.is_empty()).then(|| {
                    cx.new(|cx| TextareaState::new(window, cx).default_value(preview.text))
                }),
                truncated: preview.truncated,
            },
            Err(error) => LogState::Failed(error.to_string()),
        };
        cx.notify();
    }

    pub(super) fn log_button(
        &self,
        index: usize,
        source: LogSource,
        cx: &mut Context<Self>,
    ) -> Button {
        let expanded = self
            .job_log
            .open
            .as_ref()
            .is_some_and(|open| open.index == index && open.source == source);
        Button::new(("github-job-log", index))
            .debug_selector(move || format!("github-job-log-{index}"))
            .small()
            .ghost()
            .selected(expanded)
            .label(label(if expanded {
                "github.log_close"
            } else {
                "github.log_open"
            }))
            .disabled(self.loading || self.error.is_some())
            .on_click(
                cx.listener(move |this, _, window, cx| this.start_log(index, &source, window, cx)),
            )
    }

    pub(super) fn log_view(&self, index: usize, cx: &App) -> Option<AnyElement> {
        let open = self
            .job_log
            .open
            .as_ref()
            .filter(|open| open.index == index)?;
        if self.snapshot.as_ref()?.log_source(index).as_ref() != Some(&open.source) {
            return None;
        }
        let body = v_flex()
            .id("github-job-log-preview")
            .debug_selector(|| "github-job-log-preview".into())
            .min_w_0()
            .w_full()
            .gap_2()
            .p_3()
            .bg(rgb(palette().surface))
            .rounded_md();
        Some(
            match &open.state {
                LogState::Loading => body.child(label("github.log_loading")),
                LogState::Failed(error) => body.child(
                    div()
                        .text_color(rgb(palette().danger_text))
                        .child(error.clone()),
                ),
                LogState::Ready { text, truncated } => body
                    .when(*truncated, |body| {
                        body.child(
                            div()
                                .text_color(rgb(palette().warning_text))
                                .child(label("github.log_truncated")),
                        )
                    })
                    .child(if let Some(text) = text {
                        Textarea::new(text)
                            .readonly(true)
                            .aria_label(label("github.log_open"))
                            .h(px(230.))
                            .w_full()
                            .font_family(Theme::global(cx).mono_font_family.clone())
                            .into_any_element()
                    } else {
                        div().child(label("github.log_empty")).into_any_element()
                    }),
            }
            .into_any_element(),
        )
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{LogState, OpenLog, Preview, PullRequestPanel};
    use crate::app::files::DocumentTab;
    use gpui_kit::{
        AppContext as _, Modifiers, MouseButton, Task, TestAppContext, VisualTestContext, px, size,
    };
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    #[gpui_kit::test]
    fn closing_job_preview_cancels_and_rejects_late_results(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (app, cx, root) = crate::app::queue::tests::fixture(cx, "ci-job-log");
        let (panel, source) = cx.update(|window, cx| {
            let mut pr = crate::github::gitlab::tests::loaded();
            pr.local_head = pr.head.clone();
            let source = pr.log_source(1).unwrap();
            let panel = cx.new(|cx| PullRequestPanel {
                host: app.downgrade(),
                workspace: root.clone(),
                focus: cx.focus_handle(),
                document: true,
                details: Default::default(),
                job_log: Default::default(),
                scrolls: Default::default(),
                snapshot: Some(pr),
                requested: None,
                error: None,
                sign_in: Default::default(),
                sync_result: None,
                loading: false,
                shown: 20,
                tab: 0,
                expanded_threads: Default::default(),
                cancel: Arc::new(AtomicBool::new(false)),
                _task: Task::ready(()),
                _subscription: None,
            });
            app.update(cx, |app, cx| {
                app.startup = None;
                app.github_ui.roots.insert(100, root);
                app.github_ui.panels.insert(100, panel.clone());
                app.open_tabs.push(DocumentTab::PullRequest(100));
                app.select_document(DocumentTab::PullRequest(100), window, cx);
            });
            (panel, source)
        });
        let draw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        let install = |panel: &mut PullRequestPanel| {
            let ticket = Arc::new(AtomicBool::new(false));
            panel.job_log.open = Some(OpenLog {
                index: 1,
                source: source.clone(),
                ticket: ticket.clone(),
                state: LogState::Loading,
                _task: Task::ready(()),
            });
            ticket
        };
        cx.simulate_resize(size(px(1400.), px(900.)));
        let ticket = cx.update(|_, cx| {
            panel.update(cx, |panel, cx| {
                let ticket = install(panel);
                cx.notify();
                ticket
            })
        });
        draw(cx);
        assert!(cx.debug_bounds("github-job-log-preview").is_some());
        assert!(cx.debug_bounds("github-job-log-0").is_none());
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                panel.finish_log(
                    &ticket,
                    Ok(Preview {
                        text: "failing test\n".into(),
                        truncated: true,
                    }),
                    window,
                    cx,
                );
                let Some(LogState::Ready {
                    text: Some(text),
                    truncated: true,
                }) = panel.job_log.open.as_ref().map(|open| &open.state)
                else {
                    panic!("missing log")
                };
                assert_eq!(text.read(cx).value().as_str(), "failing test\n");
            })
        });
        draw(cx);
        let button = cx.debug_bounds("github-job-log-1").unwrap().center();
        cx.simulate_mouse_down(button, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(button, MouseButton::Left, Modifiers::default());
        draw(cx);
        assert!(ticket.load(Ordering::Acquire));
        assert!(cx.debug_bounds("github-job-log-preview").is_none());
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                let current = install(panel);
                panel.finish_log(&ticket, Err(anyhow::anyhow!("late failure")), window, cx);
                assert!(matches!(
                    panel.job_log.open.as_ref().unwrap().state,
                    LogState::Loading
                ));
                panel.snapshot.as_mut().unwrap().head = "c".repeat(40);
                panel.finish_log(&current, Err(anyhow::anyhow!("stale revision")), window, cx);
                assert!(panel.log_view(1, cx).is_none());
                assert!(matches!(
                    panel.job_log.open.as_ref().unwrap().state,
                    LogState::Loading
                ));
                panel.reload(cx);
                assert!(current.load(Ordering::Acquire));
                assert!(panel.job_log.open.is_none());
            })
        });
    }
}
