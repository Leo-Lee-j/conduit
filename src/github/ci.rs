//! On-demand CI logs tied to the job and revision in a forge snapshot.
use super::*;
use alacritty_terminal::vte::{Parser, Perform};
use anyhow::ensure;
use forge::{Forge, Target};
use url::Url;

const MAX_LOG_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    Github {
        run: u64,
        id: u64,
        check_node: String,
    },
    Gitlab {
        project: u64,
        pipeline: u64,
        sha: String,
        id: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogSource {
    target: Target,
    request: String,
    head: String,
    job: Job,
}

#[derive(Debug)]
pub struct Preview {
    pub text: String,
    pub truncated: bool,
}

fn https(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    (url.scheme() == "https"
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn positive(part: &str) -> Option<u64> {
    let id: u64 = part.parse().ok()?;
    (id != 0 && id.to_string() == part).then_some(id)
}

fn repo_path<'a>(url: &'a Url, request: &Url) -> Option<Vec<&'a str>> {
    if url.origin() != request.origin() {
        return None;
    }
    let path: Vec<_> = url.path_segments()?.collect();
    let same_repo = path.len() > 2
        && path
            .iter()
            .zip(request.path_segments()?)
            .take(2)
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
    same_repo.then_some(path)
}

pub(super) fn bind_github_jobs(pr: &mut PullRequest, base_repo: &str, contexts: &Value) {
    let Some(request) = https(&pr.url) else {
        return;
    };
    let authority = &request[url::Position::BeforeHost..url::Position::AfterPort];
    let Ok(repo) = threads::identity(&pr.url) else {
        return;
    };
    if !pr
        .ci_target
        .as_ref()
        .is_some_and(|target| target.host.eq_ignore_ascii_case(authority))
        || !format!("{}/{}", repo.owner, repo.name).eq_ignore_ascii_case(base_repo)
        || repo.number != pr.number
    {
        return;
    }
    for (check, context) in pr
        .checks
        .iter_mut()
        .zip(contexts.as_array().into_iter().flatten())
    {
        check.job = (|| {
            if context["__typename"] != "CheckRun" {
                return None;
            }
            let suite = &context["checkSuite"];
            if suite["commit"]["oid"].as_str() != Some(&pr.head) {
                return None;
            }
            let node = context["id"].as_str().filter(|id| {
                !id.is_empty() && id.len() <= 256 && id.bytes().all(|b| b.is_ascii_graphic())
            })?;
            let workflow = https(suite["workflowRun"]["url"].as_str()?)?;
            let [_, _, "actions", "runs", run] = repo_path(&workflow, &request)?[..] else {
                return None;
            };
            let details = https(check.url.as_deref()?)?;
            let (details_run, job) = match repo_path(&details, &request)?[..] {
                [_, _, "actions", "runs", run, "job" | "jobs", job]
                | [_, _, "runs", run, "jobs", job] => (run, job),
                _ => return None,
            };
            if details_run != run {
                return None;
            }
            Some(Job::Github {
                run: positive(run)?,
                id: positive(job)?,
                check_node: node.into(),
            })
        })();
    }
}

impl PullRequest {
    pub fn log_source(&self, index: usize) -> Option<LogSource> {
        Some(LogSource {
            target: self.ci_target.clone()?,
            request: self.url.clone(),
            head: self.head.clone(),
            job: self.checks.get(index)?.job.clone()?,
        })
    }
}

pub fn load(workspace: &Path, source: &LogSource, cancel: &AtomicBool) -> Result<Preview> {
    check_cancel(cancel)?;
    let target = forge::target(workspace, cancel)?;
    ensure!(
        target == source.target,
        "{}",
        conduit::i18n::text("github.log_identity_changed")
    );
    let mut client = api::Client::new(target.forge, &target.host, workspace, cancel);
    let endpoint = source.verify_job(&mut |path| client.get(path))?;
    client.job_log(&endpoint)
}

impl LogSource {
    fn verify_job(&self, fetch: &mut impl FnMut(&str) -> Result<Value>) -> Result<String> {
        let changed = || conduit::i18n::text("github.log_identity_changed");
        match (&self.job, self.target.forge) {
            (
                Job::Github {
                    run,
                    id,
                    check_node,
                },
                Forge::Github,
            ) => {
                let repo = threads::identity(&self.request)?;
                let base = format!("repos/{}/{}", repo.owner, repo.name);
                let path = format!("{base}/actions/jobs/{id}");
                let value = fetch(&path)?;
                let check_ref = format!("{base}/check-runs/");
                let check_root = format!(
                    "{}/{}",
                    api::rest_base(self.target.forge, &self.target.host),
                    check_ref
                );
                let check_id = value["check_run_url"]
                    .as_str()
                    .and_then(|value| value.strip_prefix(&check_root))
                    .and_then(positive);
                ensure!(
                    value["id"].as_u64() == Some(*id)
                        && value["run_id"].as_u64() == Some(*run)
                        && value["head_sha"].as_str() == Some(&self.head),
                    "{}",
                    changed()
                );
                let check_id = check_id.context(changed())?;
                let check = fetch(&format!("{check_ref}{check_id}"))?;
                ensure!(
                    check["id"].as_u64() == Some(check_id)
                        && check["node_id"].as_str() == Some(check_node)
                        && check["head_sha"].as_str() == Some(&self.head),
                    "{}",
                    changed()
                );
                Ok(format!("{path}/logs"))
            }
            (
                Job::Gitlab {
                    project,
                    pipeline,
                    sha,
                    id,
                },
                Forge::Gitlab,
            ) => {
                let path = format!("projects/{project}/jobs/{id}");
                let value = fetch(&path)?;
                let actual = &value["pipeline"];
                ensure!(
                    value["id"].as_u64() == Some(*id)
                        && actual["project_id"].as_u64() == Some(*project)
                        && actual["id"].as_u64() == Some(*pipeline)
                        && actual["sha"].as_str() == Some(sha),
                    "{}",
                    changed()
                );
                Ok(format!("{path}/trace"))
            }
            _ => bail!(changed()),
        }
    }
}

pub(super) fn download_url(value: &str, forge_host: &str) -> Option<Url> {
    let url = https(value)?;
    let host = url.host_str()?;
    let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
    // On-premises can serve logs locally. Cloud logs are served by Actions and its blob storage.
    let allowed = authority.eq_ignore_ascii_case(forge_host)
        || (url.port().is_none()
            && (host.ends_with(".actions.githubusercontent.com")
                || host.ends_with(".blob.core.windows.net")));
    (allowed && url.fragment().is_none() && value.len() <= 16 * 1024).then_some(url)
}

pub(super) fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Acquire),
        "{}",
        conduit::i18n::text("github.cancelled")
    );
    Ok(())
}

