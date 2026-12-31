use super::{Host, Read, Write, engine_id, model_version, version, workspace_id};
use crate::app::queue::tests::{fixture, running};
use crate::app::{ConduitApp, Event, ModelChannel, Provider, Workspace};
use gpui_kit::TestAppContext;
use serde_json::json;
use std::path::PathBuf;

#[gpui_kit::test]
fn all_workspaces_use_stable_ids_and_removed_sessions_are_unavailable(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-all-workspaces");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let _running = running(app, 2);
            let list = app
                .remote_read(&host, Read::Workspaces { offset: 0 }, cx)
                .unwrap();
            assert_eq!(list["items"].as_array().unwrap().len(), 2);
            assert_eq!(list["items"][1]["running_count"], 1);
            let second = list["items"][1]["id"].as_str().unwrap().to_owned();
            let (restarted, _requests) = Host::start("", None).unwrap();
            assert_ne!(host.epoch(), restarted.epoch());
            assert_eq!(
                workspace_id(&restarted, &app.store.workspaces[1].path),
                second
            );
            assert_ne!(
                workspace_id(&restarted, PathBuf::from("C:/one/conduit").as_path()),
                workspace_id(&restarted, PathBuf::from("C:/two/conduit").as_path())
            );
            restarted.stop();
            let sessions = app
                .remote_read(
                    &host,
                    Read::Sessions {
                        workspace: second.clone(),
                        archived: false,
                        offset: 0,
                    },
                    cx,
                )
                .unwrap();
            assert_eq!(sessions["items"][0]["id"], "2");
            assert_eq!(sessions["items"][0]["state"], "running");
            assert!(!list.to_string().contains("\\\\?\\"));
            app.store.workspaces.swap(0, 1);
            assert_eq!(app.remote_workspace(&host, &second).unwrap(), 0);
            for index in 0..31 {
                app.store.workspaces.push(Workspace {
                    path: PathBuf::from(format!("C:/extra-{index}")),
                    sessions: vec![],
                });
            }
            let first = app
                .remote_read(&host, Read::Workspaces { offset: 0 }, cx)
                .unwrap();
            let tail = app
                .remote_read(&host, Read::Workspaces { offset: 30 }, cx)
                .unwrap();
            assert_eq!(first["items"].as_array().unwrap().len(), 30);
            assert_eq!(first["next_cursor"], "30");
            assert_eq!(tail["items"].as_array().unwrap().len(), 3);
            assert!(tail["next_cursor"].is_null());
            app.session_mut(2).unwrap().is_subagent = true;
            assert_eq!(
                app.remote_read(&host, Read::Session(2), cx)
                    .unwrap_err()
                    .http_status,
                404
            );
            app.store.workspaces.remove(0);
            assert!(app.remote_workspace(&host, &second).is_err());
            assert_eq!(
                app.remote_read(&host, Read::Session(2), cx)
                    .unwrap_err()
                    .http_status,
                404
            );
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn remote_create_and_chat_target_another_workspace_without_switching_desktop(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = fixture(cx, "remote-create-other");
    std::fs::create_dir_all(root.join("other")).unwrap();
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.input
                .update(cx, |input, cx| input.set_value("desktop draft", window, cx));
            let id = app.next_id;
            let workspace = workspace_id(&host, &app.store.workspaces[1].path);
            app.remote_write(
                &host,
                "new-session",
                Write::Create {
                    workspace,
                    engine: engine_id(Provider::Claude),
                },
                cx,
            )
            .unwrap();
            app.persistence.flush();
            app.poll_remote(window, cx);
            assert!(
                app.store.workspaces[1]
                    .sessions
                    .iter()
                    .any(|session| session.id == id)
            );
            let expected = version(&host, id, app.session_control.revision(id));
            app.remote_write(
                &host,
                "send-other",
                Write::Send {
                    session: id,
                    version: expected,
                    text: "phone message".into(),
                },
                cx,
            )
            .unwrap();
            assert!(app.session_control.runs.contains_key(&id));
            assert_eq!(app.session_control.runs[&id].worktree, root.join("other"));
            assert_eq!(app.selected_workspace, Some(0));
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "desktop draft");
            app.stop_session_run(id);
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn remote_status_and_streaming_follow_desktop_start_activity_and_completion(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-live-status");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            assert_eq!(
                app.remote_read(&host, Read::Session(2), cx).unwrap()["state"],
                "idle"
            );
            let events = running(app, 2);
            events.send(Event::Activity("正在回复".into())).unwrap();
            events
                .send(Event::Delta {
                    key: "reply".into(),
                    text: "第一段".into(),
                })
                .unwrap();
            app.poll_streams(window, cx);
            let live = app.remote_read(&host, Read::Session(2), cx).unwrap();
            assert_eq!(live["state"], "running");
            // Controllers sort remote workspaces in their sidebar by this.
            assert_eq!(
                live["last_activity_at"].as_u64(),
                Some(app.session(2).unwrap().last_activity_at())
            );
            assert!(live["run_id"].is_string());
            assert!(live["elapsed_seconds"].is_number());
            let messages = app
                .remote_read(
                    &host,
                    Read::Messages {
                        session: 2,
                        before: None,
                        tools: false,
                        full: false,
                    },
                    cx,
                )
                .unwrap();
            assert!(
                messages["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["text_preview"] == "第一段")
            );
            events
                .send(Event::Delta {
                    key: "reply".into(),
                    text: "第二段".into(),
                })
                .unwrap();
            app.poll_streams(window, cx);
            assert_eq!(
                app.remote_read(&host, Read::Session(2), cx).unwrap()["state"],
                "running"
            );
            events
                .send(Event::Finished {
                    error: None,
                    cancelled: false,
                })
                .unwrap();
            app.poll_streams(window, cx);
            let done = app.remote_read(&host, Read::Session(2), cx).unwrap();
            assert_eq!(done["state"], "idle");
            assert!(done["run_id"].is_null());
            let system = app.remote_read(&host, Read::System, cx).unwrap();
            let completion = &system["notifications"]["items"][0];
            assert_eq!(completion["session"], "2");
            assert_eq!(completion["run"], live["run_id"]);
            assert_eq!(completion["outcome"], "completed");
            assert_eq!(completion["created_at"], done["created_at"]);
        })
    });
    host.stop();
}

