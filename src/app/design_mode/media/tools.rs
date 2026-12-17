use super::jobs::MediaRequest;
use super::*;
use crate::design::media::{
    self, Stage,
    bridge::{self, Action, Bridge},
};
use serde_json::json;

pub(super) struct Turn {
    project: u64,
    prefix: String,
    board: (PathBuf, PathBuf),
    bridge: Bridge,
}

impl ConduitApp {
    pub(in crate::app) fn attach_media_tools(
        &mut self,
        id: u64,
        provider: Provider,
        prefix: &str,
        route: &mut crate::providers::RuntimeRoute,
        prompt: &mut String,
    ) {
        let Some(project) = self.store.design.conversation_owner(id) else {
            return;
        };
        let data = Store::path();
        let Some(board) = media::board(project, data.parent().unwrap()) else {
            return;
        };
        let published: Vec<_> = self
            .store
            .media
            .jobs
            .iter()
            .rev()
            .filter(|j| {
                j.session == id
                    && j.project == project.id
                    && j.stage == Stage::Published
                    && j.board == board.0
                    && j.entry == board.1
            })
            .filter_map(|j| {
                Some(json!({"job_id":j.id,"kind":j.kind,"file_relative_to_entry":j.filename()?}))
            })
            .take(16)
            .collect();
        let mut context = String::new();
        if !published.is_empty() {
            context.push_str(&format!(
                "Published design assets (verify files before use): {}\n",
                json!(published)
            ));
        }
        let kinds: Vec<_> = Kind::ALL
            .into_iter()
            .filter(|&kind| {
                self.store.media.policy(id).allows(kind)
                    && self.store.media.route(kind).is_some_and(Route::validate)
            })
            .collect();
        if matches!(provider, Provider::Claude | Provider::Codex)
            && !kinds.is_empty()
            && project.viewed_revision.is_none()
            && let Ok((bridge, server)) = bridge::start(kinds)
        {
            route.design_server = Some(server);
            self.design_ui.media.bridges.insert(
                id,
                Turn {
                    project: project.id,
                    prefix: prefix.into(),
                    board,
                    bridge,
                },
            );
            context.push_str("For requested generated visuals use the available conduit_design MCP tools (generate_image or generate_video). Send only a standalone creative prompt, never project data or credentials. The desktop user must approve each request. Report the job ID and wait for the user; do not repeatedly submit or poll. Only use a published file in the page.\n");
        }
        if !context.is_empty() {
            prompt.insert_str(0, &context);
        }
    }

    pub(in crate::app::design_mode) fn poll_media_tools(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.design_ui.media.bridges.retain(|id, turn| {
            self.session_control
                .runs
                .get(id)
                .is_some_and(|run| run.prefix == turn.prefix)
        });
        if self.design_ui.media.bridges.is_empty() || self.design_ui.media.saving {
            return;
        }
        let Some((session, turn, call)) =
            self.design_ui.media.bridges.iter().find_map(|(&id, turn)| {
                let run = self.session_control.runs.get(&id)?;
                if run.pending_save.is_some() {
                    return None;
                }
                turn.bridge
                    .calls
                    .try_recv()
                    .ok()
                    .map(|call| (id, turn, call))
            })
        else {
            return;
        };
        let data = Store::path();
        let permitted = self.writable
            && !self.closing
            && self.session(session).is_some_and(|s| !s.archived)
            && self
                .store
                .design
                .conversation_owner(session)
                .is_some_and(|p| {
                    p.id == turn.project
                        && p.viewed_revision.is_none()
                        && media::board(p, data.parent().unwrap()).as_ref() == Some(&turn.board)
                });
        let prefix = turn.prefix.clone();
        let project = turn.project;
        if !permitted {
            return;
        }
        let reply = move |app: &Self, id: u64| {
            let Some(job) = app
                .store
                .media
                .job(id)
                .filter(|j| j.session == session && j.project == project)
            else {
                return;
            };
            let published = job.stage == Stage::Published
                && app
                    .store
                    .design
                    .conversation_owner(session)
                    .is_some_and(|p| job.matches_board(p, data.parent().unwrap()));
            let file = if published { job.filename() } else { None };
            let _ = call
                .reply
                .send(json!({"job_id":job.id,"status":job.stage,"file_relative_to_entry":file}));
        };
        match call.action {
            Action::Generate(kind, prompt) => {
                self.request_media(
                    MediaRequest {
                        session,
                        turn: prefix,
                        kind,
                        prompt,
                    },
                    window,
                    cx,
                    reply,
                );
            }
            Action::Status(id) => reply(self, id),
        }
    }
}
