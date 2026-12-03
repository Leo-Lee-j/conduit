//! Validate the selected artwork on a worker; only the still-active view may launch it.
use super::{ConduitApp, Context, Window, WorkMode, external_entry::ExternalEntry, label};
use crate::app::files::browser;

impl ConduitApp {
    fn external_view_active(
        &self,
        epoch: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.design_ui.view_epoch == epoch
            && !self.closing
            && self.design_ui.mode == WorkMode::Design
            && self.design_preview_visible(window, cx)
    }

    pub(super) fn open_design_external(
        &mut self,
        epoch: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.design_ui.external_pending
            || self.design_ui.busy
            || !self.external_view_active(epoch, window, cx)
        {
            return;
        }
        let Some(target) = self.design_project().and_then(ExternalEntry::for_project) else {
            return;
        };
        self.design_ui.external_pending = true;
        let worker = cx.background_executor().spawn(async move {
            let result = target
                .resolve()
                .and_then(|path| browser::prepare(&path).map_err(|e| e.to_string()));
            (target, result)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (target, result) = worker.await;
            let _ = this.update_in(cx, |app, window, cx| {
                app.finish_external_open(
                    epoch,
                    &target,
                    result.map(|mut command| {
                        move || {
                            command
                                .spawn()
                                .map(|_| ())
                                .map_err(|error| error.to_string())
                        }
                    }),
                    window,
                    cx,
                );
            });
        })
        .detach();
        cx.notify();
    }

    fn finish_external_open(
        &mut self,
        epoch: u64,
        target: &ExternalEntry,
        launch: Result<impl FnOnce() -> Result<(), String>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.design_ui.view_epoch != epoch || !self.design_ui.external_pending {
            return;
        }
        self.design_ui.external_pending = false;
        if self.external_view_active(epoch, window, cx)
            && self
                .design_project()
                .and_then(ExternalEntry::for_project)
                .as_ref()
                == Some(target)
            && let Err(error) = launch.and_then(|launch| launch())
        {
            self.design_ui.error = Some(format!(
                "{}\n{error}",
                label("files.unable_to_open_browser")
            ));
        }
        cx.notify();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{ExternalEntry, WorkMode};
    use gpui_kit::{TestAppContext, px, size};
    use std::{cell::Cell, path::Path};

    #[gpui_kit::test]
    fn only_the_view_that_requested_external_preview_can_launch_it(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (app, cx, root) = crate::app::queue::tests::fixture(cx, "design-external-launch");
        cx.simulate_resize(size(px(1400.), px(900.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.create_design(&root, "Plans".into(), "Review".into(), vec![], window, cx)
                    .unwrap();
                app.persistence.flush();
                app.poll_design(window, cx);
                let project_id = app.design_project().unwrap().id;
                let p = app.store.design.project_mut(project_id).unwrap();
                p.source_root = Some(root.clone());
                p.entry = Some(Path::new("index.html").into());
                let target = ExternalEntry::for_project(p).unwrap();
                let epoch = app.design_ui.view_epoch;
                app.design_ui.error = Some("WebView2 unavailable".into());
                let count = Cell::new(0);
                let launch = || {
                    count.set(count.get() + 1);
                    Ok(())
                };
                app.finish_external_open(epoch, &target, Ok(launch), window, cx);
                assert_eq!(count.get(), 0);
                app.design_ui.external_pending = true;
                app.finish_external_open(epoch, &target, Ok(launch), window, cx);
                app.finish_external_open(epoch, &target, Ok(launch), window, cx);
                assert_eq!(count.get(), 1);
                assert!(app.design_ui.preview.is_none());

                app.design_ui.external_pending = true;
                app.set_work_mode(WorkMode::Home, window, cx);
                app.finish_external_open(epoch, &target, Ok(launch), window, cx);
                assert_eq!(count.get(), 1);
                app.select_design_project(project_id, window, cx);
                let current = app.design_ui.view_epoch;
                app.open_design_external(epoch, window, cx);
                assert!(!app.design_ui.external_pending);
                app.design_ui.external_pending = true;
                app.finish_external_open(epoch, &target, Ok(launch), window, cx);
                assert!(app.design_ui.external_pending);
                app.store.design.project_mut(project_id).unwrap().entry =
                    Some("another.html".into());
                app.finish_external_open(current, &target, Ok(launch), window, cx);
                assert_eq!(count.get(), 1);
                assert!(!app.design_ui.external_pending);
            });
        });
    }
}
