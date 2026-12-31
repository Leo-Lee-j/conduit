use super::{
    ConduitApp, ModelChannel, PermissionLevel, Preset, Provider, ReasoningEffort, SessionDraft,
    Store, Workspace,
};
use gpui_kit::{AppContext as _, TestAppContext};

#[gpui_kit::test]
fn turn_verification_only_offers_successful_edits_of_the_idle_latest_turn(cx: &mut TestAppContext) {
    use crate::run_configs::{RunConfig, Template};
    let _locale = crate::test_support::scoped("en");
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "turn-verification");
    cx.update(|_,cx| app.update(cx, |app,cx| {
        app.startup = None;
        app.store.workflow.run_configs.push(RunConfig {
            id: 1, workspace: root, cwd: "src".into(), name: "Check".into(), env: vec![], ready: None,
            template: Template::Command { program: "cargo".into(), args: vec!["test".into()] },
        });
        app.session_mut(1).unwrap().messages = serde_json::from_value(serde_json::json!([
            {"key":"u","kind":"User","text":"change"},
            {"key":"edit","kind":"Tool","text":"Write","input":serde_json::json!({"file_path":"src/lib.rs","content":"new"}).to_string(),"status":"已失败"}
        ])).unwrap();
        assert!(app.turn_stats_tags(1,cx).is_none());
        app.session_mut(1).unwrap().messages[1].status = "已完成".into();
        assert!(app.turn_stats_tags(1,cx).is_some());
        let _sender = crate::app::queue::tests::running(app,1);
        assert!(app.turn_stats_tags(1,cx).is_none());
        app.session_control.runs.remove(&1);
        let next = serde_json::from_value(serde_json::json!({"key":"u2","kind":"User","text":"next"})).unwrap();
        app.session_mut(1).unwrap().messages.push(next);
        assert!(app.turn_stats_tags(1,cx).is_none());
    }));
}

#[gpui_kit::test]
fn handoff_saves_pinned_notes_and_restores_the_source_after_reopening(cx: &mut TestAppContext) {
    let _locale = crate::test_support::scoped("en");
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "pinned-handoff");
    let panel = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.activate_workflow(window, cx);
            app.workflow_panels[&root].clone()
        })
    });
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.notes.update(cx, |input, cx| {
                input.set_value("keep public API", window, cx)
            });
            panel.save_handoff_notes(cx);
            assert!(panel.error.is_none());
            panel.notes.update(cx, |input, cx| {
                input.set_value("过".repeat(6000), window, cx)
            });
            panel.save_handoff_notes(cx);
            assert!(panel.error.is_some());
        });
        let reopened = app.update(cx, |app, cx| {
            let data = serde_json::to_vec(app.session(1).unwrap()).unwrap();
            *app.session_mut(1).unwrap() = serde_json::from_slice(&data).unwrap();
            app.workflow_panels.remove(&root);
            app.activate_workflow(window, cx);
            app.workflow_panels[&root].clone()
        });
        reopened.update(cx, |panel, cx| {
            assert_eq!(panel.notes.read(cx).value().as_ref(), "keep public API");
            panel
                .notes
                .update(cx, |input, cx| input.set_value("", window, cx));
            panel.save_handoff_notes(cx);
            assert!(panel.error.is_none());
        });
        assert!(app.read(cx).session(1).unwrap().handoff.is_empty());
        assert!(app.read(cx).session(2).unwrap().handoff.is_empty());
    });
}

