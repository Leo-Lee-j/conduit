use super::*;

impl ConduitApp {
    pub(super) fn render_mode_home(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let narrow = window.viewport_size().width < px(700.);
        let mut projects = v_flex().w_full().min_w_0();
        for project in self.store.design.projects.iter().rev().take(8) {
            let id = project.id;
            let path = crate::workspace_files::display_path(&project.workspace);
            projects = projects.child(
                home_row(
                    format!("recent-design-{id}"),
                    &project.title,
                    &path,
                    WorkMode::Design,
                )
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.select_design_project(id, window, cx);
                })),
            );
        }
        for (index, workspace) in self.store.workspaces.iter().enumerate().take(5) {
            let path = workspace.path.clone();
            let full = crate::workspace_files::display_path(&path);
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(&full);
            projects = projects.child(
                home_row(
                    format!("recent-workspace-{index}"),
                    name,
                    &full,
                    WorkMode::Coding,
                )
                .on_click(cx.listener(move |app, _, window, cx| {
                    let session = app.recent_coding_session(&path);
                    app.enter_coding_target(&path, session, window, cx);
                })),
            );
        }
        let empty = self.store.design.projects.is_empty() && self.store.workspaces.is_empty();
        let mut add_workspace = Some(
            Button::new("home-add-workspace")
                .debug_selector(|| "home-add-workspace".into())
                .icon(FullIconName::FolderPlus)
                .label(label("design.add_workspace"))
                .disabled(!self.writable || self.closing)
                .on_click(cx.listener(Self::add_workspace)),
        );
        if empty {
            projects = projects.child(
                v_flex()
                    .items_start()
                    .gap_3()
                    .px_4()
                    .py_5()
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(palette().muted))
                            .child(label("design.home_empty")),
                    )
                    .child(add_workspace.take().unwrap().primary()),
            );
        }
        let launches = if narrow { v_flex() } else { h_flex() }
            .w_full()
            .gap_3()
            .child(self.mode_launch(WorkMode::Design, cx))
            .child(self.mode_launch(WorkMode::Coding, cx));
        let recent = v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_semibold()
                            .text_size(ui_text_size(17.))
                            .child(label("design.recent")),
                    )
                    .when_some(add_workspace, |row, button| {
                        row.child(button.small().ghost())
                    }),
            )
            .child(projects.border_y_1().border_color(rgb(palette().border)));
        let remember = gpui_kit::component::checkbox::Checkbox::new("remember-mode")
            .label(label("design.remember_mode"))
            .checked(self.store.ui.remember_work_mode)
            .disabled(!self.writable)
            .on_click(cx.listener(|app, checked: &bool, _, cx| {
                app.store.ui.remember_work_mode = *checked;
                app.persist();
                cx.notify();
            }));
        v_flex()
            .id("mode-home-page")
            .debug_selector(|| "mode-home-page".into())
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .items_center()
            .px_6()
            .py_8()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(880.))
                    .gap_6()
                    .child(
                        v_flex()
                            .gap_3()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_size(ui_text_size(28.))
                                    .child(label("design.home_title")),
                            )
                            .child(launches),
                    )
                    .when_some(self.design_ui.home_reason, |body, reason| {
                        body.child(
                            div()
                                .debug_selector(|| "home-mode-error".into())
                                .text_color(rgb(palette().danger_text))
                                .child(label(reason)),
                        )
                    })
                    .child(self.sidebar_active_tasks(cx))
                    .child(recent)
                    .child(h_flex().child(remember)),
            )
            .into_any_element()
    }

    fn mode_launch(&self, mode: WorkMode, cx: &mut Context<Self>) -> Button {
        let (id, name, description) = if mode == WorkMode::Design {
            ("design-card", "Design", "design.mode_hint")
        } else {
            ("coding-card", "Coding", "design.coding_hint")
        };
        Button::new(id)
            .debug_selector(move || id.into())
            .ghost()
            .accessibility_label(name)
            .flex_1()
            .min_w(px(230.))
            .h(px(116.))
            .px_4()
            .rounded(px(10.))
            .border_1()
            .border_color(rgb(palette().border))
            .bg(rgb(palette().surface))
            .child(
                h_flex()
                    .size_full()
                    .min_w_0()
                    .items_center()
                    .gap_3()
                    .child(mode_preview(mode))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_size(ui_text_size(22.))
                                    .child(name),
                            )
                            .child(
                                div()
                                    .whitespace_normal()
                                    .text_sm()
                                    .text_color(rgb(palette().muted))
                                    .child(label(description)),
                            ),
                    )
                    .child(
                        Icon::new(FullIconName::ArrowUpRight)
                            .small()
                            .text_color(rgb(palette().muted)),
                    ),
            )
            .on_click(cx.listener(move |app, _, window, cx| app.set_work_mode(mode, window, cx)))
    }
}

