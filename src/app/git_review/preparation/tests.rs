use super::*;
use crate::app::queue::tests::fixture;
use crate::review::evidence::{Checked, CodeQuery};
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

fn ticket(app: &ConduitApp, root: &Path, cx: &App) -> Ticket {
    let review = Review::capture(
        Target {
            workspace: root.into(),
            path: "a.rs".into(),
            source: "working-tree:All".into(),
        },
        super::super::tests::PATCH,
    )
    .unwrap();
    let (evidence, _) = app
        .capture_review_evidence(
            &review,
            Some(CodeQuery::WorkingTree {
                scope: git::FileDiffScope::All,
            }),
            50,
        )
        .unwrap();
    Ticket::new(
        app,
        review,
        evidence,
        Provider::Claude,
        "Review this patch",
        cx,
    )
    .unwrap()
}

fn check() -> PreparedCheck {
    PreparedCheck {
        checked_at: 60,
        observed: Checked {
            patch: Ok("different patch".into()),
            worktree: Some(Err("unavailable".into())),
        },
    }
}

#[gpui_kit::test]
fn review_preparation_rejects_changed_context_before_creating_a_session(cx: &mut TestAppContext) {
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "review-preparation-stale");
    cx.update(|window, cx| host.update(cx, |app, cx| {
        app.persistence.flush();
        app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
        let original = app.store.workspaces[0].sessions.len();
        app.input.update(cx, |input, cx| input.set_value("keep original", window, cx));
        for change in 0..10 {
            let pending = ticket(app, &root, cx);
            match change {
                0 => app.input.update(cx, |input, cx| input.set_value("new draft", window, cx)),
                1 => app.writable = false,
                2 => app.closing = true,
                3 => app.selected_session = None,
                4 => app.session_mut(1).unwrap().created_at += 1,
                5 => app.session_mut(1).unwrap().model = Some("changed-model".into()),
                6 => app.store.workflow.tasks.push(serde_json::from_value(serde_json::json!({
                    "id":8,"workspace":root,"title":"New requirement","goal":"Keep drafts",
                    "sessions":[1],"criteria":[],"status":"Active","archived":false,"created_at":10
                })).unwrap()),
                7 => app.store.reviews.verifications = review::verification::evidence::tests::ledger(&root),
                8 => app.session_mut(1).unwrap().archived = true,
                _ => {
                    let report = Review::capture(Target { workspace: root.clone(), path: "a.rs".into(), source: "working-tree:All".into() }, super::super::tests::PATCH).unwrap();
                    app.store.reviews.ai = vec![report; 50];
                }
            }
            let draft = app.input.read(cx).value().to_string();
            assert!(pending.finish(app, check(), window, cx).is_err(), "change {change}");
            assert_eq!(app.store.workspaces[0].sessions.len(), original);
            assert_eq!(app.input.read(cx).value().as_ref(), draft);
            assert_eq!(app.store.reviews.ai.len(), if change == 9 { 50 } else { 0 });
            app.writable = true;
            app.closing = false;
            app.selected_session = Some(1);
            app.session_mut(1).unwrap().archived = false;
        }
        assert!(app.session_control.runs.is_empty());
    }));
}

#[gpui_kit::test]
fn review_preparation_seals_mismatch_and_later_checks_preserve_edited_draft(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "review-preparation-seal");
    cx.update(|window, cx| {
        host.update(cx, |app, cx| {
            app.persistence.flush();
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.input.update(cx, |input, cx| {
                input.set_value("development draft", window, cx)
            });
            app.store.reviews.verifications = review::verification::evidence::tests::ledger(&root);
            ticket(app, &root, cx)
                .finish(app, check(), window, cx)
                .unwrap();
            let report = app.store.reviews.ai[0].clone();
            let evidence = report.evidence.as_ref().unwrap();
            assert_eq!(evidence.binding.prepared.as_ref().unwrap().checked_at, 60);
            assert!(evidence.valid(&report.target, &report.fingerprint));
            let draft = app.input.read(cx).value().to_string();
            assert!(draft.contains("different patch"));
            assert!(draft.contains("failure output"));
            assert!(draft.contains(&evidence.fingerprint));
            assert_eq!(app.drafts[&1], "development draft");
            assert_eq!(
                app.session(report.session).unwrap().permission,
                PermissionLevel::ReadOnly
            );
            app.input.update(cx, |input, cx| {
                input.set_value("user edited review", window, cx)
            });
            app.recheck_review_evidence(&report.key, cx);
            assert_eq!(
                app.store.reviews.ai[0].brief.as_ref().unwrap().text,
                report.brief.as_ref().unwrap().text
            );
        })
    });
    cx.run_until_parked();
    cx.update(|_, cx| {
        let app = host.read(cx);
        assert_eq!(app.input.read(cx).value().as_ref(), "user edited review");
        assert_eq!(
            app.store.reviews.ai[0]
                .evidence
                .as_ref()
                .unwrap()
                .binding
                .prepared
                .as_ref()
                .unwrap()
                .checked_at,
            60
        );
        assert!(app.session_control.runs.is_empty());
    });
}