#[gpui_kit::test]
fn handoff_compaction_is_success_bound_and_appends_once_without_dropping_files(
    cx: &mut TestAppContext,
) {
    use crate::app::{Event, queue::tests::running};
    let _locale = crate::test_support::scoped("en");
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "recovery-handoff");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.session_mut(1).unwrap().handoff.notes = "Keep the API".into();
            app.session_mut(1).unwrap().messages = serde_json::from_value(serde_json::json!([
                {"key":"u","kind":"User","text":"fix parser"}
            ]))
            .unwrap();
            for (failed, cancelled) in
                [(true, false), (false, true), (false, false), (false, false)]
            {
                let sender = running(app, 1);
                let ticket = app.session_control.runs[&1].usage_key.clone();
                sender.send(Event::ContextCompacted).unwrap();
                sender.send(Event::ContextCompacted).unwrap();
                sender
                    .send(Event::Finished {
                        error: failed.then(|| "failed".into()),
                        cancelled,
                    })
                    .unwrap();
                app.poll_streams(window, cx);
                let state = &app.session(1).unwrap().handoff;
                if failed || cancelled {
                    assert!(state.pending_compaction.is_none());
                    continue;
                }
                assert_eq!(state.pending_compaction.as_deref(), Some(ticket.as_str()));
                let data = serde_json::to_vec(state).unwrap();
                app.session_mut(1).unwrap().handoff = serde_json::from_slice(&data).unwrap();
                let text = crate::workflow::recovery(&root, app.session(1).unwrap(), &[]).unwrap();
                assert!(text.contains("Keep the API") && text.contains("fix parser"));
                app.selected_session = Some(2);
                assert!(app.append_recovery(1, &ticket, &text, window, cx).is_err());
                app.selected_session = Some(1);
                app.input
                    .update(cx, |input, cx| input.set_value("original", window, cx));
                assert!(app.attach_paths(&[root.join("offline.cmd")], window, cx));
                let too_long = "x".repeat(crate::commands::MAX_INPUT_BYTES);
                let error = app
                    .append_recovery(1, &ticket, &too_long, window, cx)
                    .unwrap_err();
                assert!(error.contains("10")); // original + two line breaks
                assert_eq!(app.input.read(cx).value().as_ref(), "original");
                assert!(app.append_recovery(1, "stale", &text, window, cx).is_err());
                assert!(app.append_recovery(1, &ticket, &text, window, cx).is_ok());
                assert!(app.append_recovery(1, &ticket, &text, window, cx).is_err());
                assert_eq!(
                    app.input.read(cx).value().as_ref(),
                    format!("original\n\n{text}")
                );
                assert_eq!(app.current_files().unwrap().references.len(), 1);
                assert!(app.session_control.runs.is_empty());
            }
        })
    });
}

#[gpui_kit::test]
fn handoff_drafts_follow_the_selected_session_and_restore_on_return(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "workflow-handoff-sources");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            // Opening the workspace before selecting a session must not pin None.
            app.selected_session = None;
            app.activate_workflow(window, cx);
            let panel = app.workflow_panels[&root].clone();
            assert_eq!(panel.read(cx).source_session, None);
            app.selected_session = Some(1);
            app.activate_workflow(window, cx);
            assert_eq!(panel.read(cx).source_session, Some(1));
            panel.update(cx, |panel, cx| {
                panel
                    .through
                    .update(cx, |input, cx| input.set_value("1", window, cx));
                panel.context.update(cx, |input, cx| {
                    input.set_value("edited handoff A", window, cx)
                });
                panel
                    .notes
                    .update(cx, |input, cx| input.set_value("decision A", window, cx));
            });
            let mut second = app.session(1).unwrap().clone();
            second.id = 3;
            app.store.workspaces[0].sessions.push(second);
            app.selected_session = Some(3);
            app.activate_workflow(window, cx);
            assert_eq!(panel.read(cx).source_session, Some(3));
            assert!(panel.read(cx).context.read(cx).value().is_empty());
            assert!(panel.read(cx).notes.read(cx).value().is_empty());
            panel.read(cx).context.clone().update(cx, |input, cx| {
                input.set_value("edited handoff B", window, cx)
            });
            app.selected_session = Some(1);
            app.activate_workflow(window, cx);
            assert_eq!(panel.read(cx).source_session, Some(1));
            assert_eq!(
                panel.read(cx).context.read(cx).value().as_ref(),
                "edited handoff A"
            );
            assert_eq!(panel.read(cx).through.read(cx).value().as_ref(), "1");
            assert_eq!(panel.read(cx).notes.read(cx).value().as_ref(), "decision A");
            app.selected_session = Some(3);
            app.activate_workflow(window, cx);
            assert_eq!(
                panel.read(cx).context.read(cx).value().as_ref(),
                "edited handoff B"
            );
        })
    });
}

