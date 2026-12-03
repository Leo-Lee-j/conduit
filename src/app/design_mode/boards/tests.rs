use super::{ConduitApp, Event, WorkMode};
use gpui_kit::{Entity, TestAppContext, VisualTestContext, component::WindowExt as _, px, size};
use std::path::{Path, PathBuf};
use std::{fs, time::Duration};

fn fixture<'a>(
    cx: &'a mut TestAppContext,
    name: &str,
) -> (Entity<ConduitApp>, &'a mut VisualTestContext, PathBuf) {
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, name);
    let paths: Vec<_> = ["alpha/A.html", "beta/B.html"]
        .iter()
        .map(|entry| root.with_extension("boards").join(entry))
        .collect();
    for path in &paths {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "<html></html>").unwrap();
    }
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.set_work_mode(WorkMode::Design, window, cx);
            app.create_design(
                &root,
                "Compare".into(),
                "Compare two layouts".into(),
                vec![],
                window,
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_design(window, cx);
            app.add_design_boards(window, cx);
        })
    });
    cx.simulate_path_prompt_response(|options| {
        assert!(options.multiple);
        Some(paths)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
        })
    });
    cx.run_until_parked();
    (app, cx, root)
}

#[gpui_kit::test]
fn artboard_preview_starts_automatically_during_a_design_run(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "artboard-auto-preview");
    cx.simulate_resize(size(px(1400.), px(900.)));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.design_ui.close_preview();
            app.design_ui
                .compact
                .sync_width(window.viewport_size().width);
            let session = app.selected_session.unwrap();
            let sender = crate::app::queue::tests::running(app, session);
            let draft = app.input.read(cx).value().to_string();
            let epoch = app.design_ui.view_epoch;
            assert!(app.design_preview_visible(window, cx));
            app.poll_design(window, cx);
            assert!(app.design_ui.preview_auto_open_blocked);
            // VisualTestContext has no Win32 parent. The native open is attempted
            // and reports that error; this test does not claim to render a WebView.
            assert!(app.design_ui.error.is_some());
            assert_eq!(app.design_ui.view_epoch, epoch);
            assert_eq!(app.selected_session, Some(session));
            assert_eq!(app.input.read(cx).value().as_ref(), draft);
            assert!(!app.session_control.runs[&session].runtime.is_cancelled());

            // A failed initialization must not retry on every poll.
            app.design_ui.error = Some("keep the reported error".into());
            for _ in 0..3 {
                app.poll_design(window, cx);
                assert_eq!(
                    app.design_ui.error.as_deref(),
                    Some("keep the reported error")
                );
            }
            // The retry button still reaches the native open path.
            app.open_design_preview(window, cx);
            assert_ne!(
                app.design_ui.error.as_deref(),
                Some("keep the reported error")
            );

            app.design_ui.dismiss_preview();
            app.poll_design(window, cx);
            assert!(app.design_ui.preview.is_none());
            assert!(app.design_ui.error.is_none());
            // Returning to this project starts a new view, while its run survives.
            app.set_work_mode(WorkMode::Home, window, cx);
            app.poll_design(window, cx);
            assert!(!app.design_ui.preview_auto_open_blocked);
            app.set_work_mode(WorkMode::Design, window, cx);
            app.poll_design(window, cx);
            assert!(app.design_ui.preview_auto_open_blocked);
            assert!(!app.session_control.runs[&session].runtime.is_cancelled());
            drop(sender);
        });
    });
}

