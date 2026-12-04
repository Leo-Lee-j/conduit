use super::{RunState, Runtime, ShellProfile};
use gpui_kit::component::WindowExt as _;
use gpui_kit::{
    Focusable as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size,
};
use std::time::{Duration, Instant};

fn draw(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.run_until_parked();
}

fn wait(runtime: &Runtime, active: bool) {
    let start = Instant::now();
    while if active {
        runtime.state() != RunState::Running
    } else {
        runtime.active()
    } {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{:?}",
            runtime.state()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn draw_dialog(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
}

fn click_dialog(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    draw_dialog(cx);
}

#[gpui_kit::test]
fn terminal_exit_dialog_groups_workspaces_cancels_and_force_closes(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "terminal-exit-dialog");
    std::fs::create_dir_all(root.join("other")).unwrap();
    let runtimes = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            for _ in 0..3 {
                app.new_terminal(ShellProfile::Cmd, window, cx);
            }
            app.selected_workspace = Some(1);
            app.selected_session = Some(2);
            for _ in 0..2 {
                app.new_terminal(ShellProfile::Cmd, window, cx);
            }
            app.terminals
                .sessions
                .iter()
                .map(|s| s.runtime.clone())
                .collect::<Vec<_>>()
        })
    });
    for runtime in &runtimes {
        wait(runtime, true);
    }
    runtimes[2].stop();
    wait(&runtimes[2], false);
    cx.simulate_resize(size(px(850.), px(500.)));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(!app.request_close(window, cx));
            assert!(!app.request_close(window, cx));
            assert!(!app.closing);
        })
    });
    draw_dialog(cx);
    assert!(
        cx.debug_bounds("dialog-1").is_none(),
        "repeated close must reuse the dialog"
    );
    let first = cx.debug_bounds("terminal-exit-workspace-1").unwrap();
    let second = cx.debug_bounds("terminal-exit-workspace-4").unwrap();
    assert!(first.bottom() <= second.top());
    let list = cx.debug_bounds("terminal-exit-list").unwrap();
    let row = cx.debug_bounds("terminal-exit-row-1").unwrap();
    assert!(list.size.height >= px(28.), "terminal list must be visible");
    assert!(row.top() >= list.top() && row.bottom() <= list.bottom());
    for selector in [
        "terminal-exit-row-1",
        "terminal-exit-row-2",
        "terminal-exit-row-4",
        "terminal-exit-row-5",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    assert!(
        cx.debug_bounds("terminal-exit-row-3").is_none(),
        "stopped terminals do not block exit"
    );
    for selector in ["terminal-exit-cancel", "terminal-exit-confirm"] {
        let bounds = cx.debug_bounds(selector).unwrap();
        assert!(bounds.bottom() <= px(500.) && bounds.right() <= px(850.));
        assert!(bounds.size.height > px(0.));
        assert!(
            bounds.top() >= list.bottom(),
            "footer must stay outside the list"
        );
    }
    cx.simulate_keystrokes("enter");
    draw_dialog(cx);
    cx.update(|window, cx| {
        assert!(window.has_active_dialog(cx));
        assert!(!app.read(cx).closing);
    });
    click_dialog(cx, "terminal-exit-cancel");
    cx.update(|window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert!(!app.read(cx).terminals.exit_dialog_open);
        assert!(!app.read(cx).terminals.close_confirmed);
        assert!(app.read(cx).terminal_focused(window, cx));
    });
    assert!(runtimes[0].active() && runtimes[3].active());

    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(!app.request_close(window, cx));
        })
    });
    draw_dialog(cx);
    cx.simulate_keystrokes("escape");
    draw_dialog(cx);
    cx.update(|window, cx| {
        assert!(!window.has_active_dialog(cx));
        assert!(!app.read(cx).terminals.exit_dialog_open);
    });
    assert!(runtimes[0].active() && runtimes[3].active());

    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.terminals.sessions[0].restart_requested = true;
            assert!(!app.request_close(window, cx));
        })
    });
    draw_dialog(cx);
    click_dialog(cx, "terminal-exit-confirm");
    cx.update(|window, cx| {
        assert!(!window.has_active_dialog(cx));
        let app = app.read(cx);
        assert!(app.closing);
        assert!(app.terminals.close_confirmed);
        assert!(!app.terminals.exit_dialog_open);
        assert!(app.terminals.sessions.iter().all(|s| !s.restart_requested));
    });
    for runtime in &runtimes {
        wait(runtime, false);
        assert_eq!(runtime.state(), RunState::Interrupted);
    }
}

