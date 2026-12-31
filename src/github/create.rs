//! Create a request between branches of the same remote repository.
use super::*;
use anyhow::ensure;
use conduit::i18n::text as tr;
use forge::{Forge, Target};
use serde_json::json;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub target: Target,
    pub branch: String,
    pub head: String,
    pub default_branch: String,
    pub(super) project_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub base: String,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub source: Source,
    pub draft: Draft,
    pub base_sha: String,
}

pub struct Created {
    pub number: u64,
    pub url: String,
}

fn changed() -> String {
    tr("github.create_changed")
}

pub(super) fn project_path(target: &Target) -> String {
    match target.forge {
        Forge::Github => format!("repos/{}", target.project),
        Forge::Gitlab => format!("projects/{}", gitlab::encode(&target.project)),
    }
}

fn local(workspace: &Path, cancel: &AtomicBool) -> Result<(Target, String, String)> {
    let git = crate::git::resolve_git().context(tr("github.missing_git"))?;
    let branch = query(
        &git,
        &["symbolic-ref", "--quiet", "HEAD"],
        workspace,
        cancel,
    )?;
    let branch = branch
        .trim()
        .strip_prefix("refs/heads/")
        .context(changed())?;
    let head = query(&git, &["rev-parse", "HEAD"], workspace, cancel)?;
    ensure!(
        threads::oid(head.trim()) && valid_branch(branch),
        "{}",
        changed()
    );
    Ok((
        forge::target(workspace, cancel)?,
        branch.into(),
        head.trim().into(),
    ))
}

pub(super) fn project_id(target: &Target, project: &Value) -> Result<u64> {
    let field = match target.forge {
        Forge::Github => "full_name",
        Forge::Gitlab => "path_with_namespace",
    };
    ensure!(
        project[field]
            .as_str()
            .is_some_and(|path| path.eq_ignore_ascii_case(&target.project)),
        "{}",
        changed()
    );
    project["id"]
        .as_u64()
        .filter(|id| *id > 0)
        .context(changed())
}

pub fn load(workspace: &Path, forge: Forge, cancel: &AtomicBool) -> Result<Source> {
    let (target, branch, head) = local(workspace, cancel)?;
    ensure!(target.forge == forge, "{}", changed());
    let mut client = api::Client::new(forge, &target.host, workspace, cancel);
    let project = client.get(&project_path(&target))?;
    let project_id = project_id(&target, &project)?;
    let default_branch = text(&project, "default_branch");
    ensure!(valid_branch(&default_branch), "{}", changed());
    Ok(Source {
        target,
        branch,
        head,
        default_branch,
        project_id,
    })
}

pub(super) fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && !name.starts_with('-')
        && name != "@"
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && !name
            .chars()
            .any(|ch| ch.is_control() || " ~^:?*[\\".contains(ch))
        && name
            .split('/')
            .all(|p| !p.is_empty() && !p.starts_with('.') && !p.ends_with(".lock"))
}

impl Draft {
    pub fn validate(&self, source: &Source) -> Result<()> {
        ensure!(
            valid_branch(&self.base) && self.base != source.branch,
            "{}",
            tr("github.create_invalid_base")
        );
        ensure!(
            !self.title.trim().is_empty()
                && self.title.chars().count() <= 255
                && !self.title.chars().any(char::is_control)
                && !self.body.contains('\0')
                && self.body.len() <= 64 * 1024,
            "{}",
            tr("github.create_invalid_text")
        );
        Ok(())
    }
}

fn revision(
    source: &Source,
    branch: &str,
    fetch: &mut impl FnMut(&str) -> Result<Value>,
) -> Result<String> {
    let encoded = gitlab::encode(branch);
    let path = match source.target.forge {
        Forge::Github => format!("{}/branches/{encoded}", project_path(&source.target)),
        Forge::Gitlab => format!(
            "projects/{}/repository/branches/{encoded}",
            source.project_id
        ),
    };
    let value = fetch(&path).map_err(|error| {
        if error
            .downcast_ref::<api::Status>()
            .is_some_and(|status| status.code == 404)
        {
            error.context(tr(if branch == source.branch {
                "github.create_push"
            } else {
                "github.create_missing_base"
            }))
        } else {
            error
        }
    })?;
    let key = if source.target.forge == Forge::Github {
        "sha"
    } else {
        "id"
    };
    let sha = text(&value["commit"], key);
    ensure!(
        value["name"] == branch && threads::oid(&sha),
        "{}",
        changed()
    );
    Ok(sha)
}