#[gpui_kit::test]
fn artboard_preview_waits_for_visible_artwork_and_a_stable_project(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "artboard-preview-visibility");
    cx.simulate_resize(size(px(866.), px(700.)));
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.design_ui.close_preview();
            app.design_ui
                .compact
                .sync_width(window.viewport_size().width);
            app.poll_design(window, cx);
            assert!(!app.design_ui.preview_auto_open_blocked);
            app.select_design_pane(super::super::compact::Pane::Artwork, window, cx);
            app.design_ui
                .compact
                .sync_width(window.viewport_size().width);

            app.settings_ui.open = true;
            app.poll_design(window, cx);
            assert!(!app.design_ui.preview_auto_open_blocked);
            app.settings_ui.open = false;
            window.open_dialog(cx, |dialog, _, _| dialog.title("Covered artwork"));
            app.poll_design(window, cx);
            assert!(!app.design_ui.preview_auto_open_blocked);
            window.close_dialog(cx);
            app.design_ui.busy = true;
            app.poll_design(window, cx);
            assert!(!app.design_ui.preview_auto_open_blocked);
            app.design_ui.busy = false;

            let session = app.selected_session.take();
            app.poll_design(window, cx);
            assert!(!app.design_ui.preview_auto_open_blocked);
            app.selected_session = session;
            app.poll_design(window, cx);
            assert!(app.design_ui.preview_auto_open_blocked);
        });
    });
}

#[gpui_kit::test]
fn artboard_picker_restarts_a_dismissed_preview_without_losing_its_result(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "artboard-preview-picker");
    cx.simulate_resize(size(px(1400.), px(900.)));
    let replacement = root.with_extension("boards").join("replacement.html");
    fs::write(&replacement, "<html>replacement</html>").unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.design_ui.close_preview();
            app.design_ui
                .compact
                .sync_width(window.viewport_size().width);
            let epoch = app.design_ui.view_epoch;
            app.choose_design_file(window, cx);
            // An automatic first open must not invalidate an outstanding picker.
            app.poll_design(window, cx);
            assert_eq!(app.design_ui.view_epoch, epoch);
        });
    });
    cx.simulate_path_prompt_response(|_| Some(vec![replacement.clone()]));
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert_eq!(
                app.design_project().unwrap().entry.as_deref(),
                Some(Path::new("replacement.html"))
            );
            app.poll_design(window, cx);
            assert!(app.design_ui.preview_auto_open_blocked);
            app.design_ui.dismiss_preview();
            app.choose_design_file(window, cx);
        });
    });
    cx.simulate_path_prompt_response(|_| Some(vec![replacement]));
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.poll_design(window, cx);
            assert!(app.design_ui.preview_auto_open_blocked);
            assert!(app.design_ui.error.is_some());
        });
    });
}

#[gpui_kit::test]
fn artboard_selection_invalidates_capture_even_after_switching_back(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "artboard-capture");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            let epoch = app.design_ui.view_epoch;
            let project = app.design_project().unwrap().id;
            let session = app.selected_session;
            let draft = app.input.read(cx).value().to_string();
            app.capture_design(window, cx);
            assert!(app.design_ui.busy);
            app.select_design_board(1, window, cx);
            app.select_design_board(0, window, cx);
            assert!(!app.design_board_view_matches(project, epoch));
            assert_eq!(session, app.selected_session);
            assert_eq!(app.input.read(cx).value().as_ref(), draft);
            assert!(app.design_ui.preview.is_none());
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(!app.design_ui.busy);
            assert!(app.design_project().unwrap().revisions.is_empty());
            app.select_design_board(1, window, cx);
            app.capture_design(window, cx);
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let app = app.read(cx);
        let project = app.design_project().unwrap();
        let revision = project.viewed().unwrap();
        assert!(
            revision.snapshot_root.starts_with(
                project
                    .revisions_directory(crate::store::Store::path().parent().unwrap())
                    .unwrap()
                    .canonicalize()
                    .unwrap()
            )
        );
        assert_eq!(revision.entry, Path::new("B.html"));
        assert!(
            crate::design::handoff_prompt(project, revision)
                .contains(&revision.entry_path().display().to_string())
        );
    });
}