#[gpui_kit::test]
fn sidebar_drafts_survive_close_and_workspace_switches(cx: &mut TestAppContext) {
    use conduit::plugins::{builtins, ids::ViewId};
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "workflow-sidebar-drafts");
    let other = root.join("other");
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            let id = ViewId::new(builtins::WORKFLOW).unwrap();
            assert!(app.open_right_view(&id, window, cx));
            let panel = app.workflow_panels[&root].clone();
            panel.read(cx).title.clone().update(cx, |input, cx| {
                input.set_value("unfinished task", window, cx)
            });
            app.close_right_view(window, cx);
            assert!(app.open_right_view(&id, window, cx));
            assert_eq!(app.workflow_panels[&root], panel);
            assert_eq!(
                panel.read(cx).title.read(cx).value().as_ref(),
                "unfinished task"
            );
            app.switch(1, None, window, cx);
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert!(app.plugins.right_is(builtins::WORKFLOW));
            let second = app.workflow_panels[&other].read(cx);
            assert_eq!(second.workspace, other);
            assert!(second.title.read(cx).value().is_empty());
            app.switch(0, Some(1), window, cx);
            let first = app.workflow_panels[&root].read(cx);
            assert_eq!(first.title.read(cx).value().as_ref(), "unfinished task");
            assert!(app.session_control.runs.is_empty());
        });
    });
}

#[gpui_kit::test]
fn reply_without_native_boundary_opens_context_handoff(cx: &mut TestAppContext) {
    use crate::app::queue::tests::fixture;
    use gpui_kit::{Modifiers, MouseButton};

    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "reply-branch-open");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.session_mut(1).unwrap().messages = serde_json::from_value(serde_json::json!([
                {"key":"user","kind":"User","text":"first"},
                {"key":"reply","kind":"Assistant","text":"answer"},
                {"key":"later","kind":"User","text":"later"}
            ]))
            .unwrap();
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    let point = cx.debug_bounds("reply-branch-button-1").unwrap().center();
    cx.simulate_mouse_move(point, None, Modifiers::default());
    cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    cx.update(|window, _| {
        assert!(
            gpui_kit::base::test_support::find(window, &[], &"native-fork-create".into()).is_some()
        );
    });
}

#[gpui_kit::test]
fn reply_branch_confirmation_cancels_and_rejects_changed_boundaries(cx: &mut TestAppContext) {
    use crate::app::queue::tests::fixture;
    use gpui_kit::{Modifiers, MouseButton, component::WindowExt as _};

    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "branch-confirmation");
    let (original, next_id) = cx.update(|window, cx| {
        app.update(cx, |this, cx| {
            this.startup = None;
            let source = this.session_mut(1).unwrap();
            source.provider = Provider::Codex;
            source.messages = serde_json::from_value(serde_json::json!([
                {"key":"user", "kind":"User", "text":"question"},
                {"key":"reply", "kind":"Assistant", "text":"answer"}
            ]))
            .unwrap();
            crate::branching::record(source, "queue-first".into(), "turn".into());
            let original = serde_json::to_value(source).unwrap();
            this.input.update(cx, |input, cx| {
                input.set_value("unfinished draft", window, cx)
            });
            (original, this.next_id)
        })
    });
    for scenario in 0..3 {
        cx.update(|window, cx| {
            app.update(cx, |this, cx| this.branch_from_message(1, 1, window, cx));
            let _ = window.draw(cx);
            assert!(window.has_active_dialog(cx));
        });
        if scenario == 2 {
            cx.update(|_, cx| {
                app.update(cx, |this, _| {
                    this.session_mut(1).unwrap().branching.points[0]
                        .request
                        .last_turn_id = "replacement".into();
                });
            });
            cx.simulate_keystrokes("enter");
        } else if scenario == 1 {
            cx.simulate_keystrokes("escape");
        } else {
            let cancel = cx.update(|window, _| {
                gpui_kit::base::test_support::find(window, &[], &"cancel".into())
                    .unwrap()
                    .bounds()
                    .center()
            });
            cx.simulate_mouse_move(cancel, None, Modifiers::default());
            cx.simulate_mouse_down(cancel, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(cancel, MouseButton::Left, Modifiers::default());
        }
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx));
            app.update(cx, |this, _| {
                assert_eq!(this.next_id, next_id);
                assert_eq!(this.selected_session, Some(1));
                assert!(this.session_control.runs.is_empty());
                assert!(this.workflow_panels.is_empty());
                if scenario == 2 {
                    assert!(
                        this.notifications
                            .center
                            .records()
                            .iter()
                            .any(|notice| { notice.message == super::label("branching.changed") })
                    );
                    this.session_mut(1).unwrap().branching.points[0]
                        .request
                        .last_turn_id = "turn".into();
                }
                assert_eq!(
                    serde_json::to_value(this.session(1).unwrap()).unwrap(),
                    original
                );
            });
            assert_eq!(
                app.read(cx).input.read(cx).value().as_ref(),
                "unfinished draft"
            );
        });
    }
}

