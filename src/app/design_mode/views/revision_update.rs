use super::*;
use crate::design::{
    DesignRevision,
    revision_diff::{CodingBaseline, CriterionEdit, FileEdit, RevisionDiff},
};
use std::{rc::Rc, sync::Arc};

#[derive(Clone)]
pub(super) struct UpdateTarget {
    session: u64,
    project: u64,
    before: String,
    after: String,
}

impl UpdateTarget {
    pub(super) fn new(
        session: u64,
        project: u64,
        before: &DesignRevision,
        after: &DesignRevision,
    ) -> Self {
        Self {
            session,
            project,
            before: before.id.clone(),
            after: after.id.clone(),
        }
    }

    // A dialog can outlive its title bar. Never substitute another session or a
    // newly confirmed target for the pair the user actually reviewed.
    fn resolve<'a>(
        &self,
        app: &'a ConduitApp,
    ) -> Option<(&'a DesignProject, CodingBaseline<'a>, &'a DesignRevision)> {
        if app.design_ui.mode != WorkMode::Coding
            || app.selected_session != Some(self.session)
            || app.design_save_pending()
        {
            return None;
        }
        let project = app.store.design.project(self.project)?;
        let baseline = project.coding_baseline(self.session)?;
        let latest = baseline.update?;
        (baseline.revision.id == self.before && latest.id == self.after)
            .then_some((project, baseline, latest))
    }
}

impl ConduitApp {
    pub(super) fn open_coding_revision(
        &mut self,
        session: u64,
        project: u64,
        revision: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.design_ui.mode != WorkMode::Coding
            || self.selected_session != Some(session)
            || !self.select_design_project(project, window, cx)
        {
            return false;
        }
        if let Err(error) = self.store.design.select_revision(project, revision) {
            self.design_ui.error = Some(error);
            cx.notify();
            return false;
        }
        self.persist();
        cx.notify();
        true
    }

    pub(super) fn review_coding_update(
        &self,
        target: &UpdateTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((project, baseline, latest)) = target.resolve(self) else {
            return;
        };
        let diff = Rc::new(RevisionDiff::between(baseline.revision, latest));
        let version = format!("v{}", project.revisions.len());
        let heading = format!("{} · v{} → {}", project.title, baseline.version, version);
        let button_text = format!("{} · {}", label("design.prepare_coding"), version);
        let workspace = conduit::i18n::format(
            "design.handoff_workspace",
            &[(
                "path",
                crate::workspace_files::display_path(&project.workspace),
            )],
        );
        let snapshot = conduit::i18n::format(
            "design.handoff_snapshot",
            &[(
                "path",
                crate::workspace_files::display_path(&latest.snapshot_root),
            )],
        );
        let target = target.clone();
        let host = cx.entity();
        window.open_dialog(cx, move |dialog, window, _| {
            let (host, target, diff) = (host.clone(), target.clone(), diff.clone());
            let (heading, button_text) = (heading.clone(), button_text.clone());
            let (workspace, snapshot) = (workspace.clone(), snapshot.clone());
            dialog
                .title(label("design.compare_revisions"))
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(600.)))
                .content(move |content, window, cx| {
                    let app = host.read(cx);
                    let stale = target.resolve(app).is_none();
                    let disabled = stale
                        || !app.writable
                        || !app.can_enter_mode(WorkMode::Design)
                        || app.composer_save_pending();
                    let (host, target) = (host.clone(), target.clone());
                    content.child(
                        v_flex()
                            .gap_3()
                            .child(div().font_semibold().child(heading.clone()))
                            .child(div().text_xs().child(workspace.clone()))
                            .child(div().text_xs().child(snapshot.clone()))
                            .child(render_diff(diff.clone(), window))
                            .child(div().text_xs().child(label("design.revision_draft_hint")))
                            .when(stale, |view| {
                                view.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(palette().warning_text))
                                        .child(label("design.version_changed")),
                                )
                            })
                            .child(
                                h_flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        Button::new("coding-design-review-close")
                                            .small()
                                            .ghost()
                                            .label(label("search.key_close"))
                                            .on_click(|_, window, cx| window.close_dialog(cx)),
                                    )
                                    .child(
                                        Button::new("coding-design-update-confirm")
                                            .debug_selector(|| {
                                                "coding-design-update-confirm".into()
                                            })
                                            .small()
                                            .primary()
                                            .label(button_text.clone())
                                            .disabled(disabled)
                                            .on_click(move |_, window, cx| {
                                                window.close_dialog(cx);
                                                host.update(cx, |app, cx| {
                                                    app.prepare_coding_update(&target, window, cx)
                                                });
                                            }),
                                    ),
                            ),
                    )
                })
        });
    }

    fn prepare_coding_update(
        &mut self,
        target: &UpdateTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.writable
            || self.composer_save_pending()
            || target.resolve(self).is_none()
            || !self.open_coding_revision(target.session, target.project, &target.after, window, cx)
        {
            return;
        }
        let Some(project) = self.design_project() else {
            return;
        };
        let Some(revision) = project.viewed().cloned() else {
            return;
        };
        self.prepare_design_handoff(project.clone(), revision, window, cx);
    }
}

