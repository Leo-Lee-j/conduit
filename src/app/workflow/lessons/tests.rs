use super::*;
use crate::app::queue::tests::fixture;
use gpui_kit::TestAppContext;
use serde_json::json;
use std::prelude::v1::test;

#[test]
fn suggestions_require_done_task_and_exact_successful_verification() {
    let root = std::env::temp_dir().join("lesson-test");
    let source = crate::app::tests::session();
    let task:WorkItem=serde_json::from_value(json!({"id":3,"workspace":root,"title":"Fix","goal":"Keep API","branch":null,"sessions":[source.id],"criteria":[{"id":7,"text":"Keep API stable","done":true}],"status":"Done","archived":false,"created_at":10,"acceptance_revision":2})).unwrap();
    use crate::review::verification::{
        Ledger, Outcome, evidence::tests::ledger, requirements::Requirements,
    };
    let mut record = ledger(&root).records()[0].clone();
    record.requirements =
        Some(Requirements::capture(&root, Some(&source), std::slice::from_ref(&task)).unwrap());
    let failed: Ledger = serde_json::from_value(json!({"records":[record]})).unwrap();
    assert_eq!(lessons::suggest(&task, &failed).len(), 1);
    record.result.as_mut().unwrap().outcome = Outcome::Exited(0);
    let ledger: Ledger = serde_json::from_value(json!({"records":[record]})).unwrap();
    let options = lessons::suggest(&task, &ledger);
    assert_eq!(options.len(), 2);
    assert_eq!(options[1].text, record.command);
    let mut undone = task.clone();
    undone.criteria[0].done = false;
    assert!(lessons::suggest(&undone, &ledger).is_empty());
    let mut changed = task.clone();
    changed.acceptance_revision += 1;
    assert_eq!(lessons::suggest(&changed, &ledger).len(), 1);
}

#[gpui_kit::test]
fn lesson_panel_keeps_workspace_scope_and_undoes_removal(cx: &mut TestAppContext) {
    let _locale = crate::test_support::scoped("en");
    let (host, cx, root) = fixture(cx, "lessons");
    cx.update(|window,cx|host.update(cx,|app,cx|{
        app.startup=None;app.persistence=crate::persistence::Persistence::with_writer(|_|Ok(()));
        let task=serde_json::from_value(json!({"id":3,"workspace":root,"title":"Done","goal":"Keep API","sessions":[1],"criteria":[{"id":7,"text":"Keep API stable","done":true}],"status":"Done","archived":false,"created_at":10,"acceptance_revision":2})).unwrap();
        app.store.workflow.tasks.push(task);app.activate_workflow(window,cx);
    }));
    cx.update(|_, cx| {
        host.update(cx, |app, cx| {
            let panel = app.workflow_panels[&root].clone();
            panel.update(cx, |panel, cx| {
                panel.page = Page::Lessons;
                panel.lessons.task = Some(3);
                cx.notify();
            });
        })
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let panel = host.read(cx).workflow_panels[&root].clone();
        panel.update(cx, |panel, cx| {
            panel.lessons.reviewer = Some(Provider::Claude);
            assert!(
                !host
                    .read(cx)
                    .store
                    .workflow
                    .review_rules
                    .contains_key(&root)
            );
            panel.set_review_rule(Some(Provider::Claude), None, cx);
            let rule = host.read(cx).store.workflow.review_rules[&root];
            assert_eq!(rule.0, Provider::Claude);
            panel.set_review_rule(Some(Provider::Codex), None, cx);
            assert_eq!(host.read(cx).store.workflow.review_rules[&root], rule);
            panel.set_review_rule(None, Some(rule), cx);
            assert!(
                !host
                    .read(cx)
                    .store
                    .workflow
                    .review_rules
                    .contains_key(&root)
            );
            let app = host.read(cx);
            let option = lessons::suggest(
                &app.store.workflow.tasks[0],
                &app.store.reviews.verifications,
            )
            .remove(0);
            panel.lessons.candidate = Some(option.clone());
            panel.lessons.editor.update(cx, |input, cx| {
                input.set_value("Keep public API stable", window, cx)
            });
            panel.lessons.select_task(4, window, cx);
            assert!(panel.lessons.candidate.is_none());
            assert!(panel.lessons.editor.read(cx).value().is_empty());
            panel.lessons.select_task(3, window, cx);
            assert_eq!(
                panel.lessons.editor.read(cx).value().as_ref(),
                "Keep public API stable"
            );
            panel.save_lesson(window, cx);
            assert!(panel.error.is_none());
            assert!(
                host.read(cx)
                    .store
                    .workflow
                    .lesson_prompt(&root.join("other"), &panel.lessons.selected)
                    .is_err()
            );
            panel.lessons.candidate = Some(option);
            panel.lessons.editor.update(cx, |input, cx| {
                input.set_value(" Keep public API stable ", window, cx)
            });
            panel.save_lesson(window, cx);
            assert!(panel.error.is_some());
            let id = host.read(cx).store.workflow.lessons[0].id;
            panel.remove_lesson(id, cx);
            assert!(host.read(cx).store.workflow.lessons.is_empty());
            panel.restore_lesson(cx);
            let workflow = &host.read(cx).store.workflow;
            let restored: workflow::Workflow =
                serde_json::from_slice(&serde_json::to_vec(workflow).unwrap()).unwrap();
            assert_eq!(restored.lessons.len(), 1);
            panel.lessons.selected.insert(restored.lessons[0].id);
            panel.use_lessons(Provider::Claude, window, cx);
            assert!(panel.error.is_none());
        });
        host.update(cx, |app, cx| {
            assert!(
                app.input
                    .read(cx)
                    .value()
                    .contains("> Keep public API stable")
            );
            assert!(app.session_control.runs.is_empty());
            app.persistence.flush();
            app.writable = false;
        });
    });
}
