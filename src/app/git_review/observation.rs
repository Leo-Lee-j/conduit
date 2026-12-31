use super::*;
use crate::review::execution::observation::Permit;

impl ConduitApp {
    /// Called while consuming each live event, before a later Finished event can
    /// remove its run. All filesystem work stays off the UI/event reader thread.
    pub(in crate::app) fn observe_review_command(
        &mut self,
        id: u64,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        if !self.writable {
            return;
        }
        let Some((workspace_index, _)) = self.session_control.locate(&self.store.workspaces, id)
        else {
            return;
        };
        let workspace = self.store.workspaces[workspace_index].path.clone();
        let Some(run) = self
            .session_control
            .runs
            .get(&id)
            .filter(|r| !r.runtime.is_cancelled())
        else {
            return;
        };
        let root = run.worktree.clone();
        let Some(session) = self
            .session_mut(id)
            .filter(|s| !s.archived && s.transcript.loaded)
        else {
            return;
        };
        let mut items = session.messages.iter().filter(|m| m.key == key);
        let Some(item) = items.next().cloned() else {
            return;
        };
        if items.next().is_some() {
            return;
        }
        let created_at = session.created_at;
        let native_id = session.native_id.clone();
        let provider = session.provider;
        let Some(ticket) = session.command_observations.reserve(&item, provider) else {
            return;
        };
        let permit = Permit::acquire();
        self.dirty = true;
        cx.spawn(async move |this, cx| {
            let (ticket, capture) = cx
                .background_executor()
                .spawn(async move {
                    let capture = ticket.capture(&root, permit);
                    (ticket, capture)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if !app.writable
                    || app
                        .store
                        .workspaces
                        .iter()
                        .find(|w| w.path == workspace)
                        .is_none_or(|w| !w.sessions.iter().any(|s| s.id == id))
                {
                    return;
                }
                let Some(session) = app.session_mut(id).filter(|s| {
                    s.created_at == created_at
                        && s.provider == provider
                        && s.native_id == native_id
                        && !s.archived
                        && s.transcript.loaded
                        && ticket.matches(s)
                }) else {
                    return;
                };
                if session.command_observations.finish(&ticket, capture) {
                    app.persist();
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{ConduitApp, Context, Event, Provider, Window};
    use crate::{
        app::queue::tests::{fixture, running},
        review::execution::Commands,
    };
    use gpui_kit::TestAppContext;

    #[gpui_kit::test]
    fn review_snapshot_events_finish_after_the_run_and_reject_replaced_session(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::scoped("en");
        let (app, cx, root) = fixture(cx, "review-snapshot-events");
        let deliver =
            |app: &mut ConduitApp, window: &mut Window, cx: &mut Context<ConduitApp>, key: &str| {
                let sender = running(app, 1);
                sender
                    .send(Event::ToolInput {
                        key: key.into(),
                        input: serde_json::json!({"command":"cargo test", "cwd":root}).to_string(),
                    })
                    .unwrap();
                sender
                    .send(Event::Tool {
                        key: key.into(),
                        title: "cargo test".into(),
                        detail: String::new(),
                        status: crate::message_status::ToolStatus::Running,
                    })
                    .unwrap();
                sender
                    .send(Event::Tool {
                        key: key.into(),
                        title: "cargo test".into(),
                        detail: "{\"exitCode\":0,\"output\":\"ok\"}".into(),
                        status: crate::message_status::ToolStatus::Completed,
                    })
                    .unwrap();
                sender
                    .send(Event::Finished {
                        error: None,
                        cancelled: false,
                    })
                    .unwrap();
                app.poll_streams(window, cx);
            };
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence.flush();
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                let session = app.session_mut(1).unwrap();
                session.provider = Provider::Codex;
                session.messages =
                    vec![crate::review::execution::tests::source().messages[2].clone()];
                deliver(app, window, cx, "first");
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                assert!(!app.session_control.runs.contains_key(&1));
                let commands = Commands::capture(app.session(1).unwrap());
                let observed = commands.records[0].observation.as_ref().unwrap();
                assert!(observed.running.as_ref().unwrap().state.is_some());
                assert!(observed.completed.as_ref().unwrap().state.is_some());
                assert!(app.session(2).unwrap().command_observations.is_empty());
                assert!(app.store.reviews.viewed.is_empty());
                assert!(app.store.reviews.ai.is_empty());
                deliver(app, window, cx, "second");
                app.session_mut(1).unwrap().created_at += 1;
            })
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            app.update(cx, |app, _| {
                let commands = Commands::capture(app.session(1).unwrap());
                let observed = commands
                    .records
                    .last()
                    .unwrap()
                    .observation
                    .as_ref()
                    .unwrap();
                assert!(observed.running.as_ref().unwrap().state.is_none());
                assert!(observed.completed.as_ref().unwrap().state.is_none());
                app.persistence.flush();
                app.writable = false;
            })
        });
    }
}
