//! Review a frozen draft before sending a single create request.
use super::*;
use crate::github::create::{self, Created, Draft, Review, Source};
use crate::github::write::WriteError;

#[cfg(all(test, feature = "ui-tests"))]
mod tests;

fn writable(host: &WeakEntity<ConduitApp>, workspace: &Path, cx: &App) -> bool {
    host.upgrade().is_some_and(|host| {
        let app = host.read(cx);
        app.writable
            && !app.closing
            && app.selected_workspace_path().as_deref() == Some(workspace)
            && app.store.workspaces.iter().any(|w| w.path == workspace)
    })
}

impl RequestSidebar {
    pub(super) fn create_button(&self, cx: &mut Context<Self>) -> Button {
        let title = label(if self.forge == Some(Forge::Gitlab) {
            "github.create_mr"
        } else {
            "github.create_pr"
        });
        Button::new("request-create")
            .debug_selector(|| "request-create".into())
            .small()
            .compact()
            .ghost()
            .icon(FullIconName::Plus)
            .tooltip(title)
            .accessibility_label(title)
            .disabled(
                self.loading || self.forge.is_none() || !writable(&self.host, &self.workspace, cx),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                let Some(forge) = this.forge else { return };
                if this.loading || !writable(&this.host, &this.workspace, cx) {
                    return;
                }
                let Some(host) = this.host.upgrade() else {
                    return;
                };
                let sidebar = cx.weak_entity();
                let panel = cx.new(|cx| {
                    let mut form =
                        Form::new(&host, sidebar, this.workspace.clone(), forge, window, cx);
                    form.load(window, cx);
                    form
                });
                window.open_dialog(cx, move |dialog, window, cx| {
                    let panel = panel.clone();
                    let dismiss = panel.clone();
                    let sending = panel.read(cx).sending;
                    dialog
                        .title(title)
                        .overlay_closable(false)
                        .keyboard(!sending)
                        .close_button(!sending)
                        .on_cancel(move |_, _, cx| {
                            dismiss.update(cx, |form, cx| form.can_close(cx))
                        })
                        .w(px(
                            (f32::from(window.viewport_size().width) - 48.).clamp(0., 620.)
                        ))
                        .content(move |body, _, _| body.child(panel.clone()))
                });
            }))
    }
}

struct Form {
    host: WeakEntity<ConduitApp>,
    sidebar: WeakEntity<RequestSidebar>,
    workspace: PathBuf,
    forge: Forge,
    source: Option<Source>,
    base: Entity<InputState>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    review: Option<Review>,
    created: Option<Created>,
    error: Option<String>,
    busy: bool,
    sending: bool,
    uncertain: bool,
    discard: bool,
    cancel: Arc<AtomicBool>,
    _task: Task<()>,
    _subscription: Subscription,
}

