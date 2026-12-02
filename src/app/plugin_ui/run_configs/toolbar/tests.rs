use super::{ConduitApp, RunConfig, RunState, Scan, editor};
use crate::{
    run_configs::{Template, detect},
    terminal::ShellProfile,
};
use gpui_kit::{Entity, Modifiers, MouseButton, Task, TestAppContext, VisualTestContext, px, size};
use std::time::{Duration, Instant};

fn draw(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.simulate_next_frame(cx);
            window.draw(cx).clear(cx);
        });
    }
}

fn click(cx: &mut VisualTestContext, id: &str) {
    let bounds = cx
        .debug_bounds(id.to_owned().leak())
        .unwrap_or_else(|| panic!("missing {id}"));
    cx.simulate_mouse_down(bounds.center(), MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(bounds.center(), MouseButton::Left, Modifiers::default());
    draw(cx);
}

fn wait_for(
    app: &Entity<ConduitApp>,
    cx: &mut VisualTestContext,
    config: &RunConfig,
    active: bool,
) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let (state, restarting) = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.poll_terminals(window, cx);
                (
                    app.run_terminal(&config.workspace, &config.key())
                        .unwrap()
                        .state(),
                    app.run_restart_pending(&config.workspace, &config.key()),
                )
            })
        });
        if if active {
            state == RunState::Running && !restarting
        } else {
            !state.active()
        } {
            break;
        }
        assert!(Instant::now() < deadline, "terminal state: {state:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
    draw(cx);
}

// Protect process ownership: opening/selecting must not execute commands, and
// a row's stop/restart must only affect that configuration in this workspace.
#[gpui_kit::test]
fn run_picker_manages_concurrent_processes_without_starting_on_open(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "run-picker");
    cx.simulate_resize(size(px(1600.), px(900.)));
    let (configs, detected) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.toggle_run_configs(true, window, cx);
            let mut configs = Vec::new();
            for name in ["Frontend", "Backend", "Worker", "Other workspace"] {
                let mut config = editor::new_config(if configs.len() == 3 {
                    root.join("other")
                } else {
                    root.clone()
                });
                config.name = name.into();
                config.template = Template::Command {
                    program: ShellProfile::Cmd
                        .resolve()
                        .unwrap()
                        .0
                        .to_string_lossy()
                        .into(),
                    args: vec!["/d".into(), "/q".into()],
                };
                config.id = app.store.workflow.save_run_config(config.clone()).unwrap();
                configs.push(config);
            }
            let mut updated = configs[1].clone();
            updated.ready = Some("run-picker-ready-marker".into());
            app.store.workflow.save_run_config(updated).unwrap();
            app.start_config(configs[0].clone(), false, window, cx);
            app.start_config(configs[1].clone(), false, window, cx);
            let mut detected = configs[0].clone();
            detected.id = 0;
            detected.name = "Detected only".into();
            // Even a running candidate selected in the full panel stays out
            // of the saved-only toolbar and its running count.
            app.start_config(detected.clone(), false, window, cx);
            app.plugins.run_configs.as_mut().unwrap().scan = Some(Scan {
                workspace: root.clone(),
                result: Some(detect::Results {
                    candidates: vec![detect::Candidate {
                        config: detected.clone(),
                        guessed: false,
                        reason: String::new(),
                        profiles: Vec::new(),
                    }],
                    partial: false,
                }),
                _task: Task::ready(()),
            });
            app.hide_terminal(window, cx);
            (configs, detected)
        })
    });
    for config in &configs[..2] {
        wait_for(&app, cx, config, true);
    }
    wait_for(&app, cx, &detected, true);
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.selected_run(&root).unwrap().key(), detected.key());
        assert_eq!(
            app.toolbar_selected_run(&root).unwrap().key(),
            configs[0].key()
        );
        assert_eq!(app.toolbar_run_configs(&root).len(), 3);
        let runtime = app.run_terminal(&root, &configs[1].key()).unwrap();
        assert_eq!(
            runtime.status_label(&runtime.state()),
            conduit::i18n::text("run_configs.waiting_ready")
        );
    });
    click(cx, "run-configs-running");
    assert!(cx.debug_bounds("run-config-list").is_some());
    assert!(
        cx.debug_bounds(format!("run-list-{:?}-select", detected.key()).leak())
            .is_none()
    );
    for config in &configs[..2] {
        assert!(
            cx.debug_bounds(format!("run-list-{:?}-stop", config.key()).leak())
                .is_some()
        );
    }
    assert!(
        cx.debug_bounds(format!("run-list-{:?}-select", configs[3].key()).leak())
            .is_none()
    );
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.active_run_count(&root), 2);
        assert!(app.run_terminal(&root, &configs[2].key()).is_none());
    });
    click(cx, &format!("run-list-{:?}-select", configs[2].key()));
    assert!(cx.debug_bounds("run-config-list").is_none());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.selected_run(&root).unwrap().key(), configs[2].key());
        assert!(app.run_terminal(&root, &configs[2].key()).is_none());
        assert_eq!(app.active_run_count(&root), 2);
    });
    click(cx, "run-configs-status");
    click(cx, &format!("run-list-{:?}-stop", configs[0].key()));
    wait_for(&app, cx, &configs[0], false);
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.active_run_count(&root), 1);
        assert_eq!(
            app.run_terminal(&root, &configs[1].key()).unwrap().state(),
            RunState::Running
        );
        assert!(app.run_terminal(&root, &configs[2].key()).is_none());
    });
    // The open list observes lifecycle changes without being reopened.
    assert!(
        cx.debug_bounds(format!("run-list-{:?}-run", configs[0].key()).leak())
            .is_some()
    );
    for config in [&configs[0], &configs[2]] {
        assert!(
            cx.debug_bounds(format!("run-list-{:?}-restart", config.key()).leak())
                .is_none()
        );
    }
    assert!(cx.debug_bounds("run-toolbar-restart").is_none());
    click(cx, &format!("run-list-{:?}-restart", configs[1].key()));
    wait_for(&app, cx, &configs[1], true);
    assert!(cx.debug_bounds("run-toolbar-restart").is_some());
    click(cx, &format!("run-list-{:?}-stop", configs[1].key()));
    wait_for(&app, cx, &configs[1], false);
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            assert_eq!(app.active_run_count(&root), 0);
            assert_eq!(
                app.run_terminal(&root, &detected.key()).unwrap().state(),
                RunState::Running
            );
            assert_eq!(app.toolbar_run_configs(&root).len(), 3);
            app.stop_config(&root, &detected.key(), cx);
        })
    });
    wait_for(&app, cx, &detected, false);
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("run-config-list").is_none());
    assert!(cx.debug_bounds("run-toolbar-toggle-run").is_some());
    assert!(cx.debug_bounds("run-toolbar-restart").is_none());
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.writable = false;
            cx.notify();
        })
    });
    draw(cx);
    click(cx, "run-configs-status");
    click(cx, &format!("run-list-{:?}-run", configs[2].key()));
    cx.update(|_, cx| {
        assert!(
            app.read(cx)
                .run_terminal(&root, &configs[2].key())
                .is_none()
        );
    });
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.writable = true;
            app.switch(1, Some(2), window, cx);
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("run-config-list").is_none());
    click(cx, "run-configs-status");
    assert!(
        cx.debug_bounds(format!("run-list-{:?}-select", configs[3].key()).leak())
            .is_some()
    );
    assert!(
        cx.debug_bounds(format!("run-list-{:?}-select", configs[0].key()).leak())
            .is_none()
    );
    // Removing the last saved configuration leaves the picker in its empty state.
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.delete_run_config(&configs[3].workspace, configs[3].id, cx)
                .unwrap();
            assert!(app.toolbar_selected_run(&configs[3].workspace).is_none());
            assert!(app.toolbar_run_configs(&configs[3].workspace).is_empty());
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("run-config-list").is_some());
    assert!(cx.debug_bounds("run_configs.no_saved").is_some());
    assert!(cx.debug_bounds("run-toolbar-toggle-run").is_none());
    assert!(
        cx.debug_bounds(format!("run-list-{:?}-select", configs[3].key()).leak())
            .is_none()
    );
}