pub(super) fn read_preview(reader: &mut impl Read, cancel: &AtomicBool) -> Result<Preview> {
    let mut raw = Vec::new();
    let mut reader = reader.take(MAX_LOG_BYTES + 1);
    let mut buf = [0; 8192];
    loop {
        check_cancel(cancel)?;
        let read = reader.read(&mut buf);
        check_cancel(cancel)?;
        let count = read.map_err(|error| match ureq::Error::from(error) {
            ureq::Error::Timeout(_) => anyhow::anyhow!(conduit::i18n::text("github.timeout")),
            _ => anyhow::anyhow!(conduit::i18n::text("github.log_download_failed")),
        })?;
        if count == 0 {
            break;
        }
        raw.extend_from_slice(&buf[..count]);
    }
    let truncated = raw.len() > MAX_LOG_BYTES as usize;
    raw.truncate(MAX_LOG_BYTES as usize);
    #[derive(Default)]
    struct PlainText(String);
    impl Perform for PlainText {
        fn print(&mut self, ch: char) {
            if !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                self.0.push(ch);
            }
        }
        fn execute(&mut self, byte: u8) {
            if matches!(byte, b'\n' | b'\t') {
                self.0.push(char::from(byte));
            }
        }
    }
    let lossy = String::from_utf8_lossy(&raw);
    let mut output = PlainText::default();
    Parser::new().advance(&mut output, lossy.as_bytes());
    check_cancel(cancel)?;
    Ok(Preview {
        text: output.0,
        truncated,
    })
}

#[cfg(test)]
mod tests;
