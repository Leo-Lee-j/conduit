use super::{ActionForm, Choice, Forge, Kind, PullRequestPanel, WriteError};
use crate::github::actions::tests::{check, fixture};
use gpui_kit::{
    AppContext as _, ParentElement as _, Task, TestAppContext, component::WindowExt as _, px, size,
};
use std::sync::{Arc, atomic::AtomicBool};

#[gpui_kit::test]
fn action_dialog_rejects_readonly_replaced_and_uncertain_writes(cx: &mut TestAppContext) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "request-action");
    cx.simulate_resize(size(px(850.), px(500.)));
    let (panel,form)=cx.update(|window,cx| {
        app.update(cx,|app,_|{app.startup=None;app.writable=true;});
        let (subject,value)=fixture(Forge::Github);
        let plan=check(&subject,&value,Kind::Run).unwrap();
        let mut pr=crate::github::parse(&serde_json::json!({"number":7,"title":"Run tests","url":subject.url,"headRefName":subject.branch,"baseRefName":subject.base,"headRefOid":subject.head,"state":"OPEN"}).to_string()).unwrap();
        pr.ci_target=Some(subject.target.clone());
        let token=Arc::new(AtomicBool::new(false));
        let panel=cx.new(|cx|PullRequestPanel {
            host:app.downgrade(),workspace:root.clone(),focus:cx.focus_handle(),document:true,details:Default::default(),job_log:Default::default(),scrolls:Default::default(),snapshot:Some(pr),requested:None,error:None,sign_in:Default::default(),sync_result:None,loading:false,shown:20,tab:0,expanded_threads:Default::default(),cancel:token.clone(),_task:Task::ready(()),_subscription:None,
        });
        let form=cx.new(|cx|ActionForm {
            parent:panel.downgrade(),workspace:root,token,kind:Kind::Run,subject,plan:Some(plan),selected:None,
            inputs:Default::default(),error:None,outcome:None,uncertain:false,loading:false,sending:false,
            cancel:Arc::new(AtomicBool::new(false)),_task:Task::ready(()),_subscription:cx.observe(&app,|_,_,cx|cx.notify()),
        });
        let view=form.clone();
        window.open_dialog(cx,move|dialog,_,_|{
            let view=view.clone();
            dialog.title("CI").content(move|body,_,_|body.child(view.clone()))
        });
        (panel,form)
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        let button =
            gpui_kit::base::test_support::find(window, &[], &"request-action-confirm".into())
                .unwrap();
        assert_eq!(button.disabled(), Some(true));
        form.update(cx, |form, cx| {
            assert!(form.ready(cx));
            form.confirm(cx);
            assert!(!form.sending);
            let first = form.plan.as_ref().unwrap().choices[0].clone();
            let Choice::Workflow { id, .. } = &first else {
                panic!()
            };
            form.select_choice(first.clone(), window, cx);
            let draft = r#"{"version":"v2"}"#;
            form.inputs[id].update(cx, |input, cx| input.set_value(draft, window, cx));
            let second = Choice::Workflow {
                id: id + 1,
                name: "Build".into(),
                path: "build.yml".into(),
            };
            form.select_choice(second, window, cx);
            assert!(form.inputs[&(id + 1)].read(cx).value().is_empty());
            form.select_choice(first.clone(), window, cx);
            assert_eq!(form.inputs[id].read(cx).value().as_ref(), draft);
            cx.notify();
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
        let button =
            gpui_kit::base::test_support::find(window, &[], &"request-action-confirm".into())
                .unwrap();
        assert_ne!(button.disabled(), Some(true));
        app.update(cx, |app, _| app.writable = false);
        form.update(cx, |form, cx| {
            form.confirm(cx);
            assert!(!form.sending);
        });
        app.update(cx, |app, _| app.writable = true);
        panel.update(cx, |panel, _| panel.snapshot.as_mut().unwrap().number = 8);
        form.update(cx, |form, cx| {
            form.confirm(cx);
            assert!(!form.sending);
        });
        panel.update(cx, |panel, _| panel.snapshot.as_mut().unwrap().number = 7);
        form.update(cx, |form, cx| {
            assert!(form.ready(cx));
            form.finish(
                Err(WriteError {
                    message: "timeout".into(),
                    uncertain: true,
                }),
                cx,
            );
            form.confirm(cx);
            assert!(!form.sending && !form.ready(cx));
            form.uncertain = false;
        });
        panel.update(cx, |panel, _| {
            panel.cancel = Arc::new(AtomicBool::new(false))
        });
        form.update(cx, |form, cx| {
            form.confirm(cx);
            assert!(!form.sending && !form.ready(cx));
        });
    });
}
