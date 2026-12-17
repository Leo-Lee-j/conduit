use super::*;
use gpui_kit::TestAppContext;
use std::prelude::v1::test;

const PATCH: &str = "diff --git a/Cargo.toml b/Cargo.toml\n--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1 +1 @@\n-old\n+new\n";

#[gpui_kit::test]
fn review_risk_refreshes_with_the_displayed_patch_and_only_prepares_a_draft(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::scoped("en");
    cx.update(gpui_kit::init);
    let directory =
        std::env::temp_dir().join(format!("conduit-review-risk-{}", std::process::id()));
    let mut host = None;
    let mut diff_handle = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            let store = Store {
                workspaces: vec![Workspace {
                    path: directory.clone(),
                    sessions: vec![crate::app::tests::session()],
                }],
                ..Default::default()
            };
            let mut app = ConduitApp::coding_fixture(window, cx, Ok(store), false, false);
            app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
            app.switch(0, Some(1), window, cx);
            app.input
                .update(cx, |input, cx| input.set_value("keep my draft", window, cx));
            app
        });
        host = Some(app.clone());
        let view = cx.new(|cx| {
            GitDiffDialog::from_remote(
                directory.clone(),
                git::ChangedFile {
                    index: ' ',
                    worktree: 'M',
                    path: "Cargo.toml".into(),
                    original: None,
                },
                "remote:review-risk".into(),
                ("before".into(), "after".into()),
                Ok(git::FileDiff {
                    patch: PATCH.into(),
                    notes: vec![],
                }),
                window,
                cx,
            )
            .with_review(app.downgrade(), cx)
        });
        diff_handle = Some(view.clone());
        gpui_kit::component::Root::new(view, window, cx)
    });
    let app = host.unwrap();
    // Root owns the diff; the test checks actual rendered controls before preparing a draft.
    let diff = diff_handle.unwrap();
    cx.simulate_resize(gpui_kit::size(px(1100.), px(900.)));
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("review-risk-hint").is_some());
    cx.update(|window, cx| {
        assert_eq!(app.read(cx).store.workspaces[0].sessions.len(), 1);
        assert!(app.read(cx).store.reviews.ai.is_empty());
        assert!(app.read(cx).session_control.runs.is_empty());
        diff.update(cx, |diff, cx| {
            diff.loading = true;
            assert!(diff.review_attention().is_none());
            diff.loading = false;
            diff.finish_load(Err(anyhow::anyhow!("refresh failed")), window, cx);
            assert!(diff.review_attention().is_none());
            diff.finish_load(
                Ok(git::FileDiff {
                    patch: PATCH.into(),
                    notes: vec!["partial".into()],
                }),
                window,
                cx,
            );
            assert!(diff.review.risk.limited);
            diff.finish_load(
                Ok(git::FileDiff {
                    patch: PATCH.into(),
                    notes: vec![],
                }),
                window,
                cx,
            );
            assert!(!diff.review.risk.limited);
            assert!(
                diff.review_attention()
                    .unwrap()
                    .contains(label("review.risk_dependencies"))
            );
            diff.toggle_reviewed(cx);
            // Marking viewed is not a substitute for review and does not dismiss a hint.
            assert!(diff.review_attention().is_some());
            diff.prepare_ai_review(Provider::Codex, window, cx);
            assert!(diff.review.error.is_none());
        });
        app.update(cx, |app, _| {
            let report = &app.store.reviews.ai[0];
            assert!(
                report
                    .brief
                    .as_ref()
                    .unwrap()
                    .text
                    .contains(label("review.risk_dependencies"))
            );
            assert_eq!(report.patch, PATCH);
            assert_eq!(app.drafts[&1], "keep my draft");
            assert_eq!(
                app.session(report.session).unwrap().permission,
                PermissionLevel::ReadOnly
            );
            assert!(app.session_control.runs.is_empty());
        });
        diff.update(cx, |diff, cx| {
            diff.finish_load(Err(anyhow::anyhow!("load failed")), window, cx);
            diff.file.path = "main.rs".into();
            diff.finish_load(
                Ok(git::FileDiff {
                    patch: PATCH.replace("Cargo.toml", "main.rs"),
                    notes: vec![],
                }),
                window,
                cx,
            );
            assert!(diff.error.is_none());
            assert!(diff.review_attention().is_none());
        });
        app.update(cx, |app, _| {
            // Refreshing the viewer cannot rewrite the already captured request.
            assert!(
                app.store.reviews.ai[0]
                    .brief
                    .as_ref()
                    .unwrap()
                    .text
                    .contains(label("review.risk_dependencies"))
            );
            app.persistence.flush();
            app.writable = false;
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("review-risk-hint").is_none());
}
