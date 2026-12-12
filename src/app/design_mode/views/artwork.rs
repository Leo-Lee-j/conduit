use super::*;

impl ConduitApp {
    pub(super) fn render_design_artwork(
        &self,
        project: &DesignProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let unavailable =
            !self.writable || self.closing || self.design_ui.busy || self.design_save_pending();
        let version = project
            .viewed_revision
            .as_ref()
            .and_then(|id| project.revisions.iter().position(|r| &r.id == id))
            .map(|index| format!("v{}", index + 1))
            .unwrap_or_else(|| label("design.working_copy").into());
        let project_id = project.id;
        let brief_revision = project.viewed_revision.clone();
        let epoch = self.design_ui.view_epoch;
        let viewed = project.viewed();
        let entry = match &project.viewed_revision {
            Some(_) => viewed.map(|r| &r.entry),
            None => project.source_root.as_ref().and(project.entry.as_ref()),
        };
        let opening = self.closing || self.design_ui.busy;
        let active = self.design_ui.preview.is_some();
        let canvas_status = match self.design_ui.preview.as_ref() {
            Some(preview) if project.viewed_revision.is_none() => {
                if preview.live_enabled() {
                    "design.live_preview"
                } else {
                    "design.manual_preview"
                }
            }
            _ => "design.pane_artwork",
        };
        let mut header = h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .child(
                Icon::new(FullIconName::PanelsTopLeft)
                    .small()
                    .text_color(rgb(palette().muted)),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .font_semibold()
                    .child(project.title.clone()),
            )
            .when(active && !self.design_ui.busy, |row| {
                row.child(
                    div()
                        .text_xs()
                        .text_color(rgb(palette().muted))
                        .child(label(canvas_status)),
                )
            })
            .child(
                Button::new("design-brief")
                    .debug_selector(|| "design-brief".into())
                    .small()
                    .ghost()
                    .icon(FullIconName::ListChecks)
                    .label(label("design.brief"))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.open_design_brief(project_id, brief_revision.as_deref(), window, cx)
                    })),
            )
            .child(
                Button::new("design-criteria")
                    .debug_selector(|| "design-criteria".into())
                    .small()
                    .ghost()
                    .icon(IconName::Check)
                    .tooltip(label("design.toggle_brief_panel"))
                    .accessibility_label(label("design.toggle_brief_panel"))
                    .selected(self.design_ui.brief_panel_visible)
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.design_ui.brief_panel_visible = !app.design_ui.brief_panel_visible;
                        cx.notify();
                    })),
            );
        if self.design_ui.busy || self.design_save_pending() {
            header = header.child(Spinner::new().small());
        }
        if viewed.is_some() {
            header = header.child(
                Button::new("design-handoff")
                    .small()
                    .primary()
                    .label(label("design.begin_coding"))
                    .icon(FullIconName::ArrowRight)
                    .disabled(unavailable)
                    .on_click(
                        cx.listener(|app, _, window, cx| app.design_handoff_dialog(window, cx)),
                    ),
            );
        } else if entry.is_some() {
            header = header.child(
                Button::new("design-confirm-version")
                    .small()
                    .primary()
                    .label(label("design.confirm_version"))
                    .disabled(unavailable)
                    .on_click(cx.listener(|app, _, window, cx| app.capture_design(window, cx))),
            );
        }
        let mut tools = h_flex()
            .w_full()
            .flex_wrap()
            .flex_shrink_0()
            .items_center()
            .gap_1()
            .px_3()
            .py_1()
            .border_y_1()
            .border_color(rgb(palette().border))
            .child(self.artwork_versions(project, &version, cx));
        if viewed.is_some() {
            tools = tools.child(
                Button::new("design-check-source")
                    .debug_selector(|| "design-check-source".into())
                    .small()
                    .ghost()
                    .icon(FullIconName::GitCompareArrows)
                    .accessibility_label(label("design.source_changes"))
                    .tooltip(label("design.source_changes"))
                    .disabled(opening || self.design_save_pending())
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if app.design_ui.view_epoch == epoch {
                            app.check_design_changes(window, cx);
                        }
                    })),
            );
        }
        if viewed.is_none() {
            tools = tools.child(
                Button::new("design-add-boards")
                    .debug_selector(|| "design-add-boards".into())
                    .small()
                    .ghost()
                    .icon(IconName::Plus)
                    .label(label("design.add_boards"))
                    .disabled(unavailable)
                    .on_click(cx.listener(|app, _, window, cx| app.add_design_boards(window, cx))),
            );
        }
        tools = tools.child(div().flex_1());
        if entry.is_some() {
            tools = tools
                .child(
                    Button::new("design-file")
                        .small()
                        .ghost()
                        .icon(FullIconName::FolderOpen)
                        .accessibility_label(label("design.choose_html"))
                        .tooltip(label("design.choose_html"))
                        .disabled(unavailable)
                        .on_click(
                            cx.listener(|app, _, window, cx| app.choose_design_file(window, cx)),
                        ),
                )
                .child(
                    Button::new("design-external-preview")
                        .debug_selector(|| "design-external-preview".into())
                        .small()
                        .ghost()
                        .icon(FullIconName::ExternalLink)
                        .accessibility_label(label("files.open_in_browser"))
                        .tooltip(label("design.external_browser_hint"))
                        .disabled(opening || self.design_ui.external_pending)
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.open_design_external(epoch, window, cx)
                        })),
                );
        }
        if active {
            tools = tools
                .child(div().h(px(16.)).w(px(1.)).mx_1().bg(rgb(palette().border)))
                .child(
                    Button::new("design-refresh")
                        .small()
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .tooltip(label("design.refresh"))
                        .accessibility_label(label("design.refresh"))
                        .disabled(opening)
                        .on_click(
                            cx.listener(|app, _, window, cx| app.open_design_preview(window, cx)),
                        ),
                )
                .child(
                    Button::new("design-viewport")
                        .small()
                        .ghost()
                        .label(label(if self.design_ui.mobile {
                            "design.mobile"
                        } else {
                            "design.desktop"
                        }))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.design_ui.mobile = !app.design_ui.mobile;
                            if let Some(preview) = &app.design_ui.preview {
                                preview.viewport(app.design_ui.mobile);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("design-select-element")
                        .debug_selector(|| "design-select-element".into())
                        .small()
                        .ghost()
                        .icon(FullIconName::MousePointer2)
                        .label(label("design.select_element"))
                        .tooltip(label("design.select_element_hint"))
                        .disabled(!self.can_annotate_design())
                        .on_click(cx.listener(|app, _, _, _| {
                            if app.can_annotate_design()
                                && let Some(preview) = &app.design_ui.preview
                            {
                                preview.select_element();
                            }
                        })),
                )
                .child(
                    Button::new("design-preview-toggle")
                        .small()
                        .ghost()
                        .icon(FullIconName::X)
                        .accessibility_label(label("design.close_preview"))
                        .tooltip(label("design.close_preview"))
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.design_ui.dismiss_preview();
                            cx.notify();
                        })),
                );
        }
        let content = if let Some(preview) = &self.design_ui.preview {
            let preview = preview.clone();
            let visible = self.design_preview_visible(window, cx);
            let overlay = gpui_kit::base::GlobalState::is_in_deferred_context(cx);
            div()
                .size_full()
                // Snapshot mode shows the page directly without canvas tools.
                // TODO: Wrap snapshots in boards.html for consistent F/1/zoom/pan UX.
                .when(viewed.is_some() && self.design_ui.mobile, |v| {
                    v.max_w(px(390.))
                })
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            preview.paint(bounds, visible, overlay, window, cx);
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        } else {
            let (title, hint, button) = if let Some(entry) = entry {
                (
                    if viewed.is_none() {
                        project
                            .artboards()
                            .get(project.selected_artboard())
                            .map(|board| board.name.clone())
                            .unwrap_or_else(|| entry.display().to_string())
                    } else {
                        entry.display().to_string()
                    },
                    if project.viewed_revision.is_none() {
                        "design.live_ready"
                    } else {
                        "design.preview_ready"
                    },
                    Button::new("design-preview-toggle")
                        .small()
                        .label(label("design.open_preview"))
                        .icon(FullIconName::Play)
                        .disabled(opening)
                        .on_click(
                            cx.listener(|app, _, window, cx| app.open_design_preview(window, cx)),
                        ),
                )
            } else {
                (
                    label("design.canvas_title").to_owned(),
                    "design.canvas_hint",
                    Button::new("design-file")
                        .small()
                        .label(label("design.choose_html"))
                        .icon(FullIconName::FolderOpen)
                        .disabled(unavailable)
                        .on_click(
                            cx.listener(|app, _, window, cx| app.add_design_boards(window, cx)),
                        ),
                )
            };
            v_flex()
                .size_full()
                .min_h_0()
                .items_center()
                .justify_center()
                .p_3()
                .child(
                    v_flex()
                        .w_full()
                        .max_w(px(350.))
                        .min_w_0()
                        .rounded(px(12.))
                        .border_1()
                        .border_color(rgb(palette().border))
                        .bg(rgb(palette().canvas))
                        .child(
                            h_flex()
                                .items_center()
                                .gap_1()
                                .h(px(26.))
                                .px_3()
                                .border_b_1()
                                .border_color(rgb(palette().border))
                                .children((0..3).map(|_| {
                                    div().size(px(5.)).rounded_full().bg(rgb(palette().border))
                                })),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .p_4()
                                .gap_2()
                                .child(
                                    div()
                                        .truncate()
                                        .font_semibold()
                                        .text_size(ui_text_size(18.))
                                        .child(title),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(palette().muted))
                                        .child(label(hint)),
                                )
                                .child(h_flex().pt_1().child(button)),
                        ),
                )
                .into_any_element()
        };
        let mut body = v_flex()
            .id("design-artwork-panel")
            .debug_selector(|| "design-artwork-panel".into())
            .on_key_down(
                cx.listener(|app, event: &gpui::KeyDownEvent, _window, _cx| {
                    if event.keystroke.key == "escape"
                        && let Some(preview) = &app.design_ui.preview
                    {
                        preview.cancel_selection();
                    }
                }),
            )
            .size_full()
            .min_w_0()
            .min_h_0()
            .bg(rgb(palette().canvas))
            .child(header)
            .child(tools)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .justify_center()
                    .overflow_hidden()
                    .bg(rgb(palette().surface))
                    .child(content),
            );
        if let Some(binding) = &project.implementation
            && let Some((index, _)) = project
                .revisions
                .iter()
                .enumerate()
                .find(|(_, r)| r.id == binding.revision_id)
        {
            debug_assert!(project.adopted().is_some());
            let session = binding.coding_session;
            let workspace = project.workspace.clone();
            body = body.child(
                h_flex()
                    .items_center()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .border_t_1()
                    .border_color(rgb(palette().border))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette().muted))
                            .child(format!(
                                "{} v{}",
                                label("design.implemented_from"),
                                index + 1
                            )),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("design-open-coding")
                            .small()
                            .ghost()
                            .label(label("design.open_coding"))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.enter_coding_target(&workspace, Some(session), window, cx);
                            })),
                    ),
            );
        }
        if let Some(error) = &self.design_ui.error {
            body = body.child(
                div()
                    .px_3()
                    .py_2()
                    .text_xs()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        } else if let Some(notice) = &self.design_ui.notice {
            body = body.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(palette().muted))
                    .child(notice.clone()),
            );
        }
        body.into_any_element()
    }

    fn artwork_versions(
        &self,
        project: &DesignProject,
        version: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = project.id;
        let epoch = self.design_ui.view_epoch;
        let host = cx.entity();
        let trigger = Button::new("design-versions")
            .debug_selector(|| "design-versions".into())
            .small()
            .ghost()
            .label(version.to_owned())
            .icon(IconName::ChevronDown)
            .accessibility_label(format!("{} · {version}", label("design.versions")))
            .tooltip(label("design.versions"))
            .disabled(self.closing || self.design_ui.busy || self.design_save_pending())
            .on_click(|_, _, cx| cx.stop_propagation());
        Popover::new(("design-versions-dropdown", id))
            .anchor(Anchor::TopLeft)
            .p_1()
            .trigger(trigger)
            .on_open_change(cx.listener(|_, _, _, cx| cx.notify()))
            .content(move |_, window, cx| {
                let app = host.read(cx);
                let mut list = v_flex()
                    .id("design-versions-menu")
                    .debug_selector(|| "design-versions-menu".into())
                    .w((window.viewport_size().width - px(64.)).clamp(px(0.), px(320.)))
                    .max_h((window.viewport_size().height - px(200.)).clamp(px(60.), px(360.)))
                    .overflow_y_scroll()
                    .gap_1();
                let Some(project) = app.design_project().filter(|p| p.id == id) else {
                    return list;
                };
                let ready = app.design_board_view_matches(id, epoch)
                    && !app.design_ui.busy
                    && !app.design_save_pending();
                let items = std::iter::once((label("design.working_copy").to_owned(), None)).chain(
                    project.revisions.iter().enumerate().rev().map(|(i, r)| {
                        (
                            format!("v{} · {}", i + 1, r.requirements.title),
                            Some(r.id.clone()),
                        )
                    }),
                );
                for (i, (name, target)) in items.enumerate() {
                    let host = host.clone();
                    let popover = cx.entity().downgrade();
                    let selected = project.viewed_revision == target;
                    list = list.child(
                        Button::new(("design-version-option", i))
                            .debug_selector(move || format!("design-version-option-{i}"))
                            .ghost()
                            .w_full()
                            .h(px(34.))
                            .px_2()
                            .disabled(!ready)
                            .selected(selected)
                            .accessibility_label(name.clone())
                            .tooltip(name.clone())
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_2()
                                    .child(
                                        div().min_w_0().flex_1().text_left().truncate().child(name),
                                    )
                                    .when(selected, |row| {
                                        row.child(Icon::new(IconName::Check).small())
                                    }),
                            )
                            .on_click(move |_, window, cx| {
                                let _ = popover.update(cx, |state, cx| state.dismiss(window, cx));
                                host.update(cx, |app, cx| {
                                    if !app.design_board_view_matches(id, epoch)
                                        || app.design_save_pending()
                                        || app.design_ui.busy
                                    {
                                        return;
                                    }
                                    let Some(p) = app.store.design.project_mut(id) else {
                                        return;
                                    };
                                    if target
                                        .as_ref()
                                        .is_some_and(|revision| p.revision(revision).is_none())
                                    {
                                        return;
                                    }
                                    if p.viewed_revision == target {
                                        return;
                                    }
                                    p.viewed_revision = target.clone();
                                    app.design_ui.close_preview();
                                    if app.writable {
                                        app.persist();
                                    }
                                    cx.notify();
                                });
                            }),
                    );
                }
                list
            })
            .into_any_element()
    }
}
