use super::{Forge, Form, RequestSidebar, Review, WriteError};
use crate::github::create::tests::source;
use gpui_kit::{
    AppContext as _, ParentElement as _, TestAppContext, component::WindowExt as _, px, size,
};

#[gpui_kit::test]
fn create_dialog_preserves_drafts_and_blocks_stale_or_uncertain_submissions(
    cx: &mut TestAppContext,
) {
    let _locale = crate::test_support::chinese();
    let (app, cx, root) = crate::app::queue::tests::fixture(cx, "create-request");
    cx.simulate_resize(size(px(850.), px(500.)));
    let form = cx.update(|window, cx| {
        app.update(cx, |app, _| {
            app.startup = None;
            app.writable = true;
        });
        let sidebar = cx.new(|cx| RequestSidebar::new(app.downgrade(), root.clone(), cx));
        let form = cx.new(|cx| {
            Form::new(
                &app,
                sidebar.downgrade(),
                root.clone(),
                Forge::Github,
                window,
                cx,
            )
        });
        form.update(cx, |form, cx| {
            form.source = Some(source(Forge::Github));
            form.base
                .update(cx, |input, cx| input.set_value("main", window, cx));
            form.preview(cx);
            assert!(form.error.is_some());
            assert!(!form.busy);
            form.error = None;
            form.title
                .update(cx, |input, cx| input.set_value("Keep my title", window, cx));
            assert!(!form.can_close(cx));
            assert!(form.discard);
            form.discard = false;
            form.review = Some(Review {
                source: source(Forge::Github),
                draft: form.draft(cx),
                base_sha: "b".repeat(40),
            });
            assert!(form.ready(cx));
        });
        let view = form.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            dialog
                .title("PR")
                .content(move |body, _, _| body.child(view.clone()))
        });
        form
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("request-create-form").is_some());
    assert!(cx.debug_bounds("request-next").is_some());
    cx.update(|window, cx| {
        app.update(cx, |app, _| app.writable = false);
        form.update(cx, |form, cx| {
            form.confirm(cx);
            assert!(!form.busy);
            assert_eq!(form.draft(cx).title, "Keep my title");
        });
        app.update(cx, |app, _| app.writable = true);
        form.update(cx, |form, cx| {
            form.workspace = root.join("removed");
            form.confirm(cx);
            assert!(!form.busy);
            form.workspace = root;
            form.title
                .update(cx, |input, cx| input.set_value("Changed", window, cx));
            form.confirm(cx);
            assert!(!form.busy && form.review.is_none());
            form.review = Some(Review {
                source: source(Forge::Github),
                draft: form.draft(cx),
                base_sha: "b".repeat(40),
            });
            form.sending = true;
            form.busy = true;
            assert!(!form.can_close(cx));
            form.finish(
                Err(WriteError {
                    message: "timeout".into(),
                    uncertain: true,
                }),
                cx,
            );
            form.confirm(cx);
            assert!(form.uncertain && !form.busy && !form.ready(cx));
            assert_eq!(form.draft(cx).title, "Changed");
        });
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let _ = window.draw(cx);
    });
    assert!(cx.debug_bounds("request-next").is_none());
}