#[gpui_kit::test]
fn native_branch_failure_is_visible_and_keeps_retry_in_the_conversation(cx: &mut TestAppContext) {
    use crate::app::queue::tests::{fixture, running};
    use crate::{branching, commands::RequestIntent, protocol::Event};
    use gpui_kit::component::WindowExt as _;
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "native-branch-failure");
    cx.update(|window, cx| {
        app.update(cx, |this, cx| {
            this.persistence.flush();
            this.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            this.startup = None;
            let source = this.session_mut(1).unwrap();
            source.provider = Provider::Codex;
            source.messages = serde_json::from_value(serde_json::json!([
                {"key":"user", "kind":"User", "text":"question"},
                {"key":"reply", "kind":"Assistant", "text":"answer"}
            ]))
            .unwrap();
            branching::record(source, "queue-first".into(), "turn".into());
            let fork = branching::prepare(source, 2, 3, 100).unwrap();
            let request = branching::request(&fork).unwrap();
            this.store.workspaces[0].sessions.insert(0, fork);
            this.switch(0, Some(3), window, cx);
            let sender = running(this, 3);
            this.session_control.runs.get_mut(&3).unwrap().intent = RequestIntent::Fork(request);
            sender
                .send(Event::Finished {
                    error: Some("无法创建分支：所选轮次不存在".into()),
                    cancelled: false,
                })
                .unwrap();
            this.poll_streams(window, cx);
            assert!(this.branch_status(3, cx).is_some());
            assert!(branching::request(this.session(3).unwrap()).is_ok());
            let notice = this
                .notifications
                .center
                .records()
                .iter()
                .find(|notice| notice.title == "创建对话分支失败")
                .unwrap();
            assert!(notice.message.contains("所选轮次不存在"));
            this.poll_notifications(window, cx);
            assert!(!window.notifications(cx).is_empty());
            assert!(this.workflow_panels.is_empty());
        });
    });
}

#[gpui_kit::test]
fn native_branch_completion_binds_history_without_dispatching_work(cx: &mut TestAppContext) {
    use crate::app::queue::tests::{fixture, running};
    use crate::{branching, commands::RequestIntent, protocol::Event};
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "native-branch-completion");
    cx.update(|window, cx| {
        app.update(cx, |this, cx| {
            this.persistence.flush();
            this.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            let source = this.session_mut(1).unwrap();
            source.provider = Provider::Codex;
            source.messages = serde_json::from_value(serde_json::json!([
                {"key":"user","kind":"User","text":"first"},
                {"key":"reply","kind":"Assistant","text":"answer"}
            ]))
            .unwrap();
            let sender = running(this, 1);
            sender
                .send(Event::NativeTurnCompleted {
                    thread_id: "queue-first".into(),
                    turn_id: "completed-turn".into(),
                })
                .unwrap();
            sender
                .send(Event::Finished {
                    error: None,
                    cancelled: false,
                })
                .unwrap();
            this.poll_streams(window, cx);
            let source = this.session(1).unwrap();
            assert_eq!(
                branching::point_at(source, 2).unwrap().request.last_turn_id,
                "completed-turn"
            );
            let fork = branching::prepare(source, 2, 3, 100).unwrap();
            let request = branching::request(&fork).unwrap();
            this.store.workspaces[0].sessions.insert(0, fork);
            let sender = running(this, 3);
            this.session_control.runs.get_mut(&3).unwrap().intent = RequestIntent::Fork(request);
            this.store
                .scheduler
                .add(
                    Preset {
                        id: 1,
                        workspace: root,
                        name: "On completion".into(),
                        prompt: "must not run on fork".into(),
                        provider: Provider::Codex,
                        channel: ModelChannel::Cli,
                        model: None,
                        effort: ReasoningEffort::Default,
                        acp_variant: None,
                        permission: PermissionLevel::ReadOnly,
                        skills: vec![],
                        mcp_servers: vec![],
                        archived: false,
                    },
                    None,
                    0,
                )
                .unwrap();
            this.queued_messages.insert(
                3,
                crate::store::QueuedMessage {
                    text: "must not automatically send".into(),
                    references: vec![],
                    paused: None,
                },
            );
            let observations = this.store.usage_ledger.observations.len();
            sender.send(Event::NativeId("native-fork".into())).unwrap();
            sender
                .send(Event::Finished {
                    error: None,
                    cancelled: false,
                })
                .unwrap();
            this.poll_streams(window, cx);
            let fork = this.session(3).unwrap();
            assert_eq!(fork.native_id.as_deref(), Some("native-fork"));
            assert_eq!(
                branching::point_at(fork, 2).unwrap().request.thread_id,
                "native-fork"
            );
            assert!(!this.session_fork_pending(3));
            assert!(this.session_control.runs.is_empty());
            assert!(this.store.scheduler.runs.is_empty());
            assert_eq!(this.store.usage_ledger.observations.len(), observations);
            assert!(this.queued_messages.contains_key(&3));
            assert_eq!(
                this.session(1).unwrap().native_id.as_deref(),
                Some("queue-first")
            );
            this.persistence.flush();
        })
    });
}