fn add_model_service(app: &mut ConduitApp) {
    app.store.providers.push(serde_json::from_value(json!({
        "id":"phone-service", "name":"Phone service", "engine":"Claude", "base_url":"https://example.test/v1",
        "api_key_env":"", "models":["model-a", "model-b"]
    })).unwrap());
}

#[gpui_kit::test]
fn external_native_activity_blocks_writes_and_local_runtime_takes_precedence(
    cx: &mut TestAppContext,
) {
    use crate::remote::activity::{Observation, Status};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-external-status");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.session_mut(2).unwrap().provider = Provider::Codex;
            app.session_mut(2).unwrap().native_id = Some("external-native".into());
            let now = crate::remote::now();
            for (observation, expected) in [
                (None, "external_unknown"),
                (
                    Some(Observation {
                        status: Status::Running,
                        started_at: Some(now - 10),
                        checked_at: now,
                    }),
                    "external_running",
                ),
                (
                    Some(Observation {
                        status: Status::Idle,
                        started_at: None,
                        checked_at: now - 11,
                    }),
                    "external_unknown",
                ),
            ] {
                app.remote.activity.clear();
                if let Some(value) = observation {
                    app.remote.activity.insert("external-native".into(), value);
                }
                let state = app.remote_session(&host, app.session(2).unwrap());
                assert_eq!(state["state"], expected);
                assert_eq!(state["runtime_source"], "native_history");
                assert!(state["run_id"].is_null());
                assert!(
                    !app.remote_models(&host, 2).unwrap()["can_change"]
                        .as_bool()
                        .unwrap()
                );
                let send = Write::Send {
                    session: 2,
                    version: version(&host, 2, app.session_control.revision(2)),
                    text: "do not duplicate".into(),
                };
                assert_eq!(
                    app.remote_write(&host, "external-send", send, cx)
                        .unwrap_err()
                        .http_status,
                    409
                );
                let model = Write::Model {
                    session: 2,
                    version: model_version(&host, app.session(2).unwrap()),
                    channel: ModelChannel::Cli,
                    model: None,
                    reasoning_effort: None,
                };
                assert_eq!(
                    app.remote_write(&host, "external-model", model, cx)
                        .unwrap_err()
                        .http_status,
                    409
                );
            }
            let _events = running(app, 2);
            assert_eq!(
                app.remote_session(&host, app.session(2).unwrap())["state"],
                "running"
            );
            assert_eq!(
                app.remote_session(&host, app.session(2).unwrap())["runtime_source"],
                "desktop"
            );
            app.session_control.runs.remove(&2);
            app.remote.activity.insert(
                "external-native".into(),
                Observation {
                    status: Status::Idle,
                    started_at: None,
                    checked_at: now,
                },
            );
            assert_eq!(
                app.remote_session(&host, app.session(2).unwrap())["state"],
                "idle"
            );
            assert!(!app.remote_external_blocked(2));
            assert!(
                app.remote_models(&host, 2).unwrap()["can_change"]
                    .as_bool()
                    .unwrap()
            );
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn tailscale_ready_event_starts_remote_and_stop_revokes_access(cx: &mut TestAppContext) {
    use crate::remote::tailscale::{Event, Probe, Task};
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-tailscale-ready");
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            let (task, events) = Task::pending(true);
            app.remote.tailscale_task = Some(task);
            events
                .send(Event::Finished(Ok(Probe {
                    origin: "https://desktop.example.ts.net".into(),
                    serving: true,
                })))
                .unwrap();
            app.poll_remote_tailscale(cx);
            assert!(app.remote.tailscale_task.is_none());
            assert_eq!(app.remote.error, Some(app.remote_settings_text("copied")));
            let host = app.remote.server.as_ref().unwrap().host.clone();
            assert!(host.active());
            assert_eq!(host.origin(), "https://desktop.example.ts.net");
            app.remote.stop();
            assert!(!host.active());
            let (cancelled, events) = Task::pending(true);
            cancelled.cancel();
            app.remote.tailscale_task = Some(cancelled);
            events
                .send(Event::Finished(Ok(Probe {
                    origin: "https://desktop.example.ts.net".into(),
                    serving: true,
                })))
                .unwrap();
            app.poll_remote_tailscale(cx);
            assert!(
                app.remote.server.is_none(),
                "a cancelled setup must not start listening"
            );
            assert_eq!(
                app.remote.tailscale_status,
                Some(app.remote_settings_text("tailscale_cancelled"))
            );
        })
    });
}

