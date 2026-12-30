//! Local suggestions from completed tasks. Never interpret saved text as an executable command.
use super::*;
use crate::review::verification::{Ledger, Outcome, evidence::Applicability};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Origin {
    pub task: u64,
    pub created_at: u64,
    pub revision: u64,
    pub criterion: Option<u64>,
    pub verification: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub origin: Origin,
    pub text: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Lesson {
    pub id: u64,
    pub workspace: PathBuf,
    pub origin: Origin,
    pub text: String,
}

pub fn suggest(task: &WorkItem, ledger: &Ledger) -> Vec<Suggestion> {
    if task.archived || task.status != TaskStatus::Done || task.criteria.iter().any(|c| !c.done) {
        return vec![];
    }
    let origin = Origin {
        task: task.id,
        created_at: task.created_at,
        revision: task.acceptance_revision,
        criterion: None,
        verification: None,
    };
    let mut options = Vec::new();
    let mut add = |text: String, origin: Origin| {
        let text = text.trim();
        if !text.is_empty()
            && text.len() <= 4096
            && !options.iter().any(|s: &Suggestion| s.text == text)
        {
            options.push(Suggestion {
                origin,
                text: text.into(),
            });
        }
    };
    for c in &task.criteria {
        add(
            c.text.clone(),
            Origin {
                criterion: Some(c.id),
                ..origin.clone()
            },
        );
    }
    if task.criteria.is_empty() {
        add(task.goal.clone(), origin.clone());
    }
    for record in ledger
        .records()
        .iter()
        .rev()
        .filter(|r| r.workspace == task.workspace)
    {
        let (Some(req), Some(result)) = (&record.requirements, &record.result) else {
            continue;
        };
        if result.outcome != Outcome::Exited(0)
            || record.applicability(result.snapshot.as_ref()) != Applicability::Matches
            || !req
                .session
                .as_ref()
                .is_some_and(|s| task.sessions.contains(&s.id))
            || req.validate().is_err()
            || !req.tasks.iter().any(|t| {
                t.identity.task == task.id
                    && t.identity.created_at == task.created_at
                    && t.identity.revision == task.acceptance_revision
                    && t.goal == task.goal
                    && t.branch == task.branch
                    && t.criteria
                        .iter()
                        .map(|(id, text)| (*id, text))
                        .eq(task.criteria.iter().map(|c| (c.id, &c.text)))
            })
        {
            continue;
        }
        let command = if record.cwd.is_empty() {
            record.command.clone()
        } else {
            format!("[{}] {}", record.cwd, record.command)
        };
        add(
            command,
            Origin {
                verification: Some(record.id.clone()),
                ..origin.clone()
            },
        );
    }
    options
}

impl Workflow {
    pub fn keep_lesson(
        &mut self,
        workspace: &Path,
        origin: Origin,
        text: &str,
    ) -> Result<u64, String> {
        let text = text.trim();
        if text.is_empty() || text.len() > 4096 {
            return Err(error("workflow.lesson_size"));
        }
        if self
            .lessons
            .iter()
            .any(|l| l.workspace == workspace && l.text == text)
        {
            return Err(error("workflow.lesson_duplicate"));
        }
        if self
            .lessons
            .iter()
            .filter(|l| l.workspace == workspace)
            .count()
            >= 100
        {
            return Err(error("workflow.limit"));
        }
        let id = self.allocate()?;
        self.lessons.push(Lesson {
            id,
            workspace: workspace.into(),
            origin,
            text: text.into(),
        });
        Ok(id)
    }
    pub fn lesson_prompt(
        &self,
        workspace: &Path,
        ids: &std::collections::HashSet<u64>,
    ) -> Result<String, String> {
        let lessons: Vec<_> = self
            .lessons
            .iter()
            .filter(|l| l.workspace == workspace && ids.contains(&l.id))
            .collect();
        if lessons.is_empty() || lessons.len() != ids.len() {
            return Err(error("workflow.missing"));
        }
        let mut prompt = error("workflow.lesson_intro");
        for lesson in lessons {
            prompt.push_str(&format!(
                "\n\n#{} · v{}\n",
                lesson.origin.task, lesson.origin.revision
            ));
            for line in lesson.text.lines() {
                prompt.push_str(&format!("> {line}\n"));
            }
            if prompt.len() > MAX_CONTEXT_BYTES {
                return Err(error("workflow.context_limit"));
            }
        }
        Ok(prompt)
    }
}