#[gpui_kit::test]
fn terminal_exit_dialog_refreshes_when_process_finishes(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "terminal-exit-finished");
    let runtime = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.new_terminal(ShellProfile::Cmd, window, cx);
            app.terminals.sessions[0].runtime.clone()
        })
    });
    wait(&runtime, true);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.poll_terminals(window, cx);
            assert!(!app.request_close(window, cx));
        })
    });
    draw_dialog(cx);
    assert!(cx.debug_bounds("terminal-exit-row-1").is_some());
    runtime.stop();
    wait(&runtime, false);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.poll_terminals(window, cx);
            assert!(!app.request_close(window, cx));
            assert!(
                !app.closing,
                "an open confirmation still requires a decision"
            );
        })
    });
    draw_dialog(cx);
    assert!(cx.debug_bounds("terminal-exit-row-1").is_none());
    click_dialog(cx, "terminal-exit-cancel");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(!app.confirm_terminal_exit(window, cx));
            assert!(!app.closing);
        })
    });
}

/// Real renderer evidence, separate from the simulated interaction regressions.
#[test]
#[ignore = "requires a real Windows desktop and GPU"]
fn terminal_exit_dialog_native_snapshots() {
    use crate::app::{ConduitApp, Store, Workspace};
    use gpui_kit::{AppContext as _, Bounds, WindowBounds, WindowOptions, point};
    let _locale = crate::test_support::chinese();
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(|cx| {
            gpui_kit::init(cx);
            crate::app::install_theme_packs(cx);
            cx.spawn(async move |cx| {
                let root = std::env::temp_dir().join(format!(
                    "conduit-terminal-exit-snapshots-{}",
                    std::process::id()
                ));
                let workspaces = [root.join("工作空间 Alpha"), root.join("工作空间 Beta")];
                for workspace in &workspaces {
                    std::fs::create_dir_all(workspace).unwrap();
                }
                let mut previous = None;
                for (width, height, dark) in [(850., 500., true), (1200., 800., false)] {
                    let mut store = Store::default();
                    store.ui.language = "zh-CN".to_owned().into();
                    store.ui.appearance = if dark {
                        crate::store::AppearanceMode::Dark
                    } else {
                        crate::store::AppearanceMode::Light
                    };
                    store.workspaces = workspaces
                        .iter()
                        .map(|path| Workspace {
                            path: path.clone(),
                            sessions: Vec::new(),
                        })
                        .collect();
                    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
                    let output = slot.clone();
                    let handle = cx.update(|cx| {
                        crate::app::apply_theme(
                            if dark {
                                gpui_kit::component::ThemeMode::Dark
                            } else {
                                gpui_kit::component::ThemeMode::Light
                            },
                            &store.ui.light_theme,
                            &store.ui.dark_theme,
                            cx,
                        );
                        cx.open_window(
                            WindowOptions {
                                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                    point(px(40.), px(40.)),
                                    size(px(width), px(height)),
                                ))),
                                focus: false,
                                ..Default::default()
                            },
                            |window, cx| {
                                let app = cx.new(|cx| {
                                    let mut app = ConduitApp::coding_fixture(
                                        window,
                                        cx,
                                        Ok(store),
                                        false,
                                        false,
                                    );
                                    app.startup = None;
                                    app.persistence =
                                        crate::persistence::Persistence::with_writer(|_| Ok(()));
                                    app
                                });
                                let root = cx.new(|cx| {
                                    gpui_kit::component::Root::new(app.clone(), window, cx)
                                });
                                *output.borrow_mut() = Some(app);
                                root
                            },
                        )
                        .unwrap()
                    });
                    let app = slot.borrow().as_ref().unwrap().clone();
                    let open = app.clone();
                    handle
                        .update(cx, |_, window, cx| {
                            window.defer(cx, move |window, cx| {
                                open.update(cx, |app, cx| {
                                    for workspace in 0..2 {
                                        app.selected_workspace = Some(workspace);
                                        for _ in 0..4 {
                                            app.new_terminal(ShellProfile::Cmd, window, cx);
                                        }
                                    }
                                    app.confirm_terminal_exit(window, cx);
                                });
                            })
                        })
                        .unwrap();
                    if let Some(old) = previous.replace(handle) {
                        old.update(cx, |_, window, _| window.remove_window())
                            .unwrap();
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(600))
                        .await;
                    let saved = std::rc::Rc::new(std::cell::Cell::new(false));
                    let completed = saved.clone();
                    handle
                        .update(cx, |_, window, cx| {
                            window.defer(cx, move |window, cx| {
                                window.refresh();
                                window.draw(cx).clear(cx);
                                let image = window.render_to_image().unwrap();
                                std::fs::create_dir_all("target/terminal-exit-acceptance").unwrap();
                                let path = format!(
                                    "target/terminal-exit-acceptance/dialog-{width:.0}-{}.png",
                                    if dark { "dark" } else { "light" }
                                );
                                image.save(&path).unwrap();
                                println!("saved {path}");
                                completed.set(true);
                            })
                        })
                        .unwrap();
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    assert!(saved.get());
                    app.update(cx, |app, _| app.terminals.stop_all());
                    let deadline = Instant::now() + Duration::from_secs(15);
                    while app.read_with(cx, |app, _| app.terminals.active()) {
                        assert!(Instant::now() < deadline, "terminal cleanup timed out");
                        cx.background_executor()
                            .timer(Duration::from_millis(25))
                            .await;
                    }
                }
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
}

#[gpui_kit::test]
fn terminal_workspace_tabs_hide_and_cleanup(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "terminal-workspaces");
    std::fs::create_dir_all(root.join("other")).unwrap();
    let first = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.new_terminal(ShellProfile::Cmd, window, cx);
            assert_eq!(app.terminals.sessions[0].workspace.path(), root);
            app.terminals.sessions[0].runtime.clone()
        })
    });
    wait(&first, true);
    draw(cx);
    assert!(cx.debug_bounds("terminal-grid").is_some());
    cx.update(|window, cx| app.update(cx, |app, cx| app.hide_terminal(window, cx)));
    draw(cx);
    assert!(cx.debug_bounds("terminal-grid").is_none());
    assert!(first.active());
    let second = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.selected_workspace = Some(1);
            app.selected_session = Some(2);
            app.new_terminal(ShellProfile::Cmd, window, cx);
            let second = app.terminals.sessions[1].runtime.clone();
            assert_eq!(
                app.terminals.sessions[1].workspace.path(),
                root.join("other")
            );
            assert!(app.workspace_busy(0));
            assert!(app.workspace_busy(1));
            app.remove_workspace(0, cx);
            assert_eq!(app.store.workspaces.len(), 2);
            second
        })
    });
    wait(&second, true);
    draw(cx);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.selected_workspace = Some(0);
            app.selected_session = Some(1);
            app.poll_terminals(window, cx);
            assert!(!app.terminals.sessions[1].view.read(cx).input_enabled);
            assert!(app.terminals.sessions[0].view.read(cx).input_enabled);
            app.terminals.stop_all();
        })
    });
    wait(&first, false);
    wait(&second, false);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert!(!app.workspace_busy(0));
            app.remove_workspace(0, cx);
            assert_eq!(app.terminals.sessions.len(), 1);
            assert_eq!(
                app.terminals.sessions[0].workspace.path(),
                root.join("other")
            );
        })
    });
}