// Small native illustrations echo the two work areas: a responsive page and a terminal.
fn mode_preview(mode: WorkMode) -> Div {
    let p = palette();
    let design = mode == WorkMode::Design;
    let (accent, ground) = if design {
        (p.highlight_text, p.highlight_bg)
    } else {
        (p.loading, p.surface_strong)
    };
    let stroke = |w: f32, ink| div().w(px(w)).h(px(3.)).rounded_full().bg(rgb(ink));
    let mut frame = v_flex()
        .w(px(64.))
        .h(px(44.))
        .flex_shrink_0()
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(accent))
        .overflow_hidden()
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .px_1()
                .h(px(9.))
                .border_b_1()
                .border_color(rgb(accent))
                .child(stroke(9., accent)),
        );
    frame = if design {
        frame.child(
            h_flex()
                .flex_1()
                .p_1()
                .gap_1()
                .child(div().w(px(13.)).h_full().rounded(px(2.)).bg(rgb(accent)))
                .child(
                    v_flex()
                        .flex_1()
                        .justify_center()
                        .gap_1()
                        .child(stroke(30., accent))
                        .child(stroke(21., accent))
                        .child(stroke(13., accent)),
                ),
        )
    } else {
        frame.child(
            v_flex()
                .flex_1()
                .px_1()
                .gap_1()
                .justify_center()
                .child(
                    h_flex()
                        .items_center()
                        .gap_1()
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .size(px(8.))
                                .text_color(rgb(accent)),
                        )
                        .child(stroke(28., accent)),
                )
                .child(stroke(37., p.muted))
                .child(stroke(18., p.muted)),
        )
    };
    h_flex()
        .w(px(88.))
        .h(px(76.))
        .rounded(px(8.))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .bg(rgb(ground))
        .child(frame)
}

fn home_row(id: String, name: &str, path: &str, mode: WorkMode) -> Button {
    let (icon, mode_name) = if mode == WorkMode::Design {
        (FullIconName::PanelsTopLeft, "Design")
    } else {
        (FullIconName::Folder, "Coding")
    };
    Button::new(SharedString::from(id))
        .ghost()
        .w_full()
        .h(px(52.))
        .px_3()
        .accessibility_label(format!("{name} · {mode_name}"))
        .tooltip(path.to_owned())
        .child(
            h_flex()
                .size_full()
                .items_center()
                .gap_3()
                .child(Icon::new(icon).small().text_color(rgb(palette().muted)))
                .child(
                    v_flex()
                        .min_w_0()
                        .flex_1()
                        .gap_0p5()
                        .child(div().truncate().font_semibold().child(name.to_owned()))
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(palette().muted))
                                .child(path.to_owned()),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette().muted))
                        .child(mode_name),
                )
                .child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .text_color(rgb(palette().muted)),
                ),
        )
}

impl ConduitApp {
    pub(super) fn render_design_start(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut workspaces = v_flex()
            .w_full()
            .border_y_1()
            .border_color(rgb(palette().border));
        for (index, workspace) in self.store.workspaces.iter().enumerate() {
            let path = workspace.path.clone();
            let display = crate::workspace_files::display_path(&path);
            let name = workspace.name();
            workspaces = workspaces.child(
                Button::new(SharedString::from(format!("design-workspace-{index}")))
                    .ghost()
                    .w_full()
                    .h(px(48.))
                    .px_3()
                    .selected(self.selected_workspace == Some(index))
                    .accessibility_label(display.clone())
                    .child(
                        h_flex()
                            .size_full()
                            .min_w_0()
                            .items_center()
                            .gap_3()
                            .child(Icon::new(FullIconName::Folder).small())
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().truncate().font_semibold().child(name))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_xs()
                                            .text_color(rgb(palette().muted))
                                            .child(display),
                                    ),
                            )
                            .when(self.selected_workspace == Some(index), |row| {
                                row.child(Icon::new(FullIconName::Check).small())
                            }),
                    )
                    .on_click(cx.listener(move |app, _, window, cx| {
                        match app.mode_workspace(&path, None) {
                            Ok(index) => app.switch(index, None, window, cx),
                            Err(reason) => app.mode_target_unavailable(reason, window, cx),
                        }
                    })),
            );
        }
        let mut projects = v_flex().gap_1();
        if !self.store.design.projects.is_empty() {
            projects = projects.child(div().font_semibold().child(label("design.recent")));
            for p in self.store.design.projects.iter().rev() {
                let id = p.id;
                projects = projects.child(
                    home_row(
                        format!("design-project-{id}"),
                        &p.title,
                        &crate::workspace_files::display_path(&p.workspace),
                        WorkMode::Design,
                    )
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.select_design_project(id, window, cx);
                    })),
                );
            }
        }
        v_flex()
            .id("design-start")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .items_center()
            .px_6()
            .py_8()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(760.))
                    .gap_5()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .font_semibold()
                                    .text_size(ui_text_size(26.))
                                    .child(label("design.start_title")),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(palette().muted))
                                    .child(label("design.start_hint")),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(
                                h_flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div().font_semibold().child(label("git_compare.workspace")),
                                    )
                                    .child(
                                        Button::new("design-add-workspace")
                                            .small()
                                            .ghost()
                                            .icon(FullIconName::FolderPlus)
                                            .label(label("design.add_workspace"))
                                            .disabled(!self.writable)
                                            .on_click(cx.listener(Self::add_workspace)),
                                    ),
                            )
                            .when(!self.store.workspaces.is_empty(), |list| {
                                list.child(workspaces)
                            }),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_3()
                            .flex_wrap()
                            .child(
                                Button::new("design-new")
                                    .small()
                                    .primary()
                                    .icon(FullIconName::Plus)
                                    .label(label("design.new"))
                                    .disabled(!self.writable || self.selected_workspace.is_none())
                                    .on_click(cx.listener(|app, _, window, cx| {
                                        app.new_design_dialog(window, cx)
                                    })),
                            )
                            .when(self.selected_workspace.is_none(), |row| {
                                row.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(palette().muted))
                                        .child(label("design.choose_workspace")),
                                )
                            }),
                    )
                    .children(self.design_ui.error.clone().map(|e| {
                        div()
                            .text_sm()
                            .text_color(rgb(palette().danger_text))
                            .child(e)
                    }))
                    .child(projects),
            )
            .into_any_element()
    }
}
