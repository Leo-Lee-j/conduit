use super::*;

impl GitDiffDialog {
    fn has_local_verification_target(&self) -> bool {
        self.remote.is_none() && self.commit.is_none() && self.comparison.is_none()
    }

    fn preview_review_configuration(
        &mut self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.has_local_verification_target()
            || !self.review_writable(cx)
            || self.loading
            || self.error.is_some()
        {
            return;
        }
        let Some(host) = self.review_host() else {
            return;
        };
        let config = crate::review::verification::candidates::for_file(
            &self.workspace,
            &self.file,
            &host.read(cx).store.workflow.run_configs,
        )
        .into_iter()
        .find(|config| config.id == id)
        .cloned();
        let Some(config) = config else {
            return;
        };
        host.update(cx, |app, cx| {
            app.open_controlled_verification(config, window, cx)
        });
    }

    pub(super) fn review_configuration_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(host) = self
            .review_host()
            .filter(|_| self.has_local_verification_target())
        else {
            return div().into_any_element();
        };
        let app = host.read(cx);
        let configs: Vec<_> = crate::review::verification::candidates::for_file(
            &self.workspace,
            &self.file,
            &app.store.workflow.run_configs,
        )
        .into_iter()
        .map(|config| {
            (
                config.id,
                format!(
                    "{} · {}",
                    config.name,
                    if config.cwd.is_empty() {
                        "."
                    } else {
                        &config.cwd
                    }
                ),
            )
        })
        .collect();
        let ready = self.review_writable(cx)
            && !self.loading
            && self.error.is_none()
            && app.selected_workspace_path().as_ref() == Some(&self.workspace);
        let owner = cx.weak_entity();
        Button::new("review-configurations")
            .debug_selector(|| "review-configurations".into())
            .label(label("review.configurations_open"))
            .tooltip(label(if configs.is_empty() {
                "review.configurations_empty"
            } else {
                "review.configurations_hint"
            }))
            .small()
            .ghost()
            .disabled(!ready || configs.is_empty())
            .dropdown_menu(move |mut menu, _, _| {
                menu = menu
                    .item(PopupMenuItem::new(label("review.configurations_scope")).disabled(true));
                for (id, title) in &configs {
                    let id = *id;
                    let owner = owner.clone();
                    menu = menu.item(PopupMenuItem::new(title.clone()).on_click(
                        move |_, window, cx| {
                            let _ = owner.update(cx, |this, cx| {
                                this.preview_review_configuration(id, window, cx)
                            });
                        },
                    ));
                }
                menu
            })
            .into_any_element()
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::*;
    use crate::run_configs::{RunConfig, Template};
    use gpui_kit::test::TestQueryExt as _;
    use gpui_kit::{TestAppContext, VisualTestContext};
    use std::prelude::v1::test;

    fn draw(cx: &mut VisualTestContext) {
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }

    fn click_label(cx: &mut VisualTestContext, text: &str) {
        let point = cx.update(|window, _| window.find_by_label(text).bounds().center());
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        draw(cx);
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        draw(cx);
    }

    #[gpui_kit::test]
    fn diff_configuration_selection_only_previews_current_saved_configuration(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::scoped("en");
        cx.update(gpui_kit::init);
        let workspace = std::env::temp_dir().join("conduit-diff-configuration");
        let mut host = None;
        let mut dialog = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                let mut store = Store {
                    workspaces: vec![Workspace {
                        path: workspace.clone(),
                        sessions: vec![crate::app::tests::session()],
                    }],
                    ..Default::default()
                };
                store.workflow.run_configs.push(RunConfig {
                    id: 1,
                    workspace: workspace.clone(),
                    name: "Saved check".into(),
                    cwd: String::new(),
                    env: vec![],
                    ready: None,
                    template: Template::Command {
                        program: "cargo".into(),
                        args: vec!["test".into()],
                    },
                });
                let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                app.switch(0, Some(1), window, cx);
                app.input
                    .update(cx, |input, cx| input.set_value("keep draft", window, cx));
                app
            });
            host = Some(app.clone());
            let diff = cx.new(|cx| {
                GitDiffDialog::from_remote(
                    workspace.clone(),
                    git::ChangedFile {
                        path: "src/main.rs".into(),
                        original: None,
                        index: 'M',
                        worktree: ' ',
                    },
                    "remote:fixture".into(),
                    ("before".into(), "after".into()),
                    Ok(git::FileDiff {
                        patch: "--- a/src/main.rs\n+++ b/src/main.rs\n@@ -1 +1 @@\n-old\n+new\n"
                            .into(),
                        notes: vec![],
                    }),
                    window,
                    cx,
                )
                .with_review(app.downgrade(), cx)
            });
            dialog = Some(diff.clone());
            gpui_kit::component::Root::new(diff, window, cx)
        });
        let app = host.unwrap();
        let diff = dialog.unwrap();
        cx.simulate_resize(gpui_kit::size(px(1300.), px(900.)));
        draw(cx);
        assert!(cx.debug_bounds("review-configurations").is_none());
        cx.update(|_, cx| {
            diff.update(cx, |diff, cx| {
                diff.remote = None;
                cx.notify();
            })
        });
        draw(cx);
        assert!(cx.debug_bounds("review-configurations").is_some());
        click_label(cx, label("review.configurations_open"));
        // A menu's captured title is not permission to use a deleted configuration.
        let saved = cx
            .update(|_, cx| app.update(cx, |app, _| app.store.workflow.run_configs.pop().unwrap()));
        click_label(cx, "Saved check · .");
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.store.workflow.run_configs.push(saved);
                cx.notify();
            })
        });
        draw(cx);
        click_label(cx, label("review.configurations_open"));
        // Use the current saved command even if it changed while the menu was open.
        cx.update(|_, cx| {
            app.update(cx, |app, _| {
                let config = &mut app.store.workflow.run_configs[0];
                config.name = "Updated check".into();
                config.template = Template::Command {
                    program: "cargo".into(),
                    args: vec!["check".into()],
                };
            })
        });
        click_label(cx, "Saved check · .");
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        assert!(cx.debug_bounds("controlled-verification-dialog").is_some());
        cx.update(|_, cx| {
            let app = app.read(cx);
            assert_eq!(app.input.read(cx).value().as_ref(), "keep draft");
            assert_eq!(app.selected_session, Some(1));
            assert!(app.store.reviews.verifications.records().is_empty());
            assert!(app.store.reviews.ai.is_empty() && app.store.reviews.viewed.is_empty());
            assert!(app.session_control.runs.is_empty());
        });
        assert!(
            cx.debug_bounds("controlled-verification-preview-cargo check")
                .is_some()
        );
        cx.update(|window, cx| {
            window.close_dialog(cx);
            diff.update(cx, |diff, cx| {
                diff.commit = Some(git::CommitDiffRequest {
                    oid: "historical".into(),
                    parent: None,
                });
                cx.notify();
            });
            app.update(cx, |app, _| {
                app.persistence.flush();
                app.writable = false;
            });
        });
        draw(cx);
        assert!(cx.debug_bounds("review-configurations").is_none());
    }
}
