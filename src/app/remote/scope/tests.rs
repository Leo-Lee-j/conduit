use super::*;
use crate::app::queue::tests::{fixture, running};
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

#[gpui_kit::test]
fn workspace_scope_filters_pagination_notifications_and_every_session_projection(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-workspace-scope");
    let (host, _) = Host::start("", None).unwrap();
    cx.update(|_, cx| {
        app.update(cx, |app, cx| {
            app.session_mut(1).unwrap().provider = crate::domain::Provider::Codex;
            app.session_mut(2).unwrap().provider = crate::domain::Provider::Claude;
            let allowed = workspace_id(&host, &app.store.workspaces[1].path);
            let denied = workspace_id(&host, &app.store.workspaces[0].path);
            let scope = WorkspaceScope::Selected {
                ids: vec![allowed.clone()],
            };
            let catalog = app
                .remote_scoped_read(&host, &scope, Read::Catalog { full: false }, cx)
                .unwrap();
            assert_eq!(catalog["engines"].as_array().unwrap().len(), 1);
            assert_eq!(catalog["engines"][0]["id"], "claude");
            let full_catalog = app
                .remote_scoped_read(&host, &scope, Read::Catalog { full: true }, cx)
                .unwrap();
            assert_eq!(
                full_catalog["engines"].as_array().unwrap().len(),
                crate::domain::Provider::ALL.len()
            );
            app.remote
                .completions
                .record(1, 1, "secret-run", false, false);
            app.remote
                .completions
                .record(2, 2, "allowed-run", false, false);
            let system = app
                .remote_scoped_read(&host, &scope, Read::System, cx)
                .unwrap();
            assert_eq!(system["scope"], "selected_workspaces");
            assert_eq!(
                system["notifications"]["items"].as_array().unwrap().len(),
                1
            );
            assert_eq!(system["notifications"]["items"][0]["session"], "2");
            let list = app
                .remote_scoped_read(&host, &scope, Read::Workspaces { offset: 0 }, cx)
                .unwrap();
            assert_eq!(list["items"].as_array().unwrap().len(), 1);
            assert_eq!(list["items"][0]["id"], allowed);
            assert!(list["next_cursor"].is_null());
            assert!(
                app.remote_scoped_read(&host, &scope, Read::Workspaces { offset: 1 }, cx)
                    .unwrap()["items"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
            for query in [
                Read::Session(1),
                Read::Models(1),
                Read::Permission(1),
                Read::Metadata(1),
                Read::Approvals(1),
                Read::Messages {
                    session: 1,
                    before: None,
                    tools: false,
                    full: false,
                },
                Read::Messages {
                    session: 1,
                    before: None,
                    tools: true,
                    full: false,
                },
                Read::Sessions {
                    workspace: denied,
                    archived: true,
                    offset: 0,
                },
                Read::ToolDiff(remote::diff::Target {
                    session: 1,
                    message: "secret".into(),
                    revision: "a".repeat(64),
                    epoch: host.epoch().into(),
                }),
            ] {
                assert_eq!(
                    app.remote_scoped_read(&host, &scope, query, cx)
                        .unwrap_err()
                        .http_status,
                    404
                );
            }
            assert_eq!(
                app.remote_scoped_read(&host, &scope, Read::Session(2), cx)
                    .unwrap()["id"],
                "2"
            );
            // New paths and duplicate names never inherit the selected path's grant.
            app.store.workspaces.push(Workspace {
                path: PathBuf::from("C:/unshared/other"),
                sessions: vec![],
            });
            app.store.workspaces.swap(0, 1);
            assert_eq!(
                app.remote_scoped_read(&host, &scope, Read::Workspaces { offset: 0 }, cx)
                    .unwrap()["items"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            let _runtime = running(app, 2);
            let reply: ChatItem = serde_json::from_value(
                json!({"key":"reply","kind":"Assistant","text":"allowed reply"}),
            )
            .unwrap();
            app.session_mut(2).unwrap().messages.push(reply);
            assert_eq!(app.remote_live_messages()[&2].workspace, allowed);
            app.session_mut(2).unwrap().is_subagent = true;
            assert_eq!(
                app.remote_scoped_read(&host, &scope, Read::Session(2), cx)
                    .unwrap_err()
                    .http_status,
                404
            );
            app.store.workspaces.remove(0);
            assert!(
                app.remote_scoped_read(&host, &scope, Read::Workspaces { offset: 0 }, cx)
                    .unwrap()["items"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
        })
    });
    host.stop();
}

#[gpui_kit::test]
fn workspace_scope_bridge_blocks_cross_workspace_reads_and_writes_for_both_credentials(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, _) = fixture(cx, "remote-workspace-bridge");
    let (host, requests) = Host::start("", None).unwrap();
    let scope = cx.update(|_, cx| {
        app.update(cx, |app, _| {
            app.startup = None;
            app.writable = true;
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.remote.server = Some(Serving {
                host: host.clone(),
                revision: 0,
                last_publish: Instant::now(),
                last_live: Instant::now(),
            });
            WorkspaceScope::Selected {
                ids: vec![workspace_id(&host, &app.store.workspaces[1].path)],
            }
        })
    });
    assert!(host.set_pairing_scope(&WorkspaceScope::All {}, scope));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .into();
    for native in [false, true] {
        if native {
            std::thread::sleep(Duration::from_millis(410));
        }
        let link = host.link().unwrap();
        let mut response = agent.post(format!("{}/api/remote/v1/auth/pair",host.origin())).header("Origin",host.origin())
            .send_json(json!({"secret":link.split_once("#pair=").unwrap().1,"device_name":"scope test","client":if native {"native"} else {"browser"}})).unwrap();
        let cookie = response
            .headers()
            .get("set-cookie")
            .map(|v| v.to_str().unwrap().split(';').next().unwrap().to_owned());
        let paired: Value = response.body_mut().read_json().unwrap();
        let auth_header = if native { "Authorization" } else { "Cookie" };
        let credential =
            cookie.unwrap_or_else(|| format!("Bearer {}", paired["token"].as_str().unwrap()));
        let csrf = paired["csrf_token"].as_str().unwrap_or("");
        for (id, expected_status) in [(1, 404), (2, 200)] {
            let reader = agent.clone();
            let credential = credential.clone();
            let origin = host.origin().to_owned();
            let thread = std::thread::spawn(move || {
                reader
                    .get(format!("{origin}/api/remote/v1/sessions/{id}"))
                    .header("Origin", &origin)
                    .header(auth_header, &credential)
                    .call()
                    .unwrap()
                    .status()
                    .as_u16()
            });
            let request = requests.recv_blocking().unwrap();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.remote_request(&host, request, window, cx))
            });
            assert_eq!(thread.join().unwrap(), expected_status);
        }
        let denied_workspace =
            cx.update(|_, cx| workspace_id(&host, &app.read(cx).store.workspaces[0].path));
        for (index, (method, path, body)) in [
            (
                "POST",
                "/sessions".to_owned(),
                json!({"workspace_id":denied_workspace,"engine":"claude"}),
            ),
            (
                "POST",
                "/sessions/1/runs".into(),
                json!({"text":"must never run"}),
            ),
            ("POST", "/sessions/1/runs/run/cancel".into(), Value::Null),
            (
                "POST",
                "/sessions/1/runs/run/approvals/ticket".into(),
                json!({"kind":"decision","allow":true}),
            ),
            (
                "POST",
                "/sessions/1/runs/run/approvals/question".into(),
                json!({"kind":"answer","answers":{"q":["secret"]}}),
            ),
            (
                "PATCH",
                "/sessions/1/metadata".into(),
                json!({"title":"must not change"}),
            ),
            (
                "PATCH",
                "/sessions/1/permission".into(),
                json!({"permission":"full_access"}),
            ),
            (
                "PATCH",
                "/sessions/1/models".into(),
                json!({"channel":"cli","model":null}),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let key = format!("scope-command-{native}-{index}");
            let url = format!("{}/api/remote/v1{path}", host.origin());
            let request = if method == "PATCH" {
                agent.patch(url)
            } else {
                agent.post(url)
            }
            .header("Origin", host.origin())
            .header(auth_header, &credential)
            .header("X-CSRF-Token", csrf)
            .header("X-Conduit-Epoch", host.epoch())
            .header("If-Match", "\"stale-but-must-not-leak\"")
            .header("Idempotency-Key", &key)
            .header(
                "X-Conduit-Request-Expires",
                (remote::now() + 60).to_string(),
            );
            assert_eq!(request.send_json(body).unwrap().status(), 202);
            let request = requests.recv_blocking().unwrap();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.remote_request(&host, request, window, cx))
            });
            let receipt: Value = agent
                .get(format!("{}/api/remote/v1/operations/{key}", host.origin()))
                .header("Origin", host.origin())
                .header(auth_header, &credential)
                .call()
                .unwrap()
                .body_mut()
                .read_json()
                .unwrap();
            assert_eq!(receipt["state"], "failed");
            assert_eq!(receipt["error"]["code"], "not_found");
        }
        let version = cx.update(|_, cx| metadata_version(&host, app.read(cx).session(2).unwrap()));
        let key = format!("scope-allowed-write-{native}");
        assert_eq!(
            agent
                .patch(format!(
                    "{}/api/remote/v1/sessions/2/metadata",
                    host.origin()
                ))
                .header("Origin", host.origin())
                .header(auth_header, &credential)
                .header("X-CSRF-Token", csrf)
                .header("X-Conduit-Epoch", host.epoch())
                .header("If-Match", version)
                .header("Idempotency-Key", &key)
                .header(
                    "X-Conduit-Request-Expires",
                    (remote::now() + 60).to_string()
                )
                .send_json(json!({"title":format!("allowed-{native}")}))
                .unwrap()
                .status(),
            202
        );
        let request = requests.recv_blocking().unwrap();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.remote_request(&host, request, window, cx);
                app.persistence.flush();
                app.poll_remote(window, cx);
                assert_eq!(app.session(2).unwrap().title, format!("allowed-{native}"));
            })
        });
        let receipt: Value = agent
            .get(format!("{}/api/remote/v1/operations/{key}", host.origin()))
            .header("Origin", host.origin())
            .header(auth_header, &credential)
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap();
        assert_eq!(receipt["state"], "succeeded");
        assert_eq!(receipt["result"]["saved"], true);
    }
    cx.update(|_, cx| {
        let app = app.read(cx);
        assert!(app.remote.pending.is_empty() && app.session_control.runs.is_empty());
        assert_ne!(app.session(1).unwrap().title, "must not change");
        assert_eq!(app.selected_session, Some(1));
    });
    host.stop();
}
