use super::*;
use std::path::{Path, PathBuf};

fn label(key: &'static str) -> &'static str {
    conduit::i18n::text_static(key)
}

fn workspace_label(path: &Path) -> String {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy();
    format!("{name} · {}", path.display())
}

impl ConduitApp {
    pub(super) fn review_experiences_content(
        &self,
        view: Entity<Self>,
        cx: &App,
    ) -> SettingsContent {
        let mut workspaces: Vec<PathBuf> = self
            .store
            .workspaces
            .iter()
            .map(|workspace| workspace.path.clone())
            .collect();
        for experience in &self.store.reviews.experiences {
            if !workspaces.contains(&experience.workspace) {
                workspaces.push(experience.workspace.clone());
            }
        }
        let selected_workspace = self
            .settings_ui
            .review_experience_workspace
            .as_ref()
            .filter(|selected| workspaces.contains(selected))
            .cloned()
            .or_else(|| workspaces.first().cloned());
        let all_count = selected_workspace.as_ref().map_or(0, |workspace| {
            self.store
                .reviews
                .experiences
                .iter()
                .filter(|item| item.workspace == *workspace)
                .count()
        });
        let query = self
            .settings_ui
            .review_experience_filter
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let experiences: Vec<_> = selected_workspace
            .as_ref()
            .map_or_else(Vec::new, |workspace| {
                self.store
                    .reviews
                    .experiences
                    .iter()
                    .filter(|item| {
                        item.workspace == *workspace
                            && (query.is_empty()
                                || item.source_path.to_lowercase().contains(&query)
                                || item.text.to_lowercase().contains(&query))
                    })
                    .cloned()
                    .collect()
            });
        let filtered_count = experiences.len();
        let filter = self.settings_ui.review_experience_filter.clone();
        let selected_label = selected_workspace
            .as_deref()
            .map(|path| workspace_label(path))
            .unwrap_or_else(|| label("settings.review_experiences.no_workspace").into());
        let picker_view = view.clone();
        let picker_paths = workspaces.clone();
        let selected_for_picker = selected_workspace.clone();
        let workspace_picker = settings_choice("review-experience-workspace")
            .debug_selector(|| "review-experience-workspace".into())
            .w_full()
            .label(selected_label)
            .accessibility_label(label("settings.review_experiences.workspace"))
            .choices(move |mut menu, _, _| {
                for path in &picker_paths {
                    let view = picker_view.clone();
                    let selected = selected_for_picker.as_ref() == Some(path);
                    let selected_path = path.clone();
                    menu = menu.item(
                        ChoiceItem::new(workspace_label(path))
                            .checked(selected)
                            .on_select(move |_, cx| {
                                view.update(cx, |app, cx| {
                                    app.settings_ui.review_experience_workspace =
                                        Some(selected_path.clone());
                                    app.settings_ui.review_experience_edit = None;
                                    app.settings_ui.review_experience_error = None;
                                    cx.notify();
                                });
                            }),
                    );
                }
                menu
            });

        let disabled = !self.writable || self.closing;
        let editor = self.settings_ui.review_experience_edit.clone();
        let workspace = selected_workspace.clone();
        let rows = if workspaces.is_empty() {
            div()
                .w_full()
                .py_6()
                .text_color(rgb(palette().muted))
                .child(label("settings.review_experiences.no_workspace"))
                .into_any_element()
        } else if experiences.is_empty() {
            div()
                .w_full()
                .py_6()
                .text_color(rgb(palette().muted))
                .child(if all_count == 0 {
                    label("settings.review_experiences.empty")
                } else {
                    label("settings.review_experiences.no_results")
                })
                .into_any_element()
        } else {
            v_flex()
                .id("review-experience-list")
                .debug_selector(|| "review-experience-list".into())
                .w_full()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(experiences.into_iter().map(|experience| {
                    let editing = editor
                        .as_ref()
                        .filter(|(editing_id, _)| *editing_id == experience.id)
                        .map(|(_, editor)| editor.clone());
                    experience_row(
                        experience,
                        workspace.clone().unwrap_or_default(),
                        editing,
                        disabled,
                        view.clone(),
                    )
                }))
                .into_any_element()
        };

        let error = self.settings_ui.review_experience_error.clone();
        let count_label = format!("{filtered_count} / {all_count}");
        let page = v_flex()
            .id("review-experiences-page")
            .debug_selector(|| "review-experiences-page".into())
            .w_full()
            .h_full()
            .min_w_0()
            .min_h_0()
            .gap_3()
            .px(settings_content_inset())
            .py_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .font_medium()
                            .text_size(ui_text_size(18.))
                            .child(label("settings.review_experiences.title")),
                    )
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .whitespace_normal()
                            .child(label("settings.review_experiences.description")),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(label("settings.review_experiences.workspace")),
                    )
                    .child(workspace_picker),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .debug_selector(|| "review-experience-filter".into())
                            .flex_1()
                            .min_w_0()
                            .child(settings_input(&filter).w_full()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(ui_text_size(12.))
                            .text_color(rgb(palette().muted))
                            .child(count_label),
                    ),
            )
            .when_some(error, |page, error| {
                page.child(
                    div()
                        .text_size(ui_text_size(12.))
                        .text_color(rgb(palette().danger_text))
                        .child(error),
                )
            })
            .child(rows);
        SettingsContent::new(page)
    }
}

