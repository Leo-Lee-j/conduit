use super::*;
use gpui_kit::component::skeleton::Skeleton;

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

    fn open_file(&self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(details) = &self.details else {
            return;
        };
        let Some(file) = details.files.get(index).cloned() else {
            return;
        };
        let request = git::CommitDiffRequest {
            oid: details.oid.clone(),
            parent: details.parent.clone(),
        };
        let viewer = cx
            .new(|cx| GitDiffDialog::new_commit(self.workspace.clone(), file, request, window, cx));
        window.open_dialog(cx, move |dialog, window, _| {
            let viewport = window.viewport_size();
            let width = (f32::from(viewport.width) - 48.).clamp(320., 1360.);
            let height = (f32::from(viewport.height) - 72.).clamp(240., 880.);
            let viewer = viewer.clone();
            dialog
                .w(px(width))
                .p_0()
                .gap_0()
                .close_button(false)
                .content(move |content, _, _| {
                    content.child(div().w_full().h(px(height)).child(viewer.clone()))
                })
        });
    }
}

fn skeleton(id: &'static str) -> impl IntoElement {
    v_flex()
        .id(id)
        .debug_selector(move || id.into())
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_hidden()
        .gap_3()
        .children([0.75, 0.55, 0.85, 0.65, 0.45].map(|width| {
            Skeleton::new()
                .w(relative(width))
                .h(px(12.))
                .flex_shrink_0()
                .rounded_sm()
        }))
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
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        body = body.child(
            div()
                .min_h(px(20.))
                .line_height(px(20.))
                .text_color(rgb(palette().muted))
                .when_some(self.preview.as_ref(), |hint, preview| {
                    hint.child(conduit::i18n::text_static(if preview.target_known {
                        "git_push.local_snapshot"
                    } else {
                        "git_push.unknown_target"
                    }))
                }),
        );
        let mut commits = v_flex()
            .id("push-commits")
            .debug_selector(|| "push-commits".into())
            .w(relative(0.44))
            .h_full()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(rgb(palette().border))
            .rounded_md();
        if self.loading {
            commits = commits.child(skeleton("push-commits-skeleton"));
        } else if self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.commits.is_empty())
        {
            commits = commits.child(conduit::i18n::text_static("git_push.up_to_date"));
        }
        for (index, (oid, subject)) in self
            .preview
            .iter()
            .flat_map(|preview| &preview.commits)
            .enumerate()
        {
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
        if self
            .preview
            .as_ref()
            .is_some_and(|preview| preview.has_more)
        {
            commits = commits.child(conduit::i18n::text_static("git_push.more_commits"));
        }
        let mut files = v_flex()
            .id("push-files")
            .debug_selector(|| "push-files".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .border_1()
            .border_color(rgb(palette().border))
            .rounded_md();
        let mut message = div()
            .id("push-message")
            .debug_selector(|| "push-message".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .border_1()
            .border_color(rgb(palette().border))
            .rounded_md();
        if let Some(commit) = &self.details {
            files = files
                .child(conduit::i18n::format(
                    "git_push.file_count",
                    &[("count", commit.files.len().to_string())],
                ))
                .children(commit.files.iter().enumerate().map(|(index, file)| {
                    div()
                        .id(("push-file", index))
                        .debug_selector(move || format!("push-file-{index}"))
                        .flex_shrink_0()
                        .min_w_0()
                        .truncate()
                        .cursor_pointer()
                        .hover(|row| row.bg(rgb(palette().surface_hover)))
                        .text_color(rgb(git_change_color(file.kind())))
                        .child(format!("{}  {}", file.index, file.path))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() == 2 || matches!(event, ClickEvent::Keyboard(_))
                            {
                                this.open_file(index, window, cx);
                            }
                        }))
                }));
            message = message.child(commit.message.clone());
        } else if self.loading || (self.selected.is_some() && self.error.is_none()) {
            files = files.child(skeleton("push-files-skeleton"));
            message = message.child(skeleton("push-message-skeleton"));
        }
        let details = v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .gap_2()
            .child(files)
            .child(message);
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
