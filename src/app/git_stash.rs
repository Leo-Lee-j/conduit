use super::*;

impl ConduitApp {
    pub(super) fn can_stash_files(&self) -> bool {
        self.can_stage_files()
            && self.git.snapshot.as_ref().is_some_and(|snapshot| {
                snapshot.target.head.is_some()
                    && !snapshot.files.iter().any(git::ChangedFile::conflicted)
            })
            && self
                .git
                .repository
                .as_ref()
                .is_none_or(|repo| repo.integration.is_none())
    }

    pub(super) fn stash_git_files(&mut self, files: Vec<git::ChangedFile>, cx: &mut Context<Self>) {
        if !self.can_stash_files() || files.is_empty() {
            return;
        }
        let Some(path) = self.selected_workspace_path() else {
            return;
        };
        let snapshot = self.git.snapshot.as_ref().unwrap();
        if files
            .iter()
            .any(|file| file.conflicted() || !snapshot.files.contains(file))
        {
            return;
        }
        let operation = git::Operation::Stash {
            files,
            target: snapshot.target.clone(),
        };
        self.start_stash_operation(path, operation, "git.stash.saving", cx);
    }

    fn pop_git_stash(&mut self, workspace: &Path, entry: git::StashEntry, cx: &mut Context<Self>) {
        if self.selected_workspace_path().as_deref() != Some(workspace)
            || !self.can_stash_files()
            || self.git.stash_probe.is_some()
            || self.git.stash_error.is_some()
            || !self
                .git
                .stashes
                .as_ref()
                .is_some_and(|entries| entries.contains(&entry))
        {
            return;
        }
        let operation = git::Operation::StashPop {
            entry,
            target: self.git.snapshot.as_ref().unwrap().target.clone(),
        };
        self.start_stash_operation(workspace.to_path_buf(), operation, "git.stash.popping", cx);
    }

    fn start_stash_operation(
        &mut self,
        path: PathBuf,
        operation: git::Operation,
        message: &'static str,
        cx: &mut Context<Self>,
    ) {
        self.git.auto_stage_after_refresh = false;
        self.git.operation = Some(GitOperation {
            worktree: git::worktree_root(&path),
            probe: git::OperationProbe::start(path.clone(), operation),
            draft: String::new(),
            commit_push: None,
            automatic_stage: false,
            incoming_fetch: false,
        });
        self.git_feedback(path, conduit::i18n::text_static(message), false, cx);
    }

    pub(super) fn refresh_git_stashes(&mut self) {
        self.git.stash_error = None;
        self.git.stash_probe = self.selected_workspace_path().map(git::StashProbe::start);
    }

    pub(super) fn poll_git_stashes(&mut self, cx: &mut Context<Self>) {
        let update =
            self.git
                .stash_probe
                .as_ref()
                .and_then(|probe| match probe.events.try_recv() {
                    Ok(result) => Some((probe.path.clone(), result)),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((
                        probe.path.clone(),
                        Err(conduit::i18n::text("git_ui.git_reader_exited_please_retry")),
                    )),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                });
        let Some((path, result)) = update else {
            return;
        };
        self.git.stash_probe = None;
        if self.selected_workspace_path().as_ref() != Some(&path) {
            return;
        }
        match result {
            Ok(entries) => {
                self.git.stashes = Some(
                    entries
                        .into_iter()
                        .filter(|entry| entry.created_by_user)
                        .collect(),
                );
                self.git.stash_error = None;
            }
            Err(error) => {
                self.git.stash_error = Some(error);
            }
        }
        cx.notify();
    }

    pub(super) fn git_stash_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = sidebar::navigation_content()
            .id("git-stash-panel")
            .debug_selector(|| "git-stash-panel".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap_2()
            .p_2();
        if let Some(error) = self.git.stash_error.as_ref().or(self.git.error.as_ref()) {
            body = body.child(
                div()
                    .text_size(ui_text_size(12.))
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        if self.git.stash_probe.is_some() && self.git.stashes.is_none() {
            return body
                .child(
                    div()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(palette().muted))
                        .child(conduit::i18n::text_static("git.stash.loading")),
                )
                .into_any_element();
        }
        let Some(entries) = &self.git.stashes else {
            return body.into_any_element();
        };
        if entries.is_empty() {
            return body
                .child(
                    v_flex()
                        .id("git-stash-empty")
                        .debug_selector(|| "git-stash-empty".into())
                        .p_3()
                        .gap_2()
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .child(conduit::i18n::text_static("git.stash.empty")),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(11.))
                                .text_color(rgb(palette().muted))
                                .child(conduit::i18n::text_static("git.stash.hint")),
                        ),
                )
                .into_any_element();
        }
        let can_pop = self.can_stash_files()
            && self.git.stash_probe.is_none()
            && self.git.stash_error.is_none();
        for entry in entries {
            let workspace = self.selected_workspace_path().unwrap_or_default();
            let selected = entry.clone();
            let created = chrono::DateTime::from_timestamp(entry.created, 0)
                .map(|date| {
                    date.with_timezone(&chrono::Local)
                        .format("%Y-%m-%d %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            body =
                body.child(
                    v_flex()
                        .id(SharedString::from(format!(
                            "git-stash-entry-{}",
                            entry.reference
                        )))
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .gap_1()
                        .p_2()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .child(
                            h_flex()
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(ui_text_size(12.))
                                        .font_semibold()
                                        .child(entry.reference.clone()),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "git-stash-pop-{}",
                                        entry.reference
                                    )))
                                    .debug_selector({
                                        let reference = entry.reference.clone();
                                        move || format!("git-stash-pop-{reference}")
                                    })
                                    .icon(FullIconName::ArchiveRestore)
                                    .small()
                                    .compact()
                                    .ghost()
                                    .size(px(24.))
                                    .p_0()
                                    .focus_ring(true)
                                    .disabled(!can_pop)
                                    .tooltip(conduit::i18n::text_static("git.stash.pop_hint"))
                                    .accessibility_label(conduit::i18n::format(
                                        "git.stash.pop_label",
                                        &[("name", entry.reference.clone())],
                                    ))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pop_git_stash(&workspace, selected.clone(), cx)
                                    })),
                                ),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(12.))
                                .overflow_hidden()
                                .child(entry.message.clone()),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(10.))
                                .text_color(rgb(palette().muted))
                                .child(created),
                        ),
                );
        }
        body.into_any_element()
    }
}