#[gpui_kit::test]
fn preset_sessions_preserve_the_source_draft_and_never_reuse_native_context(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    cx.update(gpui_kit::init);
    let workspace = std::env::temp_dir().join("conduit-workflow-test");
    cx.add_window_view(|window, cx| {
        let view = cx.new(|cx| {
            let mut source = crate::app::tests::session();
            source.native_id = Some("source-native-id".into());
            let store = Store {
                workspaces: vec![Workspace {
                    path: workspace.clone(),
                    sessions: vec![source],
                }],
                ..Default::default()
            };
            let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.switch(0, Some(1), window, cx);
            app.input.update(cx, |input, cx| {
                input.set_value("original draft", window, cx)
            });
            let mut preset = Preset {
                id: 1,
                workspace: workspace.clone(),
                name: "Review".into(),
                prompt: "review this change".into(),
                provider: Provider::Codex,
                channel: ModelChannel::Cli,
                model: Some("preset-model".into()),
                effort: ReasoningEffort::High,
                acp_variant: None,
                permission: PermissionLevel::ReadOnly,
                skills: vec!["review-skill".into()],
                mcp_servers: vec!["docs-server".into()],
                archived: false,
            };
            let id = app
                .workflow_session(
                    SessionDraft {
                        workspace: &workspace,
                        provider: preset.provider,
                        title: &preset.name,
                        prompt: &preset.prompt,
                        preset: Some(&preset),
                    },
                    window,
                    cx,
                )
                .unwrap();
            assert_eq!(app.drafts[&1], "original draft");
            let prompt = preset.composed_prompt(true);
            assert_eq!(app.input.read(cx).value().as_ref(), prompt);
            assert_eq!(app.drafts[&id], prompt);
            let session = app.session(id).unwrap();
            assert!(session.native_id.is_none());
            assert!(session.messages.is_empty());
            assert_eq!(session.permission, PermissionLevel::ReadOnly);
            assert_eq!(session.model.as_deref(), Some("preset-model"));
            assert_eq!(session.reasoning_effort, ReasoningEffort::High);
            assert!(app.session_control.runs.is_empty());
            let count = app.store.workspaces[0].sessions.len();
            preset.workspace = workspace.join("other");
            assert!(
                app.workflow_session(
                    SessionDraft {
                        workspace: &workspace,
                        provider: preset.provider,
                        title: &preset.name,
                        prompt: &preset.prompt,
                        preset: Some(&preset)
                    },
                    window,
                    cx
                )
                .is_err()
            );
            assert_eq!(app.store.workspaces[0].sessions.len(), count);
            app.persistence.flush();
            app.writable = false;
            app
        });
        gpui_kit::component::Root::new(view, window, cx)
    });
}