#[gpui_kit::test]
fn review_preparation_rejects_a_new_repair_revision(cx: &mut TestAppContext) {
    use crate::review::{Anchor, Side, follow_up::Repair};
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "review-preparation-repair");
    cx.update(|window, cx| {
        host.update(cx, |app, cx| {
            app.persistence.flush();
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            let mut pending = ticket(app, &root, cx);
            let id = app
                .store
                .reviews
                .add(
                    pending.review.target.clone(),
                    Anchor::capture(super::super::tests::PATCH, Side::Modified, 1, 1).unwrap(),
                    "Preserve drafts",
                )
                .unwrap();
            app.store.reviews.comments[0].repair = Some(Repair {
                revision: 1,
                session: 1,
                session_created_at: app.session(1).unwrap().created_at,
                prepared_at: 30,
                reported_at: Some(40),
            });
            pending.review.follow_up = Some(
                app.store
                    .reviews
                    .verification_targets(&pending.review.target, &[id])
                    .unwrap(),
            );
            assert!(pending.current(app, cx));
            app.store.reviews.comments[0]
                .repair
                .as_mut()
                .unwrap()
                .revision = 2;
            assert!(pending.finish(app, check(), window, cx).is_err());
            assert!(app.store.reviews.ai.is_empty());
            assert!(app.store.reviews.comments[0].verifications.is_empty());
            assert_eq!(app.selected_session, Some(1));
        })
    });
}

#[gpui_kit::test]
fn review_preparation_cancel_and_navigation_discard_late_completion(cx: &mut TestAppContext) {
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "review-preparation-cancel");
    cx.update(|window, cx| {
        host.update(cx, |app, cx| {
            app.persistence.flush();
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.input
                .update(cx, |input, cx| input.set_value("original", window, cx));
        })
    });
    cx.run_until_parked();
    for change in 0..4 {
        let panel = cx.update(|window, cx| {
            let pending = ticket(host.read(cx), &root, cx);
            let panel = open(pending, host.clone(), window, cx);
            // Hold the real UI at its pending state, then deliver a late result.
            panel.update(cx, |panel, _| panel.task = Task::ready(()));
            panel
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        match change {
            0 => cx.simulate_keystrokes("escape"),
            1 => {
                let bounds = cx.update(|window, _| {
                    gpui_kit::base::test_support::find(
                        window,
                        &[],
                        &ElementId::from("review-preparation-cancel"),
                    )
                    .unwrap()
                    .bounds()
                });
                cx.simulate_mouse_down(
                    bounds.center(),
                    gpui_kit::MouseButton::Left,
                    gpui_kit::Modifiers::default(),
                );
                cx.simulate_mouse_up(
                    bounds.center(),
                    gpui_kit::MouseButton::Left,
                    gpui_kit::Modifiers::default(),
                );
            }
            2 => cx.update(|window, cx| {
                host.update(cx, |app, cx| {
                    app.input
                        .update(cx, |input, cx| input.set_value("changed draft", window, cx));
                })
            }),
            _ => cx.update(|window, cx| {
                window.open_dialog(cx, |dialog, _, _| dialog.title("Another dialog"))
            }),
        }
        cx.run_until_parked();
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| panel.finish(check(), window, cx));
            assert!(host.read(cx).store.reviews.ai.is_empty(), "change {change}");
            assert_eq!(host.read(cx).selected_session, Some(1));
            assert_eq!(
                host.read(cx).input.read(cx).value().as_ref(),
                if change >= 2 {
                    "changed draft"
                } else {
                    "original"
                }
            );
            window.close_all_dialogs(cx);
        });
        cx.run_until_parked();
    }
}