fn render_diff(diff: Rc<RevisionDiff>, window: &Window) -> Stateful<Div> {
    v_flex()
        .id("coding-design-revision-diff")
        .max_h((window.viewport_size().height - px(240.)).clamp(px(90.), px(480.)))
        .overflow_y_scroll()
        .child(diff_details(&diff))
}

pub(in crate::app::design_mode) fn diff_details(diff: &RevisionDiff) -> Div {
    let mut body = v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap_2()
        .text_sm();
    if diff.is_empty() {
        return body.child(label("design.revision_no_changes"));
    }
    if let Some((before, after)) = &diff.entry {
        body = body.child(
            text_change(
                "design.revision_entry",
                &before.display().to_string(),
                &after.display().to_string(),
            )
            .debug_selector(|| "design-diff-entry".into()),
        );
    }
    if let Some((before, after)) = &diff.title {
        body = body.child(text_change("design.task_title", before, after));
    }
    if let Some((before, after)) = &diff.goal {
        body = body.child(
            text_change("design.revision_goal", before, after)
                .debug_selector(|| "design-diff-goal".into()),
        );
    }
    if !diff.criteria.is_empty() {
        body = body.child(
            div()
                .debug_selector(|| "design-diff-criteria".into())
                .font_semibold()
                .child(label("design.revision_criteria")),
        );
        for edit in &diff.criteria {
            let (added, number, item) = match edit {
                CriterionEdit::Added(number, item) => (true, number, item),
                CriterionEdit::Removed(number, item) => (false, number, item),
            };
            let mark = if item.done { "[x]" } else { "[ ]" };
            body = body.child(change_line(
                added,
                &format!("{number}. {mark} {}", item.text),
            ));
        }
    }
    if !diff.files.is_empty() {
        body = body.child(file_change_list(diff.files.clone()));
    }
    body
}

fn file_change_list(files: Arc<[(PathBuf, FileEdit)]>) -> Div {
    let count = files.len();
    v_flex()
        .gap_1()
        .child(div().font_semibold().child(conduit::i18n::format(
            "git_log.changed_files",
            &[("arg0", count.to_string())],
        )))
        .child(
            uniform_list("coding-design-diff-files", count, move |range, _, _| {
                range
                    .map(|index| {
                        let (path, edit) = &files[index];
                        let (key, color) = match edit {
                            FileEdit::Added => ("git_state.added", palette().git_added_text),
                            FileEdit::Modified => {
                                ("git_state.modified", palette().git_modified_text)
                            }
                            FileEdit::Removed => ("git_state.deleted", palette().git_deleted_text),
                        };
                        let path = path.display().to_string();
                        h_flex()
                            .id(("coding-design-diff-file", index))
                            .h(px(24.))
                            .gap_2()
                            .items_center()
                            .text_xs()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_color(rgb(color))
                                    .child(label(key)),
                            )
                            .child(div().min_w_0().truncate().child(path.clone()))
                            .tooltip(move |window, cx| {
                                gpui_kit::component::tooltip::Tooltip::new(path.clone())
                                    .build(window, cx)
                            })
                    })
                    .collect::<Vec<_>>()
            })
            .h(px(24. * count.min(8) as f32))
            .flex_shrink_0()
            .w_full(),
        )
}

pub(in crate::app::design_mode) fn text_change(
    key: &'static str,
    before: &str,
    after: &str,
) -> Div {
    v_flex()
        .gap_1()
        .flex_shrink_0()
        .child(div().font_semibold().child(label(key)))
        .child(change_line(false, before))
        .child(change_line(true, after))
}

fn change_line(added: bool, text: &str) -> Div {
    let (sign, color) = if added {
        ("+", palette().diff_add_text)
    } else {
        ("−", palette().diff_remove_text)
    };
    h_flex()
        .gap_2()
        .items_start()
        .flex_shrink_0()
        .text_color(rgb(color))
        .child(div().flex_shrink_0().child(sign))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .child(if text.is_empty() { "—" } else { text }.to_owned()),
        )
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "revision_update_tests.rs"]
mod tests;