#[gpui_kit::test]
fn preset_editor_preserves_configuration_until_explicit_sync(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "review-preset-source");
    let panel = cx.update(|window, cx| {
        app.update(cx, |this, cx| {
            this.persistence.flush();
            this.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            this.startup = None;
            this.session_mut(1).unwrap().model = Some("model-A".into());
            let mut second = this.session(1).unwrap().clone();
            second.id = 3;
            second.model = Some("model-B".into());
            this.store.workspaces[0].sessions.push(second);
            this.next_id = 4;
            this.activate_workflow(window, cx);
            this.close_right_view(window, cx);
            this.switch(0, Some(3), window, cx);
            this.open_right_view(
                &conduit::plugins::ids::ViewId::new(conduit::plugins::builtins::WORKFLOW).unwrap(),
                window,
                cx,
            );
            this.workflow_panels[&root].clone()
        })
    });
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel.preset_name.update(cx, |input, cx| {
                input.set_value("current configuration", window, cx)
            });
            panel
                .preset_prompt
                .update(cx, |input, cx| input.set_value("review", window, cx));
            panel.preset_extensions.skills.update(cx, |input, cx| {
                input.set_value("review, docs，review", window, cx)
            });
            panel.save_preset(cx);
            assert!(panel.error.is_none(), "{:?}", panel.error);
        })
    });
    cx.update(|window, cx| {
        let saved = app.read(cx).store.workflow.presets.last().unwrap().clone();
        assert_eq!(saved.model.as_deref(), Some("model-B"));
        assert_eq!(saved.skills, ["review", "docs"]);
        let current = app.update(cx, |this, _| {
            let session = this.session_mut(3).unwrap();
            session.model = Some("model-C".into());
            session.permission = PermissionLevel::ReadOnly;
            session.clone()
        });
        panel.update(cx, |panel, cx| {
            panel.edit_preset(Some(saved.id), window, cx);
            assert_eq!(
                panel.preset_extensions.skills.read(cx).value().as_ref(),
                "review, docs"
            );
            panel
                .preset_extensions
                .mcp
                .update(cx, |input, cx| input.set_value("docs-server", window, cx));
            panel.save_preset(cx);
            assert!(panel.error.is_none(), "{:?}", panel.error);
        });
        let store = &app.read(cx).store.workflow.presets;
        assert_eq!(store.len(), 1);
        let edited = &store[0];
        assert_eq!(edited.id, saved.id);
        assert_eq!(edited.provider, saved.provider);
        assert_eq!(edited.channel, saved.channel);
        assert_eq!(edited.model, saved.model);
        assert_eq!(edited.effort, saved.effort);
        assert_eq!(edited.acp_variant, saved.acp_variant);
        assert_eq!(edited.permission, saved.permission);
        assert_eq!(edited.mcp_servers, ["docs-server"]);
        panel.update(cx, |panel, cx| {
            panel.preset_extensions.sync_route = true;
            panel.save_preset(cx);
            assert!(panel.error.is_none(), "{:?}", panel.error);
            assert!(!panel.preset_extensions.sync_route);
        });
        let synced = &app.read(cx).store.workflow.presets[0];
        assert_eq!(synced.model, current.model);
        assert_eq!(synced.permission, current.permission);
        assert_eq!(synced.mcp_servers, ["docs-server"]);
    });
    cx.update(|_, cx| {
        app.update(cx, |this, _| {
            this.persistence.flush();
            this.writable = false;
        })
    });
}