// Drive the ordinary composer, save barrier and actual Claude stdio protocol with an offline peer.
#[gpui_kit::test]
fn artboard_context_reaches_only_design_engine_messages(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "artboard-wire");
    fs::write(root.join("offline.cmd"), concat!("@echo off\r\n> launch.txt echo %*\r\n> cwd.txt echo %CD%\r\n",
        "powershell.exe -NoProfile -NonInteractive -Command \"",
        "$null = [Console]::ReadLine(); ",
        "[Console]::WriteLine((@{type='control_response';response=@{request_id='conduit-init';subtype='success'}} | ConvertTo-Json -Compress)); ",
        "[IO.File]::WriteAllText('wire.json',[Console]::ReadLine()); ",
        "[Console]::WriteLine((@{type='result';subtype='success';is_error=$false} | ConvertTo-Json -Compress))\"\r\n"
    )).unwrap();
    const TEXT: &str = "Compare these variants";
    for design in [true, false] {
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                if design {
                    app.select_design_board(1, window, cx);
                } else {
                    app.set_work_mode(WorkMode::Coding, window, cx);
                }
                let id = app.selected_session.unwrap();
                assert_eq!(app.store.design.conversation_owner(id).is_some(), design);
                app.input
                    .update(cx, |input, cx| input.set_value(TEXT, window, cx));
                app.send_prompt(window, cx);
                app.persistence.flush();
                app.poll_pending_sends(window, cx);
                assert_eq!(app.session(id).unwrap().messages.last().unwrap().text, TEXT);
                let runtime = &app.session_control.runs[&id].runtime;
                loop {
                    if let Event::Finished { error, cancelled } = runtime
                        .events
                        .recv_timeout(Duration::from_secs(20))
                        .unwrap()
                    {
                        assert!(!cancelled);
                        assert_eq!(error, None);
                        break;
                    }
                }
            })
        });
        let execution = cx.update(|_, cx| {
            let app = app.read(cx);
            app.design_execution_directory(app.selected_session, &root)
                .unwrap()
        });
        assert_eq!(
            PathBuf::from(
                fs::read_to_string(execution.join("cwd.txt"))
                    .unwrap()
                    .trim()
            )
            .canonicalize()
            .unwrap(),
            execution.canonicalize().unwrap()
        );
        let wire: serde_json::Value =
            serde_json::from_slice(&fs::read(execution.join("wire.json")).unwrap()).unwrap();
        assert_eq!(wire["type"], "user");
        let content = wire["message"]["content"].as_str().unwrap();
        if design {
            let context: serde_json::Value =
                serde_json::from_str(content.lines().nth(1).unwrap()).unwrap();
            assert_eq!(context["selected_working_artboard"], "B.html");
            let board_directory = cx.update(|_, cx| {
                app.read(cx)
                    .design_project()
                    .unwrap()
                    .source_root
                    .clone()
                    .unwrap()
            });
            assert_eq!(
                context["working_directory"],
                serde_json::json!(board_directory)
            );
            assert!(board_directory.starts_with(&execution));
            assert_eq!(context["source_workspace"], serde_json::json!(root));
            assert!(!root.join("wire.json").exists());
            assert_eq!(context["entry"], "B.html");
            assert_eq!(context["other_artboards"][0]["name"], "A.html");
            assert_eq!(context["other_artboards"][0]["entry"], "A.html");
            assert!(content.contains(".conduit-artboards.json"));
            assert!(content.contains(r#"{"entries":["A.html","B.html"]}"#));
            assert!(content.ends_with(TEXT));
        } else {
            assert_eq!(content, TEXT);
        }
        let launch = fs::read_to_string(execution.join("launch.txt")).unwrap();
        assert!(!launch.contains("--add-dir"));
        if design {
            cx.update(|_, cx| {
                let app = app.read(cx);
                let id = app.selected_session.unwrap();
                assert!(
                    app.design_execution_directory(Some(id), Path::new("C:/other"))
                        .is_err()
                );
                assert_eq!(
                    app.design_turn_prompt(
                        id,
                        &root,
                        &crate::commands::RequestIntent::Discover,
                        TEXT.into()
                    ),
                    TEXT
                );
            });
        }
        fs::remove_file(execution.join("wire.json")).unwrap();
    }
}