#[gpui_kit::test]
fn run_picker_sizes_to_names_and_filters_without_changing_selection(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "run-picker-search");
    cx.simulate_resize(size(px(1600.), px(900.)));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.toggle_run_configs(true, window, cx);
        })
    });
    draw(cx);
    let empty_width = cx.debug_bounds("run-configs-status").unwrap().size.width;
    assert!(
        empty_width < px(110.),
        "empty trigger width: {empty_width:?}"
    );
    let save = |app: &mut ConduitApp, name: &str, template| {
        let mut config = editor::new_config(root.clone());
        config.name = name.into();
        config.template = template;
        app.store.workflow.save_run_config(config).unwrap()
    };
    let java = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.toggle_run_configs(true, window, cx);
            save(
                app,
                "API",
                Template::Gradle {
                    task: ":api:bootRun".into(),
                    jvm_args: vec![],
                    profiles: vec![],
                    app_args: vec![],
                },
            )
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("run-configs-status").unwrap().size.width > empty_width);
    click(cx, "run-configs-status");
    let compact = cx.debug_bounds("run-config-list").unwrap().size.width;
    let node = cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let id = save(
                app,
                &"LongFrontendName".repeat(6),
                Template::NodeScript {
                    manager: crate::run_configs::NodeManager::Pnpm,
                    script: "dev".into(),
                    args: vec![],
                },
            );
            cx.notify();
            id
        })
    });
    draw(cx);
    let expanded = cx.debug_bounds("run-config-list").unwrap().size.width;
    assert!(expanded > compact);
    let java_row = format!("run-list-Saved({java})-select").leak();
    let node_row = format!("run-list-Saved({node})-select").leak();
    for (query, java_visible, node_visible) in [
        ("LongFront", false, true),
        ("PNPM", false, true),
        ("springboot", true, false),
        ("missing", false, false),
    ] {
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(query);
        draw(cx);
        assert_eq!(cx.debug_bounds(java_row).is_some(), java_visible, "{query}");
        assert_eq!(cx.debug_bounds(node_row).is_some(), node_visible, "{query}");
        assert_eq!(
            cx.debug_bounds("run_configs.no_matches").is_some(),
            !java_visible && !node_visible
        );
        assert_eq!(
            cx.debug_bounds("run-config-list").unwrap().size.width,
            expanded
        );
    }
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("run-config-list").is_none());
    click(cx, "run-configs-status");
    assert!(cx.debug_bounds(java_row).is_some());
    assert!(cx.debug_bounds(node_row).is_some());
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert_eq!(app.toolbar_selected_run(&root).unwrap().id, java);
        assert_eq!(app.active_run_count(&root), 0);
    });
    cx.simulate_keystrokes("escape");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.delete_run_config(&root, java, cx).unwrap();
            app.delete_run_config(&root, node, cx).unwrap();
        })
    });
    draw(cx);
    assert_eq!(
        cx.debug_bounds("run-configs-status").unwrap().size.width,
        empty_width
    );
}
