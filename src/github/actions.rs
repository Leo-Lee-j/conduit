//! Explicit PR/MR operations. Never infer the target from the currently checked-out branch.
use super::*;
use anyhow::ensure;
use conduit::i18n::text as tr;
use forge::{Forge, Target};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Merge,
    Run,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subject {
    pub target: Target,
    pub number: u64,
    pub branch: String,
    pub base: String,
    pub head: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Merge(&'static str),
    ProjectDefault,
    Workflow { id: u64, name: String, path: String },
    Pipeline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    subject: Subject,
    kind: Kind,
    project: u64,
    pub base_sha: String,
    pub status: String,
    pub choices: Vec<Choice>,
    pub limited: bool,
}

pub enum Outcome {
    Merged,
    Accepted,
    Run(String),
}
pub struct Prepared {
    plan: Plan,
    request: write::Request,
}

fn stale() -> String {
    tr("github.action_changed")
}
fn invalid() -> String {
    tr("github.action_unverified")
}

impl Subject {
    pub fn from_pr(pr: &PullRequest) -> Option<Self> {
        let target = pr.ci_target.clone()?;
        let segment = match target.forge {
            Forge::Github => "pull",
            Forge::Gitlab => "-/merge_requests",
        };
        let expected = format!(
            "https://{}/{}/{segment}/{}",
            target.host, target.project, pr.number
        );
        (pr.state == "OPEN"
            && pr.number > 0
            && pr.forge == target.forge
            && expected.eq_ignore_ascii_case(&pr.url)
            && threads::oid(&pr.head)
            && create::valid_branch(&pr.branch)
            && create::valid_branch(&pr.base)
            && pr.branch != pr.base)
            .then(|| Self {
                target,
                number: pr.number,
                branch: pr.branch.clone(),
                base: pr.base.clone(),
                head: pr.head.clone(),
                url: pr.url.clone(),
            })
    }

    fn path(&self, project: u64) -> String {
        match self.target.forge {
            Forge::Github => format!(
                "{}/pulls/{}",
                create::project_path(&self.target),
                self.number
            ),
            Forge::Gitlab => format!("projects/{project}/merge_requests/{}", self.number),
        }
    }

    fn matches_gitlab(&self, mr: &Value, project: u64) -> bool {
        mr["iid"] == self.number
            && mr["web_url"] == self.url
            && mr["sha"] == self.head
            && mr["source_branch"] == self.branch
            && mr["target_branch"] == self.base
            && mr["source_project_id"] == project
            && mr["target_project_id"] == project
    }

    fn inspect(&self, kind: Kind, fetch: &mut impl FnMut(&str) -> Result<Value>) -> Result<Plan> {
        let repo = create::project_path(&self.target);
        let metadata = fetch(&repo)?;
        let project = create::project_id(&self.target, &metadata)?;
        let pr = fetch(&self.path(project))?;
        let mut choices = Vec::new();
        let mut limited = false;
        let merge = kind == Kind::Merge;
        let (base_sha, status) = match self.target.forge {
            Forge::Github => {
                let head = &pr["head"];
                let base = &pr["base"];
                ensure!(
                    pr["state"] == "open"
                        && pr["number"] == self.number
                        && pr["html_url"] == self.url
                        && base["repo"]["id"] == project
                        && base["ref"] == self.base
                        && head["ref"] == self.branch
                        && head["sha"] == self.head,
                    "{}",
                    stale()
                );
                ensure!(
                    head["repo"]["id"] == project,
                    "{}",
                    tr("github.action_fork")
                );
                let status = text(&pr, "mergeable_state");
                if merge {
                    ensure!(
                        pr["draft"] != true
                            && pr["merged"] == false
                            && pr["mergeable"] == true
                            && matches!(status.as_str(), "clean" | "unstable" | "has_hooks")
                            && metadata["permissions"]["push"] != false,
                        "{} ({status})",
                        tr("github.action_blocked")
                    );
                    for (key, method) in [
                        ("allow_merge_commit", "merge"),
                        ("allow_squash_merge", "squash"),
                        ("allow_rebase_merge", "rebase"),
                    ] {
                        if metadata[key] != false {
                            choices.push(Choice::Merge(method));
                        }
                    }
                } else {
                    let branch =
                        fetch(&format!("{repo}/branches/{}", gitlab::encode(&self.branch)))?;
                    ensure!(
                        branch["name"] == self.branch && branch["commit"]["sha"] == self.head,
                        "{}",
                        stale()
                    );
                    let result = fetch(&format!("{repo}/actions/workflows?per_page=100"))?;
                    let workflows = result["workflows"].as_array().context(stale())?;
                    ensure!(workflows.len() <= 100, "{}", stale());
                    limited = result["total_count"]
                        .as_u64()
                        .is_some_and(|n| n > workflows.len() as u64);
                    for workflow in workflows.iter().filter(|w| w["state"] == "active") {
                        let id = workflow["id"]
                            .as_u64()
                            .filter(|id| *id > 0)
                            .context(stale())?;
                        let name = text(workflow, "name");
                        let path = text(workflow, "path");
                        if path.starts_with(".github/workflows/") && !name.is_empty() {
                            choices.push(Choice::Workflow { id, name, path });
                        }
                    }
                }
                (text(base, "sha"), status)
            }
            Forge::Gitlab => {
                ensure!(
                    pr["source_project_id"] == project,
                    "{}",
                    tr("github.action_fork")
                );
                ensure!(
                    pr["state"] == "opened" && self.matches_gitlab(&pr, project),
                    "{}",
                    stale()
                );
                let status = text(&pr, "detailed_merge_status");
                if merge {
                    ensure!(
                        pr["draft"] != true
                            && pr["work_in_progress"] != true
                            && pr["has_conflicts"] != true
                            && pr["user"]["can_merge"] != false
                            && (status == "mergeable"
                                || (status.is_empty() && pr["merge_status"] == "can_be_merged")),
                        "{} ({status})",
                        tr("github.action_blocked")
                    );
                    choices.push(Choice::ProjectDefault);
                } else {
                    choices.push(Choice::Pipeline);
                }
                let branch = fetch(&format!(
                    "projects/{project}/repository/branches/{}",
                    gitlab::encode(&self.base)
                ))?;
                ensure!(branch["name"] == self.base, "{}", stale());
                (text(&branch["commit"], "id"), status)
            }
        };
        ensure!(threads::oid(&base_sha), "{}", stale());
        ensure!(
            !choices.is_empty(),
            "{}",
            tr(if merge {
                "github.action_blocked"
            } else {
                "github.action_no_workflow"
            })
        );
        Ok(Plan {
            subject: self.clone(),
            kind,
            project,
            base_sha,
            status,
            choices,
            limited,
        })
    }

    pub fn load(&self, workspace: &Path, kind: Kind, cancel: &AtomicBool) -> Result<Plan> {
        ensure!(
            forge::target(workspace, cancel)? == self.target,
            "{}",
            stale()
        );
        let mut client = api::Client::new(self.target.forge, &self.target.host, workspace, cancel);
        let plan = self.inspect(kind, &mut |path| client.get(path))?;
        ensure!(
            forge::target(workspace, cancel)? == self.target,
            "{}",
            stale()
        );
        Ok(plan)
    }
}

fn inputs(raw: &str) -> Result<Value> {
    let bad = || tr("github.action_bad_inputs");
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    ensure!(raw.len() <= 65535, "{}", bad());
    let value: Value = serde_json::from_str(raw).map_err(|_| anyhow::anyhow!(bad()))?;
    let fields = value.as_object().context(bad())?;
    ensure!(
        fields
            .iter()
            .all(|(key, v)| !key.trim().is_empty()
                && (v.is_string() || v.is_boolean() || v.is_number())),
        "{}",
        bad()
    );
    Ok(value)
}

impl Plan {
    fn request(&self, current: &Plan, choice: &Choice, raw: &str) -> Result<write::Request> {
        ensure!(
            self.subject == current.subject
                && self.project == current.project
                && self.kind == current.kind
                && self.base_sha == current.base_sha
                && (self.kind != Kind::Merge || self.status == current.status)
                && self.choices.contains(choice)
                && current.choices.contains(choice),
            "{}",
            stale()
        );
        let s = &self.subject;
        let path = s.path(self.project);
        let (method, endpoint, body) = match choice {
            Choice::Merge(method) => (
                api::Method::Put,
                format!("{path}/merge"),
                json!({"sha":s.head,"merge_method":method}),
            ),
            Choice::ProjectDefault => (
                api::Method::Put,
                format!("{path}/merge"),
                json!({"sha":s.head,"should_remove_source_branch":false}),
            ),
            Choice::Pipeline => (api::Method::Post, format!("{path}/pipelines"), json!({})),
            Choice::Workflow { id, .. } => {
                let mut payload = json!({"ref":s.branch,"inputs":inputs(raw)?});
                if s.target.host.eq_ignore_ascii_case("github.com") {
                    payload["return_run_details"] = json!(true);
                }
                (
                    api::Method::Post,
                    format!(
                        "{}/actions/workflows/{id}/dispatches",
                        create::project_path(&s.target)
                    ),
                    payload,
                )
            }
        };
        Ok(write::Request {
            method,
            host: s.target.host.clone(),
            url: format!(
                "{}/{endpoint}",
                api::rest_base(s.target.forge, &s.target.host)
            ),
            body,
        })
    }

    pub fn prepare(
        self,
        workspace: &Path,
        choice: &Choice,
        raw: &str,
        cancel: &AtomicBool,
    ) -> Result<Prepared> {
        if matches!(choice, Choice::Workflow { .. }) {
            inputs(raw)?;
        }
        let current = self.subject.load(workspace, self.kind, cancel)?;
        let request = self.request(&current, choice, raw)?;
        Ok(Prepared {
            plan: self,
            request,
        })
    }

    fn verify(&self, code: u16, raw: &str) -> Result<Outcome> {
        let s = &self.subject;
        if self.kind == Kind::Run
            && s.target.forge == Forge::Github
            && code == 204
            && raw.is_empty()
        {
            return Ok(Outcome::Accepted);
        }
        let value: Value = serde_json::from_str(raw).map_err(|_| anyhow::anyhow!(invalid()))?;
        let root = format!("https://{}/{}", s.target.host, s.target.project);
        match (s.target.forge, self.kind) {
            (Forge::Github, Kind::Merge) => {
                ensure!(
                    code == 200 && value["merged"] == true && threads::oid(&text(&value, "sha")),
                    "{}",
                    invalid()
                );
                Ok(Outcome::Merged)
            }
            (Forge::Gitlab, Kind::Merge) => {
                ensure!(
                    code == 200
                        && s.matches_gitlab(&value, self.project)
                        && value["state"] == "merged",
                    "{}",
                    invalid()
                );
                Ok(Outcome::Merged)
            }
            (Forge::Github, Kind::Run) => {
                let id = value["workflow_run_id"]
                    .as_u64()
                    .filter(|id| *id > 0)
                    .context(invalid())?;
                let url = text(&value, "html_url");
                ensure!(
                    code == 200 && url.eq_ignore_ascii_case(&format!("{root}/actions/runs/{id}")),
                    "{}",
                    invalid()
                );
                Ok(Outcome::Run(url))
            }
            (Forge::Gitlab, Kind::Run) => {
                let id = value["id"]
                    .as_u64()
                    .filter(|id| *id > 0)
                    .context(invalid())?;
                let url = text(&value, "web_url");
                let prefix = format!("refs/merge-requests/{}/", s.number);
                let sha = text(&value, "sha");
                let ref_ok = match value["ref"].as_str().and_then(|r| r.strip_prefix(&prefix)) {
                    Some("head") => sha == s.head,
                    Some("merge") => threads::oid(&sha),
                    _ => false,
                };
                ensure!(
                    matches!(code, 200 | 201)
                        && ref_ok
                        && value.get("project_id").is_none_or(|p| *p == self.project)
                        && [
                            format!("{root}/-/pipelines/{id}"),
                            format!("{root}/pipelines/{id}")
                        ]
                        .iter()
                        .any(|u| url.eq_ignore_ascii_case(u)),
                    "{}",
                    invalid()
                );
                Ok(Outcome::Run(url))
            }
        }
    }
}

impl Prepared {
    pub fn perform(
        self,
        workspace: &Path,
        cancel: &AtomicBool,
    ) -> std::result::Result<Outcome, write::WriteError> {
        write::send_with_status(
            workspace,
            self.plan.subject.target.forge,
            &self.request,
            cancel,
            |code, body| self.plan.verify(code, body),
        )
    }
}

#[cfg(test)]
pub(crate) mod tests;