fn check_existing(
    source: &Source,
    draft: &Draft,
    fetch: &mut impl FnMut(&str) -> Result<Value>,
) -> Result<()> {
    let github = source.target.forge == Forge::Github;
    let path = if github {
        let (owner, _) = source.target.project.split_once('/').context(changed())?;
        let head = gitlab::encode(&format!("{owner}:{}", source.branch));
        format!(
            "{}/pulls?state=open&head={head}&base={}&per_page=100",
            project_path(&source.target),
            gitlab::encode(&draft.base)
        )
    } else {
        format!(
            "projects/{}/merge_requests?scope=all&state=opened&source_branch={}&per_page=100",
            source.project_id,
            gitlab::encode(&source.branch)
        )
    };
    let entries = fetch(&path)?;
    for entry in entries.as_array().context(changed())? {
        let duplicate = if github {
            entry["head"]["repo"]["id"] == source.project_id
                && entry["head"]["ref"] == source.branch
                && entry["base"]["ref"] == draft.base
        } else {
            entry["source_project_id"] == source.project_id
                && entry["source_branch"] == source.branch
        };
        if duplicate {
            let number = entry[if github { "number" } else { "iid" }]
                .as_u64()
                .filter(|n| *n > 0)
                .context(changed())?;
            bail!(conduit::i18n::format(
                "github.create_existing",
                &[("request", source.target.forge.request_name(number))]
            ));
        }
    }
    Ok(())
}

fn inspect(
    source: &Source,
    draft: &Draft,
    fetch: &mut impl FnMut(&str) -> Result<Value>,
) -> Result<Review> {
    draft.validate(source)?;
    let project = fetch(&project_path(&source.target))?;
    ensure!(
        project_id(&source.target, &project)? == source.project_id,
        "{}",
        changed()
    );
    check_existing(source, draft, fetch)?;
    let base_sha = revision(source, &draft.base, fetch)?;
    let head = revision(source, &source.branch, fetch)?;
    ensure!(head == source.head, "{}", tr("github.create_push"));
    ensure!(base_sha != head, "{}", tr("github.create_identical"));
    Ok(Review {
        source: source.clone(),
        draft: draft.clone(),
        base_sha,
    })
}

pub fn review(
    workspace: &Path,
    source: &Source,
    draft: &Draft,
    cancel: &AtomicBool,
) -> Result<Review> {
    let target = &source.target;
    let check = || -> Result<()> {
        let (repo, branch, head) = local(workspace, cancel)?;
        ensure!(
            &repo == target && branch == source.branch && head == source.head,
            "{}",
            changed()
        );
        Ok(())
    };
    check()?;
    let mut client = api::Client::new(target.forge, &target.host, workspace, cancel);
    let result = inspect(source, draft, &mut |path| client.get(path))?;
    check()?;
    Ok(result)
}

impl Review {
    fn request(&self) -> write::Request {
        let source = &self.source;
        let target = &source.target;
        let draft = &self.draft;
        let (path, body) = match target.forge {
            Forge::Github => (
                format!("{}/pulls", project_path(target)),
                json!({
                    "head": source.branch, "base": draft.base, "title": draft.title, "body": draft.body
                }),
            ),
            Forge::Gitlab => (
                format!("projects/{}/merge_requests", source.project_id),
                json!({
                    "source_branch": source.branch, "target_branch": draft.base, "title": draft.title,
                    "description": draft.body, "target_project_id": source.project_id
                }),
            ),
        };
        write::Request {
            host: target.host.clone(),
            method: api::Method::Post,
            url: format!("{}/{path}", api::rest_base(target.forge, &target.host)),
            body,
        }
    }

    fn verify(&self, json: &str) -> Result<Created> {
        let value: Value = serde_json::from_str(json)?;
        let source = &self.source;
        let target = &source.target;
        let (number_key, url_key, segment, matches) = match target.forge {
            Forge::Github => (
                "number",
                "html_url",
                "pull",
                value["state"] == "open"
                    && value["head"]["repo"]["id"] == source.project_id
                    && value["base"]["repo"]["id"] == source.project_id
                    && value["head"]["ref"] == source.branch
                    && value["base"]["ref"] == self.draft.base
                    && value["head"]["sha"] == source.head
                    && value["base"]["sha"] == self.base_sha,
            ),
            Forge::Gitlab => (
                "iid",
                "web_url",
                "-/merge_requests",
                value["state"] == "opened"
                    && value["source_project_id"] == source.project_id
                    && value["target_project_id"] == source.project_id
                    && value["source_branch"] == source.branch
                    && value["target_branch"] == self.draft.base
                    && value["sha"] == source.head,
            ),
        };
        let failed = || tr("github.create_unverified");
        let number = value[number_key]
            .as_u64()
            .filter(|n| *n > 0)
            .with_context(failed)?;
        let url = text(&value, url_key);
        let expected = format!(
            "https://{}/{}/{segment}/{number}",
            target.host, target.project
        );
        ensure!(
            matches && url.eq_ignore_ascii_case(&expected),
            "{}",
            failed()
        );
        Ok(Created { number, url })
    }
}

pub fn recheck(workspace: &Path, expected: &Review, cancel: &AtomicBool) -> Result<()> {
    let current = review(workspace, &expected.source, &expected.draft, cancel)?;
    ensure!(current == *expected, "{}", changed());
    Ok(())
}

/// Called once after rechecking the immutable review and workspace write access.
pub fn perform(
    workspace: &Path,
    review: Review,
    cancel: &AtomicBool,
) -> std::result::Result<Created, write::WriteError> {
    write::send(
        workspace,
        review.source.target.forge,
        &review.request(),
        cancel,
        |json| review.verify(json),
    )
}

#[cfg(test)]
pub(crate) mod tests;
