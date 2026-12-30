//! A pair is anchored to one source task version and one local commit.
use super::*;
use crate::git::BranchContext;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Trial {
    pub id: u64,
    pub workspace: PathBuf,
    pub task: u64,
    pub revision: u64,
    signature: String,
    pub base: BranchContext,
    pub sides: [Side; 2],
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Side {
    pub engine: Provider,
    pub branch: String,
    pub path: PathBuf,
    pub task: Option<u64>,
    pub session: Option<(u64, u64)>,
    pub issue: Option<String>,
}

fn signature(task: &WorkItem) -> String {
    let criteria: Vec<_> = task.criteria.iter().map(|c| (c.id, &c.text)).collect();
    crate::review::fingerprint(
        &serde_json::to_string(&(
            task.created_at,
            &task.title,
            &task.goal,
            &task.branch,
            criteria,
        ))
        .expect("task text serializes"),
    )
}

impl Trial {
    pub fn plan(
        id: u64,
        task: &WorkItem,
        base: BranchContext,
        engines: [Provider; 2],
    ) -> Result<Self, String> {
        let parent = task
            .workspace
            .parent()
            .ok_or_else(|| error("workflow.refresh_git"))?;
        if task.archived
            || engines[0] == engines[1]
            || base.head.is_none()
            || base.current_ref.is_none()
        {
            return Err(error("workflow.unavailable"));
        }
        let sides = std::array::from_fn(|i| {
            let suffix = format!("{}-{id}-{}", task.id, if i == 0 { "a" } else { "b" });
            Side {
                engine: engines[i],
                branch: format!("conduit/trial-{suffix}"),
                path: parent.join(format!("conduit-trial-{suffix}")),
                task: None,
                session: None,
                issue: None,
            }
        });
        Ok(Self {
            id,
            workspace: task.workspace.clone(),
            task: task.id,
            revision: task.acceptance_revision,
            signature: signature(task),
            base,
            sides,
        })
    }

    pub fn source<'a>(&self, workflow: &'a Workflow) -> Option<&'a WorkItem> {
        workflow.tasks.iter().find(|t| {
            t.workspace == self.workspace
                && t.id == self.task
                && !t.archived
                && t.acceptance_revision == self.revision
                && signature(t) == self.signature
        })
    }
}

impl Side {
    pub fn fork_task(&self, source: &WorkItem, now: u64) -> WorkItem {
        let mut child = source.clone();
        child.id = 0;
        child.origin = Some(source.workspace.clone());
        child.workspace = self.path.clone();
        child.created_at = now;
        child.sessions.clear();
        child.branch = Some(self.branch.clone());
        child.status = TaskStatus::Planned;
        child.acceptance_history.clear();
        for c in &mut child.criteria {
            c.done = false;
            c.accepted_at = None;
        }
        child
    }

    pub fn matches(&self, s: &SessionRecord) -> bool {
        self.session == Some((s.id, s.created_at)) && s.provider == self.engine
    }
}

impl Workflow {
    pub fn next_trial_id(&self) -> Result<u64, String> {
        if self.tasks.len() + 2 > MAX_ITEMS || self.trials.len() >= MAX_ITEMS {
            return Err(error("workflow.limit"));
        }
        self.trials
            .iter()
            .map(|t| t.id)
            .max()
            .unwrap_or_default()
            .max(self.next_id)
            .checked_add(1)
            .ok_or_else(|| error("workflow.limit"))
    }
}
