use super::{
    ConduitApp, DiffLineRange, DiffSide, GitDiffDialog, PermissionLevel, Provider, Status, Store,
    Workspace, git, label,
};
use gpui_kit::{AppContext as _, Task, TestAppContext};
use std::{
    sync::atomic::Ordering,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) const PATCH: &str =
    "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new\n";

#[gpui_kit::test]
fn comments_keep_their_scope_and_evidence_and_attachments_only_append_drafts(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    cx.update(gpui_kit::init);
    let directory = std::env::temp_dir().join(format!(
        "conduit-reviews-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let state = directory.join("state.json");
    let mut review_host = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let host = cx.new(|cx| {
            let first = crate::app::tests::session();
            let mut second = first.clone();
            second.id = 2;
            let store = Store {
                workspaces: vec![
                    Workspace {
                        path: directory.clone(),
                        sessions: vec![first, second],
                    },
                    Workspace {
                        path: directory.join("other"),
                        sessions: vec![],
                    },
                ],
                ..Default::default()
            };
            let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
            app.persistence = crate::persistence::Persistence::new(state.clone());
            app.switch(0, Some(1), window, cx);
            app.input.update(cx, |input, cx| {
                input.set_value("original draft", window, cx)
            });
            app.drafts.insert(2, "destination draft".into());
            app
        });
        review_host = Some(host.clone());
        let view = cx.new(|cx| {
            let mut diff = GitDiffDialog::new_document(
                directory.clone(),
                git::ChangedFile {
                    index: ' ',
                    worktree: 'M',
                    path: "a.rs".into(),
                    original: None,
                },
                window,
                cx,
            )
            .with_review(host.downgrade(), cx);
            diff.cancelled.store(true, Ordering::Relaxed);
            diff._load_task = Task::ready(());
            diff.finish_load(
                Ok(git::FileDiff {
                    patch: PATCH.into(),
                    notes: vec![],
                }),
                window,
                cx,
            );
            diff
        });
        view.update(cx, |diff, cx| {
            let range = DiffLineRange::new("a.rs", DiffSide::Modified, 1, 1);
            diff.begin_review_comment(range.clone().with_end_side(DiffSide::Original), window, cx);
            assert!(diff.review.anchor.is_none());
            diff.begin_review_comment(range, window, cx);
            diff.review
                .editor
                .as_ref()
                .unwrap()
                .update(cx, |editor, cx| {
                    editor.set_value("verify empty input", window, cx)
                });
            let original_scope = diff.scope;
            diff.scope = git::FileDiffScope::Staged;
            diff.save_review_comment(cx);
            assert!(diff.review.error.is_some());
            assert!(host.read(cx).store.reviews.comments.is_empty());
            assert!(diff.review.editor.is_some());
            diff.scope = original_scope;
            diff.save_review_comment(cx);
            assert!(diff.review.error.is_none());
            assert_eq!(
                host.read(cx).store.reviews.comments[0].anchor.snippet,
                "new"
            );
            diff.toggle_reviewed(cx);
            assert!(
                host.read(cx)
                    .store
                    .reviews
                    .is_viewed(&diff.review_target(), &diff.review.fingerprint)
            );
            diff.finish_load(
                Ok(git::FileDiff {
                    patch: PATCH.replace("+new", "+changed"),
                    notes: vec![],
                }),
                window,
                cx,
            );
            assert!(
                !host
                    .read(cx)
                    .store
                    .reviews
                    .is_viewed(&diff.review_target(), &diff.review.fingerprint)
            );
            diff.attach_review_feedback(Some(2), window, cx);
            assert!(diff.review.error.is_none());
            host.update(cx, |app, cx| {
                assert_eq!(app.selected_session, Some(2));
                assert_eq!(app.drafts[&1], "original draft");
                let text = app.input.read(cx).value();
                assert!(text.starts_with("destination draft\n\n"));
                assert!(text.contains("verify empty input"));
                assert!(text.contains(label("review.outdated")));
                assert!(text.contains("    new"));
                assert!(app.session_control.runs.is_empty());
                assert_eq!(app.store.reviews.comments[0].status, Status::Open);
                let previous = text.to_string();
                assert!(
                    app.append_review_draft(
                        &directory.join("other"),
                        Some(2),
                        None,
                        "wrong workspace",
                        window,
                        cx
                    )
                    .is_err()
                );
                assert_eq!(app.input.read(cx).value().as_ref(), previous);
                app.writable = false;
                assert!(
                    app.append_review_draft(&directory, Some(2), None, "read only", window, cx)
                        .is_err()
                );
                app.writable = true;
                app.persistence.flush();
                let restored: Store =
                    serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
                assert_eq!(restored.reviews.comments.len(), 1);
                assert_eq!(restored.reviews.comments[0].text, "verify empty input");
            });
            diff.prepare_ai_review(Provider::Codex, window, cx);
        });
        gpui_kit::component::Root::new(view, window, cx)
    });
    cx.run_until_parked();
    let host = review_host.unwrap();
    cx.update(|_, cx| {
        host.update(cx, |app, cx| {
            let id = app.selected_session.unwrap();
            assert_ne!(id, 2);
            assert_eq!(
                app.session(id).unwrap().permission,
                PermissionLevel::ReadOnly
            );
            assert!(app.input.read(cx).value().contains("+changed"));
            assert!(app.drafts[&2].starts_with("destination draft"));
            assert!(app.session_control.runs.is_empty());
            let request = &app.store.reviews.ai[0];
            assert_eq!(request.session, id);
            assert_eq!(
                request.session_created_at,
                app.session(id).unwrap().created_at
            );
            assert_eq!(request.patch, PATCH.replace("+new", "+changed"));
            assert!(app.input.read(cx).value().contains(&request.key));
            assert!(app.input.read(cx).value().contains("\"findings\""));
            app.persistence.flush();
            let restored: Store = serde_json::from_slice(&std::fs::read(&state).unwrap()).unwrap();
            assert_eq!(restored.reviews.ai[0].key, request.key);
            app.writable = false;
        });
    });
    let directory = directory.canonicalize().unwrap();
    assert!(directory.starts_with(std::env::temp_dir().canonicalize().unwrap()));
    for attempt in 0..50 {
        match std::fs::remove_dir_all(&directory) {
            Ok(()) => break,
            Err(error) if attempt == 49 => panic!("fixture cleanup failed: {error}"),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
        }
    }
}