#[gpui_kit::test]
fn remote_models_validate_version_catalog_and_busy_state_and_save_to_target(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-models");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            add_model_service(app);
            app.input
                .update(cx, |input, cx| input.set_value("keep draft", window, cx));
            let catalog = app.remote_read(&host, Read::Models(2), cx).unwrap();
            assert!(!catalog.to_string().contains("api_key"));
            assert!(!catalog.to_string().contains("base_url"));
            crate::remote::client::models::Catalog::parse(catalog.clone(), "2").unwrap();
            let expected = catalog["version"].as_str().unwrap().to_owned();
            let change = |version: String, model: &str| Write::Model {
                session: 2,
                version,
                channel: ModelChannel::Provider("phone-service".into()),
                model: Some(model.into()),
                reasoning_effort: None,
            };
            app.session_mut(2).unwrap().provider = Provider::Codex;
            assert_eq!(
                app.remote_write(
                    &host,
                    "changed-engine",
                    change(expected.clone(), "model-b"),
                    cx
                )
                .unwrap_err()
                .http_status,
                412
            );
            app.session_mut(2).unwrap().provider = Provider::Claude;
            assert_eq!(
                app.remote_write(&host, "stale", change("old".into(), "model-b"), cx)
                    .unwrap_err()
                    .http_status,
                412
            );
            assert_eq!(
                app.remote_write(&host, "unknown", change(expected.clone(), "unknown"), cx)
                    .unwrap_err()
                    .http_status,
                422
            );
            let _events = running(app, 2);
            assert_eq!(
                app.remote_write(&host, "busy", change(expected.clone(), "model-b"), cx)
                    .unwrap_err()
                    .http_status,
                409
            );
            app.session_control.runs.remove(&2);
            app.remote_write(&host, "model", change(expected.clone(), "model-b"), cx)
                .unwrap();
            app.persistence.flush();
            app.poll_remote(window, cx);
            assert_eq!(app.session(2).unwrap().model.as_deref(), Some("model-b"));
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "keep draft");
            assert_eq!(
                app.remote_write(&host, "old-version", change(expected, "model-a"), cx)
                    .unwrap_err()
                    .http_status,
                412
            );
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn remote_model_save_failure_rolls_back_without_overwriting_later_desktop_choice(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-model-rollback");
    let (host, _requests) = Host::start("", None).unwrap();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            add_model_service(app);
            for later in [false, true] {
                app.persistence =
                    crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
                let before = app.session(2).unwrap().model.clone();
                let expected = model_version(&host, app.session(2).unwrap());
                app.remote_write(
                    &host,
                    "model",
                    Write::Model {
                        session: 2,
                        version: expected,
                        channel: ModelChannel::Provider("phone-service".into()),
                        model: Some("model-b".into()),
                        reasoning_effort: None,
                    },
                    cx,
                )
                .unwrap();
                if later {
                    app.session_mut(2).unwrap().model = Some("model-a".into());
                }
                app.persistence.flush();
                app.poll_remote(window, cx);
                assert_eq!(
                    app.session(2).unwrap().model,
                    if later {
                        Some("model-a".into())
                    } else {
                        before
                    }
                );
            }
        })
    });
    host.stop();
}