#[gpui_kit::test]
fn terminal_keys_stay_out_of_chat_and_return_focus(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "terminal-keys");
    let runtime = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.input.update(cx, |input, cx| {
                input.set_value("保留的聊天草稿", window, cx)
            });
            app.input.read(cx).focus_handle(cx).focus(window, cx);
            app.new_terminal(ShellProfile::Cmd, window, cx);
            app.terminals.sessions[0].runtime.clone()
        })
    });
    wait(&runtime, true);
    draw(cx);
    for key in [
        "ctrl-e", "ctrl-p", "ctrl-k", "ctrl-m", "ctrl-,", "ctrl-w", "tab", "escape",
    ] {
        cx.simulate_keystrokes(key);
        draw(cx);
        cx.update(|window, cx| {
            let app = app.read(cx);
            assert!(!app.settings_ui.open, "{key}");
            assert!(app.terminal_focused(window, cx), "{key}");
            assert_eq!(app.input.read(cx).value().as_str(), "保留的聊天草稿");
            assert!(app.session_control.runs.is_empty());
        });
    }
    cx.simulate_keystrokes("ctrl-shift-f6");
    draw(cx);
    cx.update(|window, cx| {
        assert!(
            app.read(cx)
                .input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window)
        )
    });
    runtime.stop();
    wait(&runtime, false);
}

#[gpui_kit::test]
fn closing_last_terminal_hides_panel_immediately(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = crate::app::queue::tests::fixture(cx, "terminal-close-last");
    let runtime = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.new_terminal(ShellProfile::Cmd, window, cx);
            app.terminals.sessions[0].runtime.clone()
        })
    });
    wait(&runtime, true);
    draw(cx);
    assert!(cx.debug_bounds("terminal-grid").is_some());

    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let id = app.terminals.sessions[0].id;
            app.close_terminal(id, window, cx);
            assert!(
                app.terminals.open,
                "first click should only confirm termination"
            );
            app.close_terminal(id, window, cx);
            assert!(!app.terminals.open);
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("terminal-grid").is_none());
    wait(&runtime, false);
}

