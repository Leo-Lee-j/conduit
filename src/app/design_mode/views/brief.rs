//! Read the requirements attached to the selected working copy or confirmed revision.
use super::*;
use crate::{design::RequirementSnapshot, workflow::Workflow};
use gpui_kit::component::checkbox::Checkbox;

struct Brief {
    requirements: RequirementSnapshot,
    version: Option<usize>,
}

impl Brief {
    fn for_project(project: &DesignProject, workflow: &Workflow) -> Option<Self> {
        let Some(id) = &project.viewed_revision else {
            return Some(Self {
                requirements: working_copy::live_requirements(project, workflow)?,
                version: None,
            });
        };
        let (index, revision) = project
            .revisions
            .iter()
            .enumerate()
            .find(|(_, r)| &r.id == id)?;
        if revision.task_id != project.task_id
            || !startup::same_workspace(&revision.workspace, &project.workspace)
        {
            return None;
        }
        Some(Self {
            requirements: revision.requirements.clone(),
            version: Some(index + 1),
        })
    }
}

impl ConduitApp {
    /// Non-modal brief beside the canvas; follows the working copy or viewed revision.
    pub(in crate::app::design_mode) fn render_brief_panel(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.design_ui.brief_panel_visible {
            return None;
        }
        let brief = Brief::for_project(self.design_project()?, &self.store.workflow)?;
        let done = brief
            .requirements
            .criteria
            .iter()
            .filter(|c| c.done)
            .count();
        let total = brief.requirements.criteria.len();
        let version = brief.version.map_or_else(
            || label("design.working_copy").to_owned(),
            |n| format!("v{n}"),
        );
        Some(
            v_flex()
                .id("design-brief-panel")
                .debug_selector(|| "design-brief-panel".into())
                .size_full()
                .min_w_0()
                .min_h_0()
                .bg(rgb(palette().canvas))
                .child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(rgb(palette().border))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .font_semibold()
                                .child(format!("{} · {version}", label("design.brief"))),
                        )
                        .when(total > 0, |row| {
                            row.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette().muted))
                                    .child(format!("{done}/{total}")),
                            )
                        })
                        .child(
                            Button::new("design-brief-panel-close")
                                .small()
                                .ghost()
                                .icon(IconName::Close)
                                .accessibility_label(label("design.hide_brief_panel"))
                                .tooltip(label("design.hide_brief_panel"))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.design_ui.brief_panel_visible = false;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .id("design-brief-panel-body")
                        .flex_1()
                        .min_h_0()
                        .p_3()
                        .overflow_y_scroll()
                        .child(requirements_body(&brief.requirements)),
                )
                .into_any_element(),
        )
    }

    pub(super) fn open_design_brief(
        &self,
        project_id: u64,
        revision: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.design_ui.mode != WorkMode::Design || self.closing || window.has_active_dialog(cx) {
            return;
        }
        let Some(project) = self
            .design_project()
            .filter(|p| p.id == project_id && p.viewed_revision.as_deref() == revision)
        else {
            return;
        };
        let Some(brief) = Brief::for_project(project, &self.store.workflow) else {
            return;
        };
        if let Some(preview) = &self.design_ui.preview {
            preview.visible(false);
        }
        let version = brief.version.map_or_else(
            || label("design.working_copy").to_owned(),
            |n| format!("v{n}"),
        );
        let title = format!("{} · {version}", label("design.brief"));
        let brief = std::rc::Rc::new(brief);
        window.open_dialog(cx, move |dialog, window, _| {
            let brief = brief.clone();
            dialog
                .title(title.clone())
                .w((window.viewport_size().width - px(48.)).clamp(px(0.), px(560.)))
                .content(move |content, window, _| {
                    content.child(
                        v_flex()
                            .id("design-brief-content")
                            .debug_selector(|| "design-brief-content".into())
                            .gap_3()
                            .max_h(
                                (window.viewport_size().height - px(190.)).clamp(px(90.), px(520.)),
                            )
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_semibold()
                                    .child(brief.requirements.title.clone()),
                            )
                            .child(requirements_body(&brief.requirements)),
                    )
                })
        });
    }
}

pub(in crate::app::design_mode) fn requirements_body(requirements: &RequirementSnapshot) -> Div {
    let muted = || div().text_sm().text_color(rgb(palette().muted));
    let heading = |key| div().text_sm().font_semibold().child(label(key));
    let mut body = v_flex()
        .w_full()
        .min_w_0()
        .flex_shrink_0()
        .gap_2()
        .child(heading("design.revision_goal"))
        .child(if requirements.goal.trim().is_empty() {
            muted().child(label("design.brief_no_goal"))
        } else {
            div()
                .text_sm()
                .whitespace_normal()
                .child(requirements.goal.clone())
        })
        .child(heading("design.revision_criteria"));
    if requirements.criteria.is_empty() {
        return body.child(muted().child(label("design.brief_no_criteria")));
    }
    for (index, item) in requirements.criteria.iter().enumerate() {
        body = body.child(
            Checkbox::new(("design-brief-criterion", index))
                .label(item.text.clone())
                .checked(item.done)
                .disabled(true),
        );
    }
    body
}

#[cfg(all(test, feature = "ui-tests"))]
#[path = "brief_tests.rs"]
mod tests;