impl Drop for Form {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Form {
    fn new(
        host: &Entity<ConduitApp>,
        sidebar: WeakEntity<RequestSidebar>,
        workspace: PathBuf,
        forge: Forge,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            host: host.downgrade(),
            sidebar,
            workspace,
            forge,
            source: None,
            base: cx.new(|cx| InputState::new(window, cx)),
            title: cx.new(|cx| InputState::new(window, cx)),
            body: cx.new(|cx| TextareaState::new(window, cx)),
            review: None,
            created: None,
            error: None,
            busy: false,
            sending: false,
            uncertain: false,
            discard: false,
            cancel: Arc::new(AtomicBool::new(false)),
            _task: Task::ready(()),
            _subscription: cx.observe(host, |_, _, cx| cx.notify()),
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        self.error = None;
        let workspace = self.workspace.clone();
        let forge = self.forge;
        let cancel = self.cancel.clone();
        self._task = cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { create::load(&workspace, forge, &cancel) })
                .await;
            let _ = this.update_in(cx, |form, window, cx| {
                form.busy = false;
                match result {
                    Ok(source) => {
                        form.base.update(cx, |input, cx| {
                            input.set_value(source.default_branch.clone(), window, cx)
                        });
                        form.source = Some(source);
                    }
                    Err(error) => form.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn draft(&self, cx: &App) -> Draft {
        Draft {
            base: self.base.read(cx).value().to_string(),
            title: self.title.read(cx).value().trim().into(),
            body: self.body.read(cx).value().to_string(),
        }
    }

    fn can_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.sending {
            return false;
        }
        if self.created.is_none()
            && (!self.title.read(cx).value().is_empty()
                || !self.body.read(cx).value().is_empty()
                || self.source.as_ref().is_some_and(|source| {
                    self.base.read(cx).value().as_str() != source.default_branch
                }))
        {
            self.discard = true;
            cx.notify();
            return false;
        }
        true
    }

    fn ready(&self, cx: &App) -> bool {
        !self.busy
            && !self.discard
            && !self.uncertain
            && self.created.is_none()
            && writable(&self.host, &self.workspace, cx)
    }

    fn preview(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) || self.review.is_some() {
            return;
        }
        let Some(source) = self.source.clone() else {
            return;
        };
        let draft = self.draft(cx);
        if let Err(error) = draft.validate(&source) {
            self.error = Some(error.to_string());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        let workspace = self.workspace.clone();
        let cancel = self.cancel.clone();
        self._task = cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { create::review(&workspace, &source, &draft, &cancel) })
                .await;
            let _ = this.update(cx, |form, cx| {
                form.busy = false;
                match result {
                    Ok(review) if review.draft == form.draft(cx) => form.review = Some(review),
                    Ok(_) => (),
                    Err(error) => form.error = Some(format!("{error:#}")),
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if !self.ready(cx) {
            return;
        }
        let Some(review) = self.review.clone() else {
            return;
        };
        if review.draft != self.draft(cx) {
            self.review = None;
            cx.notify();
            return;
        }
        self.busy = true;
        self.sending = true;
        self.error = None;
        let workspace = self.workspace.clone();
        let cancel = self.cancel.clone();
        self._task = cx.spawn(async move |this, cx| {
            let root = workspace.clone();
            let ticket = cancel.clone();
            let expected = review.clone();
            let check = cx
                .background_executor()
                .spawn(async move { create::recheck(&root, &expected, &ticket) })
                .await;
            let result = match check {
                Err(error) => Err(WriteError {
                    message: format!("{error:#}"),
                    uncertain: false,
                }),
                Ok(()) => {
                    let allowed = this
                        .update(cx, |form, cx| {
                            form.sending
                                && form.review.as_ref() == Some(&review)
                                && writable(&form.host, &form.workspace, cx)
                        })
                        .unwrap_or(false);
                    if allowed {
                        cx.background_executor()
                            .spawn(async move { create::perform(&workspace, review, &cancel) })
                            .await
                    } else {
                        Err(WriteError {
                            message: label("github.write_unavailable").into(),
                            uncertain: false,
                        })
                    }
                }
            };
            let _ = this.update(cx, |form, cx| form.finish(result, cx));
        });
        cx.notify();
    }

    fn finish(&mut self, result: Result<Created, WriteError>, cx: &mut Context<Self>) {
        self.sending = false;
        self.busy = false;
        match result {
            Ok(created) => {
                self.created = Some(created);
                let _ = self
                    .sidebar
                    .update(cx, |sidebar, cx| sidebar.reload(None, cx));
            }
            Err(error) => {
                self.error = Some(error.message);
                self.uncertain = error.uncertain;
                if !self.uncertain {
                    self.review = None;
                }
            }
        }
        cx.notify();
    }
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let locked = self.busy || self.review.is_some() || self.discard;
        let mut content = v_flex()
            .id("request-create-form")
            .debug_selector(|| "request-create-form".into())
            .gap_2()
            .w_full()
            .min_w_0()
            .text_size(ui_text_size(13.))
            .max_h(px(
                (f32::from(window.viewport_size().height) - 240.).max(100.)
            ))
            .overflow_y_scroll();
        if let Some(source) = &self.source {
            content =
                content
                    .child(format!(
                        "{} · {}/{}",
                        self.forge.name(),
                        source.target.host,
                        source.target.project
                    ))
                    .child(format!(
                        "{}   {}   ·   {}",
                        label("github.create_source"),
                        source.branch,
                        &source.head[..12]
                    ))
                    .child(label("github.create_base"))
                    .child(
                        Input::new(&self.base)
                            .aria_label(label("github.create_base"))
                            .readonly(locked),
                    )
                    .when_some(self.review.as_ref(), |body, review| {
                        body.child(div().text_color(rgb(palette().activity_running)).child(
                            format!(
                                "{} → {} · {}",
                                source.branch,
                                review.draft.base,
                                &review.base_sha[..12]
                            ),
                        ))
                    })
                    .child(label("github.create_title"))
                    .child(
                        Input::new(&self.title)
                            .aria_label(label("github.create_title"))
                            .readonly(locked),
                    )
                    .child(label("github.create_body"))
                    .child(
                        Textarea::new(&self.body)
                            .aria_label(label("github.create_body"))
                            .h(px(116.))
                            .readonly(locked),
                    )
                    .child(
                        div()
                            .text_color(rgb(palette().muted))
                            .text_size(ui_text_size(12.))
                            .child(label(match self.forge {
                                Forge::Github => "github.create_github_hint",
                                Forge::Gitlab => "github.create_gitlab_hint",
                            })),
                    );
        }
        if let Some(error) = &self.error {
            content = content.child(
                div()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        let mut actions = h_flex().gap_2().flex_wrap().justify_end();
        if self.discard {
            return v_flex().gap_3().child(label("github.discard_hint")).child(
                actions
                    .child(
                        Button::new("request-keep")
                            .label(label("github.keep_editing"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.discard = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("request-discard")
                            .label(label("github.discard"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.discard && !this.sending {
                                    window.close_dialog(cx);
                                }
                            })),
                    ),
            );
        }
        actions = actions.child(
            Button::new("request-cancel")
                .small()
                .ghost()
                .label(label(if self.created.is_some() {
                    "git_ui.close"
                } else {
                    "github.cancel"
                }))
                .disabled(self.sending)
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.can_close(cx) {
                        window.close_dialog(cx);
                    }
                })),
        );
        if let Some(created) = &self.created {
            let number = created.number;
            let url = created.url.clone();
            content = v_flex()
                .id("request-created")
                .gap_2()
                .max_h(px(140.))
                .overflow_y_scroll()
                .child(format!(
                    "{} · {}",
                    label("github.create_success"),
                    self.forge.request_name(number)
                ))
                .child(url.clone());
            actions = actions.child(
                Button::new("request-open-created")
                    .small()
                    .primary()
                    .label(label("github.open_pr"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(host) = this.host.upgrade() {
                            host.update(cx, |app, cx| {
                                if app.selected_workspace_path().as_ref() == Some(&this.workspace) {
                                    window.close_dialog(cx);
                                    app.open_github_request(
                                        Some((this.forge, number, url.clone())),
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }
                    })),
            );
        } else if self.uncertain {
            actions = actions.child(
                div()
                    .text_color(rgb(palette().warning_text))
                    .child(label("github.write_uncertain")),
            );
        } else {
            if !writable(&self.host, &self.workspace, cx) {
                content = content.child(
                    div()
                        .text_color(rgb(palette().warning_text))
                        .child(label("github.write_unavailable")),
                );
            }
            if self.review.is_some() {
                actions = actions.child(
                    Button::new("request-edit")
                        .small()
                        .label(label("github.keep_editing"))
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.ready(cx) {
                                this.review = None;
                                cx.notify();
                            }
                        })),
                );
            }
            let confirm = self.review.is_some();
            actions = actions.child(
                Button::new("request-next")
                    .debug_selector(|| "request-next".into())
                    .small()
                    .primary()
                    .label(label(if self.sending {
                        "github.sending"
                    } else if self.busy {
                        "github.loading"
                    } else if self.source.is_none() {
                        "github.refresh"
                    } else if confirm {
                        "github.create_confirm"
                    } else {
                        "github.create_review"
                    }))
                    .disabled(!self.ready(cx))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.ready(cx) {
                            return;
                        }
                        if this.source.is_none() {
                            this.load(window, cx);
                        } else if confirm {
                            this.confirm(cx);
                        } else {
                            this.preview(cx);
                        }
                    })),
            );
        }
        v_flex().gap_3().child(content).child(actions)
    }
}