#[gpui_kit::test]
fn configured_run_restarts_in_the_same_terminal_tab(cx: &mut TestAppContext) {
    use crate::run_configs::{RunConfig, Template};
    use std::{path::PathBuf, sync::Arc};

    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "configured-run-tab");
    let (config, id, first) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.toggle_run_configs(true, window, cx);
            let mut config = RunConfig {
                id: 0,
                workspace: root.clone(),
                name: "Configured shell".into(),
                cwd: String::new(),
                env: Vec::new(),
                ready: None,
                template: Template::Command {
                    program: PathBuf::from(std::env::var_os("ComSpec").unwrap())
                        .to_string_lossy()
                        .into(),
                    args: vec!["/d".into(), "/q".into()],
                },
            };
            config.id = app.store.workflow.save_run_config(config.clone()).unwrap();
            app.launch_run_terminal(config.clone(), false, window, cx)
                .unwrap();
            let session = &app.terminals.sessions[0];
            (config, session.id, session.runtime.clone())
        })
    });
    wait(&first, true);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.launch_run_terminal(config.clone(), false, window, cx)
                .unwrap();
            assert_eq!(app.terminals.sessions.len(), 1);
            assert!(Arc::ptr_eq(&first, &app.terminals.sessions[0].runtime));
            app.launch_run_terminal(config.clone(), true, window, cx)
                .unwrap();
        })
    });
    wait(&first, false);
    let second = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.poll_terminals(window, cx);
            assert_eq!(app.terminals.sessions.len(), 1);
            assert_eq!(app.terminals.sessions[0].id, id);
            let second = app.terminals.sessions[0].runtime.clone();
            assert!(!Arc::ptr_eq(&first, &second));
            assert!(app.stop_run_terminal(&root, &config.key()));
            second
        })
    });
    wait(&second, false);
    assert_eq!(second.state(), RunState::Interrupted);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.hide_terminal(window, cx);
            app.show_run_logs(&root, &config.key(), window, cx);
            assert!(app.terminals.open);
            assert!(Arc::ptr_eq(&second, &app.terminals.sessions[0].runtime));
        });
    });
}

#[gpui_kit::test]
fn deleting_a_running_configuration_cancels_restart_and_keeps_its_logs(cx: &mut TestAppContext) {
    use crate::run_configs::{RunConfig, Template};

    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "delete-configured-run");
    let (config, runtime) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.toggle_run_configs(true, window, cx);
            let mut config = RunConfig {
                id: 0,
                workspace: root.clone(),
                name: "Configured shell".into(),
                cwd: String::new(),
                env: Vec::new(),
                ready: None,
                template: Template::Command {
                    program: ShellProfile::Cmd
                        .resolve()
                        .unwrap()
                        .0
                        .to_string_lossy()
                        .into(),
                    args: vec!["/d".into(), "/q".into()],
                },
            };
            config.id = app.store.workflow.save_run_config(config.clone()).unwrap();
            app.launch_run_terminal(config.clone(), false, window, cx)
                .unwrap();
            (config, app.terminals.sessions[0].runtime.clone())
        })
    });
    wait(&runtime, true);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(
                app.delete_run_config(&root.join("different-workspace"), config.id, cx)
                    .is_err()
            );
            assert!(app.writable);
            app.writable = false;
            assert!(app.delete_run_config(&root, config.id, cx).is_err());
            app.writable = true;
            app.launch_run_terminal(config.clone(), true, window, cx)
                .unwrap();
            assert!(app.run_restart_pending(&root, &config.key()));
            app.delete_run_config(&root, config.id, cx).unwrap();
            assert!(!app.run_restart_pending(&root, &config.key()));
            assert!(app.delete_run_config(&root, config.id, cx).is_err());
            assert!(
                app.launch_run_terminal(config.clone(), false, window, cx)
                    .is_err()
            );
        });
    });
    wait(&runtime, false);
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.poll_terminals(window, cx);
            assert_eq!(app.terminals.sessions.len(), 1);
            assert!(std::sync::Arc::ptr_eq(
                &runtime,
                &app.terminals.sessions[0].runtime
            ));
            assert!(
                app.config_for_terminal(&app.terminals.sessions[0])
                    .is_none()
            );
            assert_eq!(runtime.state(), RunState::Interrupted);
        });
    });
}