mod structured {
    use super::*;
    use crate::app::queue::tests::{fixture, running};
    use crate::app::{Event, ItemKind};
    use crate::review::{
        Target,
        ai::{Rejection, ReportState, Review},
    };
    use serde_json::json;

    #[gpui_kit::test]
    fn cross_review_and_repair_verification_preserve_drafts_and_require_explicit_results(
        cx: &mut TestAppContext,
    ) {
        use crate::review::{Anchor, Side, follow_up::FollowUp};
        let _locale = crate::test_support::scoped("en");
        let (app, cx, root) = fixture(cx, "review-follow-up");
        cx.update(|window, cx| app.update(cx, |app, cx| {
            app.persistence.flush();
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            let source = crate::review::execution::tests::source();
            app.session_mut(1).unwrap().provider = source.provider;
            app.session_mut(1).unwrap().messages = source.messages;
            app.input.update(cx, |input, cx| input.set_value("developer draft", window, cx));
            let target = Target {workspace:root.clone(), path:"a.rs".into(), source:"working-tree:All".into()};
            let review = Review::capture(target.clone(), PATCH).unwrap();
            app.prepare_structured_review(review, Provider::Claude, "Captured acceptance: preserve drafts", None, window, cx).unwrap();
            let first = app.store.reviews.ai[0].clone();
            let draft = app.input.read(cx).value().to_string();
            let response = json!({"version":2, "review_id":first.key, "fingerprint":first.fingerprint,
                "evidence_fingerprint":first.evidence.as_ref().unwrap().fingerprint,"findings":[]}).to_string();
            app.session_mut(first.session).unwrap().messages = serde_json::from_value(json!([
                {"key":"request", "kind":"User", "text":draft},
                {"key":"first-reply", "kind":"Assistant", "text":response}
            ])).unwrap();
            app.finish_ai_review(first.session, "first", false, cx);
            let sessions_before = app.store.workspaces[0].sessions.len();
            assert!(app.prepare_cross_review(&root, &first.key, Provider::Claude, window, cx).is_err());
            assert_eq!(app.store.workspaces[0].sessions.len(), sessions_before);
            app.prepare_cross_review(&root, &first.key, Provider::Codex, window, cx).unwrap();
            let cross = app.store.reviews.ai[1].clone();
            assert_ne!(cross.key, first.key);
            assert_eq!(cross.evidence.as_ref().unwrap().fingerprint, first.evidence.as_ref().unwrap().fingerprint);
            assert_eq!(cross.brief.as_ref().unwrap().text, first.brief.as_ref().unwrap().text);
            assert_eq!(cross.evidence.as_ref().unwrap().binding.commands.as_ref().unwrap().records[0].command, "cargo test");
            assert!(matches!(cross.follow_up, Some(FollowUp::CrossCheck(_))));
            assert_eq!(app.session(cross.session).unwrap().permission, PermissionLevel::ReadOnly);
            assert!(app.input.read(cx).value().contains("Captured acceptance: preserve drafts"));
            assert!(app.session_control.runs.is_empty());

            let id = app.store.reviews.add(target.clone(), Anchor::capture(PATCH, Side::Modified, 1, 1).unwrap(), "Handle empty input").unwrap();
            assert!(app.report_repair(&root, id, cx).is_err());
            app.prepare_repair(&root, id, Some(1), window, cx).unwrap();
            assert_eq!(app.selected_session, Some(1));
            assert!(app.input.read(cx).value().starts_with("developer draft"));
            assert!(app.input.read(cx).value().contains("Handle empty input"));
            assert!(app.store.reviews.comments[0].repair.as_ref().unwrap().reported_at.is_none());
            app.report_repair(&root, id, cx).unwrap();
            let developer_draft = app.input.read(cx).value().to_string();
            let mut verify = Review::capture(target.clone(), &PATCH.replace("+new", "+fixed")).unwrap();
            verify.follow_up = Some(app.store.reviews.verification_targets(&target, &[id]).unwrap());
            app.prepare_structured_review(verify, Provider::Codex, "Verify the displayed repaired patch", None, window, cx).unwrap();
            let verify = app.store.reviews.ai[2].clone();
            assert_eq!(verify.evidence.as_ref().unwrap().binding.source.as_ref().unwrap().session, 1);
            assert_eq!(app.drafts[&1], developer_draft);
            let request = app.input.read(cx).value().to_string();
            assert!(request.contains("\"version\": 3"));
            let FollowUp::Verify(findings) = verify.follow_up.as_ref().unwrap() else { panic!("verification"); };
            let reply = json!({"version":3,"review_id":verify.key,"fingerprint":verify.fingerprint,
                "evidence_fingerprint":verify.evidence.as_ref().unwrap().fingerprint,
                "follow_up_fingerprint":verify.follow_up.as_ref().unwrap().fingerprint(),
                "findings":[],"assessments":[{"comment_id":id,"finding_fingerprint":findings[0].fingerprint,
                    "repair_revision":findings[0].repair.revision,"verdict":"uncertain","rationale":"Patch alone cannot prove the condition."}]}).to_string();
            app.session_mut(verify.session).unwrap().messages = serde_json::from_value(json!([
                {"key":"verify-user","kind":"User","text":request},
                {"key":"verify-reply","kind":"Assistant","text":reply}
            ])).unwrap();
            app.switch(0, Some(1), window, cx);
            app.finish_ai_review(verify.session, "verify", false, cx);
            assert!(matches!(app.store.reviews.ai[2].state, ReportState::Verified(1)));
            assert_eq!(app.store.reviews.comments[0].status, Status::Open);
            assert_eq!(app.store.reviews.comments[0].verifications[0].message, "verify-reply");
            assert_eq!(app.store.reviews.comments[0].verifications[0].evidence.binding.commands.as_ref().unwrap().records.len(), 1);
            app.store.reviews.ai.retain(|r| r.key != verify.key);
            assert_eq!(app.store.reviews.comments[0].verifications[0].evidence.binding.commands.as_ref().unwrap().records[0].exit_code, 0);
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), developer_draft);
            assert!(app.store.reviews.viewed.is_empty());
            assert!(app.session_control.runs.is_empty());
            let before = app.store.workspaces[0].sessions.len();
            app.writable = false;
            assert!(app.prepare_repair(&root, id, Some(1), window, cx).is_err());
            assert!(app.prepare_cross_review(&root, &first.key, Provider::Codex, window, cx).is_err());
            assert!(app.report_repair(&root, id, cx).is_err());
            assert_eq!(app.store.workspaces[0].sessions.len(), before);
            app.persistence.flush();
        }));
    }

    #[gpui_kit::test]
    fn evidence_review_binds_development_session_requirements_and_response_turn(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::scoped("en");
        let (app, cx, root) = fixture(cx, "review-evidence-binding");
        cx.update(|window, cx| app.update(cx, |app, cx| {
            app.persistence.flush();
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.session_mut(1).unwrap().messages = serde_json::from_value(json!([
                {"key":"development-user", "kind":"User", "text":"Keep drafts"},
                {"key":"development-reply", "kind":"Assistant", "text":"Fixed"}
            ])).unwrap();
            app.store.workflow.tasks.push(serde_json::from_value(json!({
                "id":8, "workspace":root, "title":"Draft safety", "goal":"Preserve drafts",
                "sessions":[1], "criteria":[{"id":9,"text":"Cancel retains input", "done":false}],
                "status":"Active", "archived":false, "created_at":10, "acceptance_revision":3
            })).unwrap());
            app.input.update(cx, |input, cx| input.set_value("development draft", window, cx));
            let review = Review::capture(Target {workspace:root.clone(), path:"a.rs".into(), source:"working-tree:All".into()}, PATCH).unwrap();
            app.prepare_structured_review(review, Provider::Claude, "Review this captured patch", None, window, cx).unwrap();
            let review = app.store.reviews.ai[0].clone();
            let evidence = review.evidence.as_ref().unwrap();
            assert_eq!(evidence.binding.source.as_ref().unwrap().session, 1);
            assert_eq!(evidence.binding.requirements[0].revision, 3);
            assert_eq!(app.drafts[&1], "development draft");
            assert!(app.session_control.runs.is_empty());
            let draft = app.input.read(cx).value().to_string();
            assert!(draft.contains("Cancel retains input"));
            assert!(draft.contains(&evidence.fingerprint));
            assert!(draft.contains("\"version\": 2"));
            let status = app.review_evidence_label(Some(evidence), Some(&review), Some(&review.fingerprint));
            assert!(status.contains("displayed patch"), "{status}");
            app.store.workflow.tasks[0].criteria[0].text.push_str(" on error too");
            assert!(app.review_evidence_label(Some(evidence), Some(&review), Some(&review.fingerprint)).contains("acceptance requirements changed"));
            app.store.workflow.tasks[0].criteria[0].text = "Cancel retains input".into();
            app.session_mut(1).unwrap().messages[0].text.push_str(" and attachments");
            assert!(app.review_evidence_label(Some(evidence), Some(&review), Some(&review.fingerprint)).contains("source conversation"));
            app.session_mut(1).unwrap().messages[0].text = "Keep drafts".into();
            assert!(app.review_evidence_label(Some(evidence), Some(&review), Some("changed")).contains("file patch differs"));
            app.session_mut(review.session).unwrap().messages = serde_json::from_value(json!([
                {"key":"review-user", "kind":"User", "text":draft},
                {"key":"review-turn-reply", "kind":"Assistant", "text":json!({"version":2,
                    "review_id":review.key,"fingerprint":review.fingerprint,"evidence_fingerprint":evidence.fingerprint,
                    "findings":[]}).to_string()}
            ])).unwrap();
            // Background completion must keep the selected development draft intact.
            app.switch(0, Some(1), window, cx);
            let original_request = app.session(review.session).unwrap().messages[0].text.clone();
            app.session_mut(review.session).unwrap().messages[0].text.push_str("\nChanged requirements");
            app.finish_ai_review(review.session, "review-turn", false, cx);
            assert!(matches!(app.store.reviews.ai[0].state, ReportState::Rejected(Rejection::RequestChanged)));
            assert!(app.store.reviews.comments.is_empty());
            app.session_mut(review.session).unwrap().messages[0].text = original_request;
            app.finish_ai_review(review.session, "review-turn", false, cx);
            assert!(matches!(app.store.reviews.ai[0].state, ReportState::NoFindings));
            assert_eq!(app.store.reviews.ai[0].message.as_deref(), Some("review-turn-reply"));
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.input.read(cx).value().as_ref(), "development draft");
            assert!(app.store.reviews.viewed.is_empty());
            app.persistence.flush();
            app.writable = false;
        }));
    }

    fn prepare(app: &mut ConduitApp, workspace: &std::path::Path) -> String {
        app.persistence =
            crate::persistence::Persistence::new(workspace.join("ai-review-state.json"));
        let mut request = Review::capture(
            Target {
                workspace: workspace.into(),
                path: "a.rs".into(),
                source: "unstaged".into(),
            },
            PATCH,
        )
        .unwrap();
        request.session = 1;
        request.session_created_at = app.session(1).unwrap().created_at;
        app.session_mut(1).unwrap().messages = serde_json::from_value(json!([
            {"key":"turn-0-user","kind":"User","text":request.instructions()}
        ]))
        .unwrap();
        let text = json!({"version":1,"review_id":request.key,"fingerprint":request.fingerprint,
            "findings":[{"path":"a.rs","side":"new","start_line":1,"end_line":1,
                "priority":"P2","title":"Handle empty input","body":"Empty input panics; add an empty-input regression case."}]}).to_string();
        app.store.reviews.ai.push(request);
        text
    }

    #[gpui_kit::test]
    fn structured_review_completion_preserves_evidence_drafts_and_resolved_status(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, root) = fixture(cx, "structured-review-completion");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let text = prepare(app, &root);
                let sender = running(app, 1);
                app.switch(1, Some(2), window, cx);
                app.input
                    .update(cx, |input, cx| input.set_value("other draft", window, cx));
                std::fs::write(root.join("a.rs"), "changed after review").unwrap();
                sender
                    .send(Event::Text {
                        key: "reply".into(),
                        text: text.clone(),
                    })
                    .unwrap();
                sender
                    .send(Event::Finished {
                        error: None,
                        cancelled: false,
                    })
                    .unwrap();
                app.poll_streams(window, cx);
                assert_eq!(app.store.reviews.comments.len(), 1);
                assert_eq!(app.store.reviews.comments[0].anchor.snippet, "new");
                assert_eq!(app.store.reviews.comments[0].status, Status::NeedsReview);
                assert!(app.store.reviews.viewed.is_empty());
                assert!(matches!(
                    app.store.reviews.ai[0].state,
                    ReportState::Imported(1)
                ));
                assert_eq!(app.selected_session, Some(2));
                assert_eq!(app.input.read(cx).value().as_ref(), "other draft");
                assert!(
                    app.session(1)
                        .unwrap()
                        .messages
                        .iter()
                        .any(|m| m.kind == ItemKind::Assistant && m.text == text)
                );
                app.store.reviews.comments[0].status = Status::Resolved;
                app.store.reviews =
                    serde_json::from_value(serde_json::to_value(&app.store.reviews).unwrap())
                        .unwrap();
                app.finish_ai_review(1, "turn-0", false, cx);
                assert_eq!(app.store.reviews.comments.len(), 1);
                assert_eq!(app.store.reviews.comments[0].status, Status::Resolved);
                let origin = app.store.reviews.comments[0].ai.clone().unwrap();
                app.store.reviews.ai.clear();
                assert!(
                    app.open_ai_review_session(
                        &root,
                        origin.session,
                        origin.session_created_at,
                        window,
                        cx
                    )
                    .is_ok()
                );
                assert_eq!(app.selected_session, Some(1));
                assert_eq!(app.drafts[&2], "other draft");
                assert!(
                    app.open_ai_review_session(
                        &root,
                        origin.session,
                        origin.session_created_at + 1,
                        window,
                        cx
                    )
                    .is_err()
                );
                app.persistence.flush();
                app.writable = false;
            })
        });
    }

    #[gpui_kit::test]
    fn structured_review_failed_cancelled_and_unrelated_turns_never_import(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, root) = fixture(cx, "structured-review-failures");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let text = prepare(app, &root);
                for cancelled in [false, true] {
                    let sender = running(app, 1);
                    sender
                        .send(Event::Text {
                            key: "reply".into(),
                            text: text.clone(),
                        })
                        .unwrap();
                    sender
                        .send(Event::Finished {
                            error: (!cancelled).then(|| "failed".into()),
                            cancelled,
                        })
                        .unwrap();
                    app.poll_streams(window, cx);
                    assert!(app.store.reviews.comments.is_empty());
                    assert!(matches!(
                        app.store.reviews.ai[0].state,
                        ReportState::Rejected(Rejection::Incomplete)
                    ));
                }
                app.finish_ai_review(1, "turn-1", false, cx);
                assert!(matches!(
                    app.store.reviews.ai[0].state,
                    ReportState::Rejected(Rejection::NoReply)
                ));
                // A tool's JSON is never treated as an assistant response.
                let sender = running(app, 1);
                app.session_control.runs.get_mut(&1).unwrap().prefix = "turn-1".into();
                sender
                    .send(Event::Tool {
                        key: "tool".into(),
                        title: "tool".into(),
                        detail: text.clone(),
                        status: "done".into(),
                    })
                    .unwrap();
                sender
                    .send(Event::Finished {
                        error: None,
                        cancelled: false,
                    })
                    .unwrap();
                app.poll_streams(window, cx);
                assert!(matches!(
                    app.store.reviews.ai[0].state,
                    ReportState::Rejected(Rejection::NoReply)
                ));
                // Native commands must not trigger structured review processing.
                let sender = running(app, 1);
                app.session_control.runs.get_mut(&1).unwrap().intent =
                    crate::commands::RequestIntent::Discover;
                sender
                    .send(Event::Text {
                        key: "reply".into(),
                        text: text.clone(),
                    })
                    .unwrap();
                sender
                    .send(Event::Finished {
                        error: None,
                        cancelled: false,
                    })
                    .unwrap();
                app.poll_streams(window, cx);
                assert!(app.store.reviews.comments.is_empty());
                // Binding uses the workspace, creation timestamp and original user request.
                let target = app.store.reviews.ai[0].target.workspace.clone();
                app.store.reviews.ai[0].target.workspace = root.join("other");
                app.finish_ai_review(1, "turn-0", false, cx);
                assert!(app.store.reviews.comments.is_empty());
                app.store.reviews.ai[0].target.workspace = target;
                app.store.reviews.ai[0].session_created_at += 1;
                app.finish_ai_review(1, "turn-0", false, cx);
                assert!(app.store.reviews.comments.is_empty());
                app.store.reviews.ai[0].session_created_at -= 1;
                let original = app.session(1).unwrap().messages[0].text.clone();
                app.session_mut(1).unwrap().messages[0].text = "different question".into();
                app.finish_ai_review(1, "turn-0", false, cx);
                assert!(app.store.reviews.comments.is_empty());
                app.session_mut(1).unwrap().messages[0].text = original;
                let sender = running(app, 1);
                app.session_control.runs.get_mut(&1).unwrap().prefix = "turn-2".into();
                sender
                    .send(Event::Text {
                        key: "reply".into(),
                        text,
                    })
                    .unwrap();
                sender
                    .send(Event::Finished {
                        error: None,
                        cancelled: false,
                    })
                    .unwrap();
                app.poll_streams(window, cx);
                assert_eq!(app.store.reviews.comments.len(), 1);
                assert_eq!(
                    app.store.reviews.comments[0].ai.as_ref().unwrap().message,
                    "turn-2-reply"
                );
                app.persistence.flush();
                app.writable = false;
            })
        });
    }

    #[gpui_kit::test]
    fn structured_review_capacity_rejects_before_creating_or_switching_a_draft(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, root) = fixture(cx, "structured-review-capacity");
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                prepare(app, &root);
                let review = app.store.reviews.ai[0].clone();
                app.store.reviews.ai = vec![review.clone(); 50];
                app.input
                    .update(cx, |input, cx| input.set_value("keep draft", window, cx));
                let count = app.store.workspaces[0].sessions.len();
                assert!(
                    app.prepare_structured_review(
                        review,
                        Provider::Claude,
                        "new review",
                        None,
                        window,
                        cx
                    )
                    .is_err()
                );
                assert_eq!(app.store.workspaces[0].sessions.len(), count);
                assert_eq!(app.selected_session, Some(1));
                assert_eq!(app.input.read(cx).value().as_ref(), "keep draft");
                assert!(app.session_control.runs.is_empty());
                app.persistence.flush();
                app.writable = false;
            })
        });
    }
}
