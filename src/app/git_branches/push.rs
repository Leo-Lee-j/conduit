use super::*;

pub(super) struct PushReview {
    workspace: PathBuf,
    request: git::BranchRequest,
    target: (String, String),
    preview: Option<git::PushPreview>,
    selected: Option<String>,
    details: Option<git::CommitDetails>,
    error: Option<String>,
    cancel: Arc<AtomicBool>,
    details_cancel: Arc<AtomicBool>,
    loading: bool,
}

impl Drop for PushReview {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.details_cancel.store(true, Ordering::Relaxed);
    }
}

impl PushReview {
    pub(super) fn new(workspace: PathBuf, request: git::BranchRequest) -> Self {
        Self {
            workspace,
            request,
            target: Default::default(),
            preview: None,
            selected: None,
            details: None,
            error: None,
            cancel: Arc::new(AtomicBool::new(false)),
            details_cancel: Arc::new(AtomicBool::new(false)),
            loading: true,
        }
    }

    pub(super) fn ready(&self, remote: &str, destination: &str) -> bool {
        !self.loading
            && self.preview.is_some()
            && self.target.0 == remote
            && self.target.1 == destination
    }

    pub(super) fn reload(&mut self, remote: String, destination: String, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.details_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.target = (remote.clone(), destination.clone());
        self.loading = true;
        self.preview = None;
        self.selected = None;
        self.details = None;
        self.error = None;
        let workspace = self.workspace.clone();
        let request = self.request.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let ticket = cancel.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    git::load_push_preview(&workspace, &request, &remote, &destination, &cancel)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if ticket.load(Ordering::Relaxed) {
                    return;
                }
                this.loading = false;
                match result {
                    Ok(preview) => {
                        let selected = preview.commits.first().map(|(oid, _)| oid.clone());
                        this.preview = Some(preview);
                        if let Some(oid) = selected {
                            this.select(oid, cx);
                        }
                    }
                    Err(error) => this.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select(&mut self, oid: String, cx: &mut Context<Self>) {
        self.details_cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.details_cancel = cancel.clone();
        self.selected = Some(oid.clone());
        self.details = None;
        self.error = None;
        let workspace = self.workspace.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let ticket = cancel.clone();
            let result = cx
                .background_executor()
                .spawn(async move { git::load_commit_details(&workspace, &oid, &cancel) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if ticket.load(Ordering::Relaxed) {
                    return;
                }
                match result {
                    Ok(details) => this.details = Some(details),
                    Err(error) => this.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for PushReview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = (f32::from(window.viewport_size().height) - 390.).clamp(100., 420.);
        let mut body = v_flex()
            .id("push-review")
            .debug_selector(|| "push-review".into())
            .w_full()
            .gap_2()
            .min_w_0();
        if self.loading {
            return body.child(
                div()
                    .h(px(height))
                    .child(conduit::i18n::text_static("git_log.loading_commits")),
            );
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        let Some(preview) = &self.preview else {
            return body;
        };
        body = body.child(div().text_color(rgb(palette().muted)).child(
            conduit::i18n::text_static(if preview.target_known {
                "git_push.local_snapshot"
            } else {
                "git_push.unknown_target"
            }),
        ));
        let mut commits = v_flex()
            .id("push-commits")
            .debug_selector(|| "push-commits".into())
            .w(relative(0.44))
            .h_full()
            .min_w_0()
            .overflow_y_scroll()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(rgb(palette().border))
            .rounded_md();
        if preview.commits.is_empty() {
            commits = commits.child(conduit::i18n::text_static("git_push.up_to_date"));
        }
        for (index, (oid, subject)) in preview.commits.iter().enumerate() {
            let selected = self.selected.as_ref() == Some(oid);
            let oid = oid.clone();
            commits = commits.child(
                div()
                    .id(("push-commit", index))
                    .debug_selector(move || format!("push-commit-{index}"))
                    .flex_shrink_0()
                    .min_w_0()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(selected, |row| row.bg(rgb(palette().surface_hover)))
                    .hover(|row| row.bg(rgb(palette().surface_hover)))
                    .child(div().truncate().child(subject.clone()))
                    .child(
                        div()
                            .text_size(ui_text_size(11.))
                            .text_color(rgb(palette().muted))
                            .child(oid.chars().take(10).collect::<String>()),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.select(oid.clone(), cx))),
            );
        }
        if preview.has_more {
            commits = commits.child(conduit::i18n::text_static("git_push.more_commits"));
        }
        let mut details = v_flex().flex_1().min_w_0().h_full().gap_2();
        if let Some(commit) = &self.details {
            let files = v_flex()
                .id("push-files")
                .debug_selector(|| "push-files".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_2()
                .border_1()
                .border_color(rgb(palette().border))
                .rounded_md()
                .child(conduit::i18n::format(
                    "git_push.file_count",
                    &[("count", commit.files.len().to_string())],
                ))
                .children(commit.files.iter().map(|file| {
                    div()
                        .flex_shrink_0()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(git_change_color(file.kind())))
                        .child(format!("{}  {}", file.index, file.path))
                }));
            details = details.child(files).child(
                div()
                    .id("push-message")
                    .debug_selector(|| "push-message".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_2()
                    .border_1()
                    .border_color(rgb(palette().border))
                    .rounded_md()
                    .child(commit.message.clone()),
            );
        } else if !preview.commits.is_empty() && self.error.is_none() {
            details = details.child(conduit::i18n::text_static("git_log.loading_commits"));
        }
        body.child(
            h_flex()
                .w_full()
                .h(px(height))
                .min_w_0()
                .items_stretch()
                .gap_2()
                .child(commits)
                .child(details),
        )
    }
}