#[gpui_kit::test]
fn preset_discovery_refresh_replaces_pending_scan(cx: &mut TestAppContext) {
    use crate::extensions::{Catalog, Context, Entry, Kind, Probe};
    let _locale = crate::test_support::scoped("en");
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "preset-discovery-refresh");
    let (panel, preset) = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.activate_workflow(window, cx);
            let preset = Preset {
                id: 1,
                workspace: root.clone(),
                name: "Review".into(),
                prompt: "Review the change".into(),
                provider: Provider::Codex,
                channel: ModelChannel::Cli,
                model: None,
                effort: ReasoningEffort::Default,
                acp_variant: None,
                permission: PermissionLevel::ReadOnly,
                skills: vec!["old-skill".into(), "new-skill".into()],
                mcp_servers: vec![],
                archived: false,
            };
            (app.workflow_panels[&root].clone(), preset)
        })
    });
    let context = Context {
        engine: Provider::Codex,
        workspace: Some(root),
        cli_path: None,
    };
    let (old, sender) = Probe::test_pending(context.clone());
    let entry = |name: &str| Entry {
        name: name.into(),
        kind: Kind::Skill,
        description: String::new(),
        path: Default::default(),
        scope: "workspace".into(),
        disabled: false,
        transport: String::new(),
        target: String::new(),
    };
    panel.update(cx, |panel, cx| {
        panel.load_preset_extensions(
            Provider::Codex,
            false,
            |target| {
                assert_eq!(target, context);
                old
            },
            cx,
        );
        panel.load_preset_extensions(Provider::Codex, false, |_| panic!("duplicate scan"), cx);
    });
    cx.run_until_parked();
    panel.update(cx, |panel, cx| {
        panel.load_preset_extensions(
            Provider::Codex,
            true,
            |target| {
                assert_eq!(target, context);
                Probe::ready(
                    target,
                    Catalog {
                        entries: vec![entry("new-skill")],
                        ..Default::default()
                    },
                )
            },
            cx,
        );
        assert!(panel.preset_extension_warning(&preset).is_none());
    });
    let _ = sender.send(Catalog {
        entries: vec![entry("old-skill")],
        ..Default::default()
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let warning = panel.read_with(cx, |panel, _| {
            panel.preset_extension_warning(&preset).unwrap()
        });
        assert!(warning.contains("old-skill"));
        assert!(!warning.contains("new-skill"));
    });
}

#[gpui_kit::test]
fn message_handoff_preserves_task_and_preset_drafts(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "review-draft-loss");
    let panel = cx.update(|window, cx| {
        app.update(cx, |this, cx| {
            this.persistence.flush();
            this.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            this.startup = None;
            this.session_mut(1).unwrap().messages = serde_json::from_value(serde_json::json!([
                {"key":"user","kind":"User","text":"question"},
                {"key":"assistant","kind":"Assistant","text":"answer"}
            ]))
            .unwrap();
            this.activate_workflow(window, cx);
            this.workflow_panels[&root].clone()
        })
    });
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel
                .title
                .update(cx, |input, cx| input.set_value("unsaved task", window, cx));
            panel.preset_prompt.update(cx, |input, cx| {
                input.set_value("unsaved template", window, cx)
            });
        })
    });
    cx.update(|window, cx| {
        app.update(cx, |this, cx| {
            this.open_handoff_at(1, 1, window, cx);
            this.persistence.flush();
            this.writable = false;
            let panel = this.workflow_panels[&root].read(cx);
            assert_eq!(panel.title.read(cx).value().as_ref(), "unsaved task");
            assert_eq!(
                panel.preset_prompt.read(cx).value().as_ref(),
                "unsaved template"
            );
        })
    });
}

#[gpui_kit::test]
fn handoff_reopening_an_edited_draft_requires_consent_and_retains_both_boundaries(
    cx: &mut TestAppContext,
) {
    use gpui_kit::component::WindowExt;
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "handoff-alternate");
    let panel = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.startup = None;
            app.writable = false;
            app.session_mut(1).unwrap().messages = serde_json::from_value(serde_json::json!([
                {"key":"request","kind":"User","text":"Build"},
                {"key":"reply","kind":"Assistant","text":"Later reply"}
            ]))
            .unwrap();
            app.open_handoff_at(1, 1, window, cx);
            let panel = app.workflow_panels[&root].clone();
            panel
                .read(cx)
                .context
                .clone()
                .update(cx, |input, cx| input.set_value("user edit", window, cx));
            panel
        })
    });
    for key in ["escape", "enter"] {
        cx.update(|window, cx| {
            app.update(cx, |app, cx| app.open_handoff_at(1, 0, window, cx));
            let _ = window.draw(cx);
            assert!(window.has_active_dialog(cx));
            assert_eq!(
                panel.read(cx).context.read(cx).value().as_ref(),
                "user edit"
            );
            assert_eq!(panel.read(cx).through.read(cx).value().as_ref(), "2");
        });
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
    }
    cx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            assert_eq!(p.through.read(cx).value().as_ref(), "1");
            assert!(!p.context.read(cx).value().contains("Later reply"));
            p.swap_handoff(window, cx);
            assert_eq!(p.through.read(cx).value().as_ref(), "2");
            assert_eq!(p.context.read(cx).value().as_ref(), "user edit");
        })
    });
}

