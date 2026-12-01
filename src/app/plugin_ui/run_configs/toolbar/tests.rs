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
    click(cx, &format!("run-list-{:?}-restart", configs[1].key()));
    wait_for(&app, cx, &configs[1], true);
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
    // Removing the last saved configuration leaves an empty picker with a
    // management entry, and no direct launch control.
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
    assert!(cx.debug_bounds("run-toolbar-toggle-run").is_none());
    assert!(
        cx.debug_bounds(format!("run-list-{:?}-select", configs[3].key()).leak())
            .is_none()
    );
}
