//! Compare the currently configured artwork and task with the selected immutable revision.
use super::*;
use crate::{
    design::{RequirementSnapshot, revision_diff::RevisionDiff},
    workflow::Workflow,
    workspace_files::display_path,
};
use std::rc::Rc;

pub(super) fn live_requirements(
    project: &DesignProject,
    workflow: &Workflow,
) -> Option<RequirementSnapshot> {
    workflow
        .tasks
        .iter()
        .find(|task| {
            task.id == project.task_id
                && !task.archived
                && startup::same_workspace(&task.workspace, &project.workspace)
        })
        .map(RequirementSnapshot::from)
}

#[derive(PartialEq, Eq)]
struct WorkingCopy {
    project: u64,
    task: u64,
    revision: String,
    root: PathBuf,
    entry: PathBuf,
    requirements: RequirementSnapshot,
}

impl WorkingCopy {
    fn selected(project: &DesignProject, workflow: &Workflow) -> Option<Self> {
        let revision = project.viewed()?;
        if revision.task_id != project.task_id
            || !startup::same_workspace(&revision.workspace, &project.workspace)
        {
            return None;
        }
        Some(Self {
            project: project.id,
            task: project.task_id,
            revision: revision.id.clone(),
            root: project.source_root.clone()?,
            entry: project.entry.clone()?,
            requirements: live_requirements(project, workflow)?,
        })
    }
}

impl ConduitApp {
    pub(super) fn check_design_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.design_ui.mode != WorkMode::Design
            || self.design_ui.busy
            || self.design_save_pending()
            || self.closing
            || window.has_active_dialog(cx)
        {
            return;
        }
        let Some(project) = self.design_project() else {
            return;
        };
        let Some((version, revision)) = project
            .revisions
            .iter()
            .enumerate()
            .find(|(_, r)| Some(&r.id) == project.viewed_revision.as_ref())
        else {
            return;
        };
        let Some(copy) = WorkingCopy::selected(project, &self.store.workflow) else {
            self.design_ui.notice = None;
            self.design_ui.error = Some(label("design.source_unavailable").into());
            cx.notify();
            return;
        };
        let revision = revision.clone();
        let original_root = revision.source_root.clone();
        let epoch = self.design_ui.view_epoch;
        self.design_ui.busy = true;
        self.design_ui.error = None;
        self.design_ui.notice = None;
        let worker = cx.background_executor().spawn(async move {
            let result = crate::design::working_copy_diff(
                &revision,
                &copy.root,
                &copy.entry,
                &copy.requirements,
            );
            (copy, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (copy, result) = worker.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.design_ui.busy = false;
                if !app.closing
                    && app.design_ui.mode == WorkMode::Design
                    && app.design_ui.view_epoch == epoch
                    && !window.has_active_dialog(cx)
                    && app
                        .design_project()
                        .and_then(|p| WorkingCopy::selected(p, &app.store.workflow))
                        .as_ref()
                        == Some(&copy)
                {
                    let moved = !startup::same_workspace(&original_root, &copy.root);
                    match result {
                        Ok(diff) if diff.is_empty() && !moved => {
                            app.design_ui.notice = Some(label("design.no_changes").into())
                        }
                        Ok(diff) => app.show_working_copy_diff(
                            version + 1,
                            &copy.root,
                            moved.then_some(original_root.as_path()),
                            diff,
                            window,
                            cx,
                        ),
                        Err(error) => app.design_ui.error = Some(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn show_working_copy_diff(
        &self,
        version: usize,
        root: &Path,
        old_root: Option<&Path>,
        diff: RevisionDiff,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use views::revision_update::{diff_details, text_change};
        let diff = Rc::new(diff);
        let current = display_path(root);
        let original = old_root.map(display_path);
        let title = conduit::i18n::format(
            "design.compare_working_copy",
            &[("version", format!("v{version}"))],
        );
        if let Some(preview) = &self.design_ui.preview {
            preview.visible(false);
        }
        window.open_dialog(cx, move |dialog, window, _| {
            let directory = match &original {
                Some(before) => text_change("design.source_directory", before, &current)
                    .debug_selector(|| "design-diff-root".into()),
                None => div().text_xs().child(current.clone()),
            };
            dialog
                .title(title.clone())
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(600.)))
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .flex_shrink_0()
                        .gap_3()
                        .child(directory)
                        .child(diff_details(&diff)),
                )
                .footer(
                    h_flex().justify_end().child(
                        Button::new("design-source-close")
                            .debug_selector(|| "design-source-close".into())
                            .small()
                            .label(label("search.key_close"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                )
        });
    }
}
