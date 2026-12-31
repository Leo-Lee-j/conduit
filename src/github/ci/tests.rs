use super::*;
use serde_json::json;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const MERGE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const WEB: &str = "https://github.com/up/repo";

fn github_source(details: &str, run: &str, sha: &str, base: &str) -> Option<LogSource> {
    let contexts = json!([{
        "__typename":"CheckRun", "name":"build", "id":"CR_job91", "detailsUrl":details,
        "checkSuite":{"commit":{"oid":sha},"workflowRun":{"url":run}}
    }, {"__typename":"StatusContext", "targetUrl":details}]);
    let mut pr = parse(
        &json!({"number":7,"url":format!("{WEB}/pull/7"),"headRefOid":HEAD,
        "statusCheckRollup":contexts})
        .to_string(),
    )
    .unwrap();
    pr.ci_target = Some(forge::parse_remote("https://github.com/fork/repo").unwrap());
    bind_github_jobs(&mut pr, base, &contexts);
    assert!(pr.log_source(1).is_none());
    pr.log_source(0)
}

#[test]
fn github_actions_identity_is_bound_to_the_pr_snapshot_and_verified_by_api() {
    let run = format!("{WEB}/actions/runs/50");
    let details = format!("{run}/job/91?pr=7");
    let source = github_source(&details, &run, HEAD, "up/repo").unwrap();
    let job = json!({"id":91,"run_id":50,"head_sha":HEAD,
        "check_run_url":"https://api.github.com/repos/up/repo/check-runs/91"});
    let check = json!({"id":91,"head_sha":HEAD,"node_id":"CR_job91"});
    let verify = |job: &Value, check: &Value| {
        source.verify_job(&mut |path| match path {
            "repos/up/repo/actions/jobs/91" => Ok(job.clone()),
            "repos/up/repo/check-runs/91" => Ok(check.clone()),
            _ => panic!("unexpected endpoint {path}"),
        })
    };
    assert_eq!(
        verify(&job, &check).unwrap(),
        "repos/up/repo/actions/jobs/91/logs"
    );
    for (field, wrong) in [
        ("id", json!(123)),
        ("run_id", json!(51)),
        ("head_sha", json!(MERGE)),
        (
            "check_run_url",
            json!("https://api.github.com/repos/other/repo/check-runs/91"),
        ),
    ] {
        let mut wrong_job = job.clone();
        wrong_job[field] = wrong;
        assert!(verify(&wrong_job, &check).is_err());
    }
    assert!(
        verify(
            &job,
            &json!({"id":91,"head_sha":HEAD,"node_id":"CR_different"})
        )
        .is_err()
    );
    assert!(github_source(&details, &run, MERGE, "up/repo").is_none());
    assert!(github_source(&details, &run, HEAD, "other/repo").is_none());
    assert!(
        github_source(
            &details,
            "https://github.com/other/repo/actions/runs/50",
            HEAD,
            "up/repo"
        )
        .is_none()
    );
    assert!(
        github_source(
            "https://github.com/up/repo/actions/runs/51/job/91",
            &run,
            HEAD,
            "up/repo"
        )
        .is_none()
    );
    assert!(github_source("https://ci.example/job/91", &run, HEAD, "up/repo").is_none());
}

#[test]
fn gitlab_trace_verifies_project_pipeline_and_exact_synthetic_commit() {
    let source = LogSource {
        target: forge::parse_remote("https://gitlab.example.com/group/repo").unwrap(),
        request: "https://gitlab.example.com/group/repo/-/merge_requests/7".into(),
        head: HEAD.into(),
        job: Job::Gitlab {
            project: 12,
            pipeline: 50,
            sha: MERGE.into(),
            id: 91,
        },
    };
    let job = json!({"id":91,"pipeline":{"id":50,"project_id":12,"sha":MERGE}});
    let verify = |job: &Value| {
        source.verify_job(&mut |url| {
            assert_eq!(url, "projects/12/jobs/91");
            Ok(job.clone())
        })
    };
    assert_eq!(verify(&job).unwrap(), "projects/12/jobs/91/trace");
    for (field, wrong) in [
        ("id", json!(51)),
        ("project_id", json!(13)),
        ("sha", json!(HEAD)),
    ] {
        let mut wrong_job = job.clone();
        wrong_job["pipeline"][field] = wrong;
        assert!(verify(&wrong_job).is_err());
    }
}

#[test]
fn log_preview_is_plain_text_and_bounded() {
    let cancel = AtomicBool::new(false);
    let mut text =
        "step\r\n\x1b[31m失败\x1b[0m\t\x1b]8;;https://example.net\x07link\x1b]8;;\x07\n".as_bytes();
    let preview = read_preview(&mut text, &cancel).unwrap();
    assert_eq!(preview.text, "step\n失败\tlink\n");
    assert!(!preview.truncated);
    for more in [0, 1, 200_000] {
        let mut reader = std::io::repeat(b'x').take(MAX_LOG_BYTES + more);
        let preview = read_preview(&mut reader, &cancel).unwrap();
        assert_eq!(preview.text.len(), MAX_LOG_BYTES as usize);
        assert_eq!(preview.truncated, more != 0);
        assert_eq!(reader.limit(), more.saturating_sub(1));
    }
}

#[test]
fn cancellation_discards_bytes_that_arrive_after_close() {
    struct Stops<'a>(&'a AtomicBool);
    impl Read for Stops<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            self.0.store(true, Ordering::Release);
            out[0] = b'x';
            Ok(1)
        }
    }
    let cancel = AtomicBool::new(false);
    assert!(read_preview(&mut Stops(&cancel), &cancel).is_err());
}

#[test]
fn signed_redirect_requires_an_expected_https_authority() {
    for valid in [
        "https://results.actions.githubusercontent.com/log?sig=example",
        "https://pipelines.blob.core.windows.net/signed/path",
        "https://forge.example:8443/path",
    ] {
        assert!(download_url(valid, "forge.example:8443").is_some());
    }
    for invalid in [
        "https://forge.example/path",
        "https://forge.example:8443/x#fragment",
        "http://forge.example:8443/path",
        "https://127.0.0.1/log",
        "https://results.actions.githubusercontent.com.evil.example/log",
        "https://u@results.actions.githubusercontent.com/log",
        "https://results.actions.githubusercontent.com:8443/log",
        "https://fakeblob.core.windows.net/log",
        "//forge.example:8443/path",
    ] {
        assert!(
            download_url(invalid, "forge.example:8443").is_none(),
            "{invalid}"
        );
    }
}
