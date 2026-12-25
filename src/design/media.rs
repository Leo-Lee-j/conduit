//! Host-owned media records. Neither CLI routes nor project snapshots carry API credentials.
use crate::domain::PermissionLevel;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
mod assets;
pub(crate) mod bridge;
mod provider;
#[cfg(test)]
mod tests;
pub(crate) use assets::publish;
pub(crate) use provider::{Outcome, execute};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Image,
    Video,
}

impl Kind {
    pub const ALL: [Self; 2] = [Self::Image, Self::Video];
    pub fn label(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::Image => "media.image",
            Self::Video => "media.video",
        })
    }
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Route {
    pub name: String,
    pub base: String,
    pub model: String,
    pub protected_key: Option<String>,
    pub revision: u64,
}

impl Route {
    pub fn validate(&self) -> bool {
        [(&self.name, 80), (&self.model, 128), (&self.base, 512)]
            .into_iter()
            .all(|(v, max)| !v.trim().is_empty() && v.len() <= max && !v.contains(char::is_control))
            && url::Url::parse(&self.base).is_ok_and(|url| {
                (url.scheme() == "https"
                    || (url.scheme() == "http"
                        && matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"))))
                    && url.host().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.query().is_none()
                    && url.fragment().is_none()
            })
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Policy {
    pub read_only: bool,
    pub block_image: bool,
    pub block_video: bool,
}

impl Policy {
    pub fn permission(self) -> PermissionLevel {
        if self.read_only {
            PermissionLevel::ReadOnly
        } else {
            PermissionLevel::WorkspaceWrite
        }
    }
    pub fn allows(self, kind: Kind) -> bool {
        !self.read_only
            && !match kind {
                Kind::Image => self.block_image,
                Kind::Video => self.block_video,
            }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Stage {
    Approval,
    Submitting,
    Polling,
    Ready,
    Published,
    Rejected,
    Failed,
    Uncertain,
    Paused,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Job {
    pub id: u64,
    pub project: u64,
    pub session: u64,
    pub turn: String,
    pub board: PathBuf,
    pub entry: PathBuf,
    pub kind: Kind,
    pub prompt: String,
    pub service: String,
    pub model: String,
    pub route_revision: u64,
    pub stage: Stage,
    pub external_id: Option<String>,
    pub asset: Option<Asset>,
    pub http_status: Option<u16>,
}

impl Job {
    pub fn matches_board(&self, project: &super::DesignProject, data: &std::path::Path) -> bool {
        self.project == project.id
            && project.viewed_revision.is_none()
            && board(project, data)
                .is_some_and(|(root, entry)| root == self.board && entry == self.entry)
    }
    pub fn filename(&self) -> Option<String> {
        let ext = &self.asset.as_ref()?.extension;
        matches!(ext.as_str(), "png" | "jpg" | "webp" | "mp4")
            .then(|| format!("conduit-{}.{ext}", self.id))
    }
}

pub(crate) fn board(
    project: &super::DesignProject,
    data: &std::path::Path,
) -> Option<(PathBuf, PathBuf)> {
    let working = project.working_directory(data).ok()?;
    let handler = project.project_type.handler().ok()?;
    // Discovery resolves the working root to a verbatim Windows path. Keep the
    // original managed spelling when the new board has the very same root.
    let root = project.source_root.as_ref().filter(|root| {
        if *root == &working {
            return false;
        }
        match (root.canonicalize(), working.canonicalize()) {
            (Ok(root), Ok(working)) => root != working,
            _ => true,
        }
    });
    Some((
        root.cloned().unwrap_or(working),
        project
            .entry
            .clone()
            .unwrap_or_else(|| handler.preferred_entry().into()),
    ))
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Asset {
    pub sha256: String,
    pub extension: String,
    pub bytes: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct State {
    pub image: Option<Route>,
    pub video: Option<Route>,
    pub policies: BTreeMap<u64, Policy>,
    pub jobs: Vec<Job>,
    pub sequence: u64,
}

impl State {
    pub fn policy(&self, id: u64) -> Policy {
        self.policies.get(&id).copied().unwrap_or_default()
    }
    pub fn route(&self, kind: Kind) -> Option<&Route> {
        match kind {
            Kind::Image => self.image.as_ref(),
            Kind::Video => self.video.as_ref(),
        }
    }
    pub fn job(&self, id: u64) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }
    pub fn request(
        &mut self,
        project: &super::DesignProject,
        data: &std::path::Path,
        session: u64,
        turn: &str,
        kind: Kind,
        prompt: &str,
    ) -> Option<u64> {
        let prompt = prompt.trim();
        if project.viewed_revision.is_some()
            || !self.policy(session).allows(kind)
            || prompt.is_empty()
            || prompt.chars().count() > 1000
            || prompt.contains('\0')
        {
            return None;
        }
        let (board, entry) = board(project, data)?;
        let route = self.route(kind).filter(|r| r.validate())?;
        if !turn.is_empty()
            && let Some(job) = self.jobs.iter().find(|j| {
                j.session == session
                    && j.project == project.id
                    && j.turn == turn
                    && j.kind == kind
                    && j.prompt == prompt
            })
        {
            return Some(job.id);
        }
        if self
            .jobs
            .iter()
            .filter(|j| j.session == session && j.stage == Stage::Approval)
            .count()
            >= 8
        {
            return None;
        }
        let id = self.sequence.checked_add(1)?;
        self.jobs.push(Job {
            id,
            project: project.id,
            session,
            turn: turn.into(),
            board,
            entry,
            kind,
            prompt: prompt.into(),
            service: route.name.clone(),
            model: route.model.clone(),
            route_revision: route.revision,
            stage: Stage::Approval,
            external_id: None,
            asset: None,
            http_status: None,
        });
        self.sequence = id;
        Some(id)
    }
    pub fn recover(&mut self) {
        for job in &mut self.jobs {
            job.stage = match job.stage {
                Stage::Submitting => Stage::Uncertain,
                Stage::Polling => Stage::Paused,
                stage => stage,
            };
        }
    }
}