#[gpui_kit::test]
fn structured_handoff_uses_both_entry_points_and_creates_only_an_editable_draft(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::scoped("en");
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "structured-handoff");
    let panel = cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.startup = None;
            app.session_mut(1).unwrap().messages = serde_json::from_value(serde_json::json!([
                {"key":"request","kind":"User","text":"Preserve public APIs"},
                {"key":"answer","kind":"Assistant","text":"Review cancellation next"}
            ]))
            .unwrap();
            app.store.workflow.tasks.push(crate::workflow::WorkItem {
                id: 12,
                workspace: root.clone(),
                title: "Linked task".into(),
                goal: "Preserve drafts".into(),
                branch: None,
                sessions: vec![1],
                criteria: vec![],
                status: crate::workflow::TaskStatus::Active,
                archived: false,
                created_at: 1,
                origin: None,
                check_source: None,
                acceptance_revision: 1,
                acceptance_history: vec![],
            });
            app.input
                .update(cx, |input, cx| input.set_value("source draft", window, cx));
            app.open_handoff_at(1, 1, window, cx);
            let panel = app.workflow_panels[&root].clone();
            panel.read(cx).notes.clone().update(cx, |input, cx| {
                input.set_value("Keep the API stable", window, cx)
            });
            app.open_handoff_at(1, 1, window, cx);
            assert!(
                panel
                    .read(cx)
                    .context
                    .read(cx)
                    .value()
                    .contains("> Keep the API stable")
            );
            assert!(
                panel
                    .read(cx)
                    .context
                    .read(cx)
                    .value()
                    .contains("Preserve drafts")
            );
            panel
        })
    });
    cx.update(|window, cx| {
        panel.update(cx, |panel, cx| {
            panel
                .through
                .update(cx, |input, cx| input.set_value("1", window, cx));
            panel.prepare_handoff(window, cx);
            let historical = panel.context.read(cx).value();
            assert!(historical.contains("historical message boundary"));
            assert!(!historical.contains("Preserve drafts"));
            assert!(!historical.contains("Keep the API stable"));
            panel
                .through
                .update(cx, |input, cx| input.set_value("2", window, cx));
            panel.prepare_handoff(window, cx);
            assert!(panel.context.read(cx).value().contains("Preserve drafts"));
            let prepared = panel.context.read(cx).value().to_string();
            assert_eq!(prepared.matches("Keep the API stable").count(), 1);
            panel.notes.update(cx, |input, cx| {
                input.set_value("x".repeat(crate::workflow::MAX_CONTEXT_BYTES), window, cx)
            });
            panel.prepare_handoff(window, cx);
            assert!(panel.error.is_some());
            assert_eq!(panel.context.read(cx).value().as_ref(), prepared);
            panel.notes.update(cx, |input, cx| {
                input.set_value("Keep the API stable", window, cx)
            });
            let host = panel.host().unwrap();
            host.update(cx, |app, _| {
                app.session_mut(1).unwrap().messages[0].text =
                    "x".repeat(crate::workflow::MAX_CONTEXT_BYTES);
            });
            panel.prepare_handoff(window, cx);
            assert!(panel.error.is_some());
            assert_eq!(panel.context.read(cx).value().as_ref(), prepared);
            host.update(cx, |app, _| {
                app.session_mut(1).unwrap().messages[0].text = "Preserve public APIs".into();
            });
            panel.prepare_handoff(window, cx);
            let edited = format!(
                "{}\nUser addition: run focused checks",
                panel.context.read(cx).value()
            );
            panel
                .context
                .update(cx, |input, cx| input.set_value(edited, window, cx));
            panel.send_handoff(Provider::Claude, window, cx);
            assert!(panel.error.is_none(), "{:?}", panel.error);
        });
        app.update(cx, |app, cx| {
            app.persistence.flush();
            app.writable = false;
            assert_ne!(app.selected_session, Some(1));
            assert!(
                app.input
                    .read(cx)
                    .value()
                    .contains("User addition: run focused checks")
            );
            assert_eq!(app.drafts.get(&1).map(String::as_str), Some("source draft"));
            assert!(app.session_control.runs.is_empty());
            assert_eq!(app.session(1).unwrap().messages.len(), 2);
        });
    });
}