fn experience_row(
    experience: crate::review::Experience,
    workspace: PathBuf,
    editor: Option<Entity<TextareaState>>,
    disabled: bool,
    view: Entity<ConduitApp>,
) -> AnyElement {
    let id = experience.id;
    let source = conduit::i18n::format(
        "settings.review_experiences.source_comment",
        &[("id", experience.source_comment.to_string())],
    );
    let actions = if let Some(editor) = editor.clone() {
        let save_view = view.clone();
        let save_editor = editor.clone();
        let save_workspace = workspace.clone();
        let save = Button::new(("review-experience-save", id))
            .debug_selector(move || format!("review-experience-save-{id}"))
            .small()
            .label(label("settings.review_experiences.save"))
            .disabled(disabled)
            .on_click(move |_, _, cx| {
                save_view.update(cx, |app, cx| {
                    if !app.writable || app.closing {
                        return;
                    }
                    let text = save_editor.read(cx).value().to_string();
                    match app
                        .store
                        .reviews
                        .update_experience(&save_workspace, id, &text)
                    {
                        Ok(()) => {
                            app.settings_ui.review_experience_edit = None;
                            app.settings_ui.review_experience_error = None;
                            app.persist();
                        }
                        Err(error) => app.settings_ui.review_experience_error = Some(error),
                    }
                    cx.notify();
                });
            });
        let cancel_view = view.clone();
        h_flex()
            .gap_2()
            .child(save)
            .child(
                Button::new(("review-experience-cancel", id))
                    .debug_selector(move || format!("review-experience-cancel-{id}"))
                    .small()
                    .ghost()
                    .label(label("settings.review_experiences.cancel"))
                    .on_click(move |_, _, cx| {
                        cancel_view.update(cx, |app, cx| {
                            app.settings_ui.review_experience_edit = None;
                            app.settings_ui.review_experience_error = None;
                            cx.notify();
                        });
                    }),
            )
            .into_any_element()
    } else {
        let edit_view = view.clone();
        let initial_text = experience.text.clone();
        let edit = Button::new(("review-experience-edit", id))
            .debug_selector(move || format!("review-experience-edit-{id}"))
            .small()
            .ghost()
            .icon(FullIconName::Pencil)
            .tooltip(label("settings.review_experiences.edit"))
            .accessibility_label(label("settings.review_experiences.edit"))
            .disabled(disabled)
            .on_click(move |_, window, cx| {
                edit_view.update(cx, |app, cx| {
                    app.settings_ui.review_experience_edit = Some((
                        id,
                        cx.new(|cx| {
                            TextareaState::new(window, cx)
                                .default_value(initial_text.clone())
                                .auto_grow(3, 8)
                        }),
                    ));
                    app.settings_ui.review_experience_error = None;
                    cx.notify();
                });
            });
        let delete_view = view.clone();
        let delete_workspace = workspace.clone();
        let remove = Button::new(("review-experience-delete", id))
            .debug_selector(move || format!("review-experience-delete-{id}"))
            .small()
            .ghost()
            .icon(Icon::new(FullIconName::Trash).text_color(rgb(palette().danger_text)))
            .tooltip(label("settings.review_experiences.delete"))
            .accessibility_label(label("settings.review_experiences.delete"))
            .disabled(disabled)
            .on_click(move |_, _, cx| {
                delete_view.update(cx, |app, cx| {
                    if app.writable
                        && !app.closing
                        && app.store.reviews.remove_experience(&delete_workspace, id)
                    {
                        if app
                            .settings_ui
                            .review_experience_edit
                            .as_ref()
                            .is_some_and(|(editing_id, _)| *editing_id == id)
                        {
                            app.settings_ui.review_experience_edit = None;
                        }
                        app.settings_ui.review_experience_error = None;
                        app.persist();
                        cx.notify();
                    }
                });
            });
        h_flex()
            .gap_1()
            .child(edit)
            .child(remove)
            .into_any_element()
    };

    let body = if let Some(editor) = editor {
        div()
            .debug_selector(move || format!("review-experience-editor-{id}"))
            .w_full()
            .child(
                settings_textarea(&editor)
                    .w_full()
                    .min_h(ui_text_size(72.))
                    .max_h(ui_text_size(240.)),
            )
            .into_any_element()
    } else {
        div()
            .w_full()
            .whitespace_normal()
            .text_size(ui_text_size(14.))
            .child(experience.text)
            .into_any_element()
    };

    v_flex()
        .id(("review-experience-row", id))
        .debug_selector(move || format!("review-experience-row-{id}"))
        .w_full()
        .min_w_0()
        .gap_2()
        .py_3()
        .border_b_1()
        .border_color(rgb(palette().border))
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap_2()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(ui_text_size(13.))
                                .font_medium()
                                .child(experience.source_path),
                        )
                        .child(
                            div()
                                .text_size(ui_text_size(11.))
                                .text_color(rgb(palette().muted))
                                .child(source),
                        ),
                )
                .child(actions),
        )
        .child(body)
        .into_any_element()
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{ConduitApp, Store};
    use crate::domain::Workspace;
    use crate::review::Experience;
    use gpui_kit::{
        AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, px,
        size,
    };
    use std::path::PathBuf;

    fn fixture(
        cx: &mut TestAppContext,
        store: Store,
    ) -> (Entity<ConduitApp>, &mut VisualTestContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| cx.set_reduce_motion(true));
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let output = slot.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
                app.startup = None;
                app.writable = true;
                app.connection_settings.syncing = true;
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                app
            });
            *output.borrow_mut() = Some(app.clone());
            gpui_kit::component::Root::new(app, window, cx)
        });
        let app = slot.borrow().as_ref().unwrap().clone();
        cx.simulate_resize(size(px(850.), px(700.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.open_settings(window, cx);
                app.select_settings_page(12, window, cx);
            });
        });
        draw(cx);
        (app, cx)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let center = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("missing {selector}"))
            .center();
        cx.simulate_mouse_down(center, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(center, MouseButton::Left, Modifiers::default());
        draw(cx);
    }

    #[gpui_kit::test]
    fn workspace_lessons_can_be_filtered_edited_and_deleted(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let workspace = PathBuf::from("C:/project");
        let mut store = Store::default();
        store.workspaces.push(Workspace {
            path: workspace.clone(),
            sessions: vec![],
        });
        store.reviews.experiences.push(Experience {
            id: 1,
            workspace,
            source_comment: 7,
            source_path: "src/lib.rs".into(),
            text: "Check the empty input case".into(),
        });
        let (app, cx) = fixture(cx, store);

        assert!(cx.debug_bounds("review-experiences-page").is_some());
        assert!(cx.debug_bounds("review-experience-row-1").is_some());
        click(cx, "review-experience-edit-1");
        click(cx, "review-experience-editor-1");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_keystrokes("Updated lesson");
        draw(cx);
        click(cx, "review-experience-save-1");
        assert_eq!(
            app.read_with(cx, |app, _| app.store.reviews.experiences[0].text.clone()),
            "updatedlesson"
        );

        click(cx, "review-experience-filter");
        cx.simulate_keystrokes("missing");
        draw(cx);
        assert!(cx.debug_bounds("review-experience-row-1").is_none());
        click(cx, "review-experience-filter");
        cx.simulate_keystrokes("ctrl-a backspace");
        draw(cx);
        assert!(cx.debug_bounds("review-experience-row-1").is_some());

        click(cx, "review-experience-delete-1");
        assert!(app.read_with(cx, |app, _| app.store.reviews.experiences.is_empty()));
    }
}
