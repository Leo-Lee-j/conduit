use super::*;

pub(crate) fn fixture(forge: Forge) -> (Subject, Value) {
    let github = forge == Forge::Github;
    let host = if github {
        "github.com"
    } else {
        "gitlab.example:8443"
    };
    let segment = if github { "pull" } else { "-/merge_requests" };
    let subject = Subject {
        target: Target {
            forge,
            host: host.into(),
            project: "team/repo".into(),
        },
        number: 7,
        branch: "feat/abc".into(),
        base: "main".into(),
        head: "a".repeat(40),
        url: format!("https://{host}/team/repo/{segment}/7"),
    };
    let pr = if github {
        json!({"number":7,"html_url":subject.url,"state":"open","merged":false,"draft":false,"mergeable":true,"mergeable_state":"clean",
            "head":{"sha":subject.head,"ref":subject.branch,"repo":{"id":12}},"base":{"sha":"b".repeat(40),"ref":"main","repo":{"id":12}}})
    } else {
        json!({"iid":7,"web_url":subject.url,"state":"opened","source_project_id":12,"target_project_id":12,"source_branch":subject.branch,"target_branch":"main","sha":subject.head,"detailed_merge_status":"mergeable"})
    };
    (subject, pr)
}

pub(crate) fn check(s: &Subject, pr: &Value, kind: Kind) -> Result<Plan> {
    s.inspect(kind, &mut |path| {
        Ok(match path {
            "repos/team/repo" => {
                json!({"id":12,"full_name":"team/repo","allow_rebase_merge":false})
            }
            "projects/team%2Frepo" => json!({"id":12,"path_with_namespace":"team/repo"}),
            "projects/12/repository/branches/main" => {
                json!({"name":"main","commit":{"id":"b".repeat(40)}})
            }
            "repos/team/repo/pulls/7" | "projects/12/merge_requests/7" => pr.clone(),
            "repos/team/repo/branches/feat%2Fabc" => {
                json!({"name":"feat/abc","commit":{"sha":"a".repeat(40)}})
            }
            "repos/team/repo/actions/workflows?per_page=100" => {
                json!({"total_count":101,"workflows":[
            {"id":51,"name":"CI","state":"active","path":".github/workflows/ci.yml"},
            {"id":52,"name":"Old","state":"disabled_manually","path":".github/workflows/old.yml"}]})
            }
            _ => panic!("unexpected read {path}"),
        })
    })
}

#[test]
fn merge_pins_revision_and_rechecks_allowed_methods() {
    let (s, pr) = fixture(Forge::Github);
    let plan = check(&s, &pr, Kind::Merge).unwrap();
    let choice = Choice::Merge("squash");
    let req = plan.request(&plan, &choice, "").unwrap();
    assert_eq!(req.method, api::Method::Put);
    assert_eq!(
        req.url,
        "https://api.github.com/repos/team/repo/pulls/7/merge"
    );
    assert_eq!(req.body, json!({"sha":s.head,"merge_method":"squash"}));
    assert!(plan.request(&plan, &Choice::Merge("rebase"), "").is_err());
    let mut other = plan.clone();
    other.base_sha = "c".repeat(40);
    assert!(plan.request(&other, &choice, "").is_err());
    other = plan.clone();
    other.choices.clear();
    assert!(plan.request(&other, &choice, "").is_err());
    assert!(
        plan.verify(
            200,
            &json!({"merged":true,"sha":"d".repeat(40)}).to_string()
        )
        .is_ok()
    );
    assert!(
        plan.verify(
            200,
            &json!({"merged":false,"sha":"d".repeat(40)}).to_string()
        )
        .is_err()
    );
}

#[test]
fn github_dispatch_requires_active_selection_and_verifiable_receipt() {
    let (s, pr) = fixture(Forge::Github);
    let plan = check(&s, &pr, Kind::Run).unwrap();
    assert!(plan.limited);
    assert_eq!(plan.choices.len(), 1);
    let choice = &plan.choices[0];
    let req = plan
        .request(&plan, choice, r#"{"mode":"quick","test":true}"#)
        .unwrap();
    assert_eq!(req.method, api::Method::Post);
    assert_eq!(
        req.url,
        "https://api.github.com/repos/team/repo/actions/workflows/51/dispatches"
    );
    assert_eq!(
        req.body,
        json!({"ref":"feat/abc","return_run_details":true,"inputs":{"mode":"quick","test":true}})
    );
    for bad in ["[]", "{", r#"{"x":null}"#, r#"{"x":{}}"#] {
        assert!(plan.request(&plan, choice, bad).is_err());
    }
    assert!(matches!(plan.verify(204, ""), Ok(Outcome::Accepted)));
    assert!(plan.verify(200, "").is_err());
    let mut response =
        json!({"workflow_run_id":18,"html_url":"https://github.com/team/repo/actions/runs/18"});
    assert!(matches!(
        plan.verify(200, &response.to_string()),
        Ok(Outcome::Run(_))
    ));
    response["workflow_run_id"] = json!(19);
    assert!(plan.verify(200, &response.to_string()).is_err());
}

#[test]
fn gitlab_merge_and_mr_pipeline_pin_project_and_response() {
    let (s, mut pr) = fixture(Forge::Gitlab);
    let plan = check(&s, &pr, Kind::Merge).unwrap();
    let req = plan.request(&plan, &Choice::ProjectDefault, "").unwrap();
    assert_eq!(
        req.url,
        "https://gitlab.example:8443/api/v4/projects/12/merge_requests/7/merge"
    );
    assert_eq!(
        req.body,
        json!({"sha":s.head,"should_remove_source_branch":false})
    );
    let run = check(&s, &pr, Kind::Run).unwrap();
    assert!(plan.verify(200, &pr.to_string()).is_err());
    pr["state"] = json!("merged");
    assert!(plan.verify(200, &pr.to_string()).is_ok());
    pr["target_project_id"] = json!(55);
    assert!(plan.verify(200, &pr.to_string()).is_err());
    let req = run.request(&run, &Choice::Pipeline, "").unwrap();
    assert_eq!(req.method, api::Method::Post);
    assert_eq!(
        req.url,
        "https://gitlab.example:8443/api/v4/projects/12/merge_requests/7/pipelines"
    );
    let mut receipt = json!({"ref":"refs/merge-requests/7/head","id":16,"web_url":"https://gitlab.example:8443/team/repo/-/pipelines/16","sha":s.head});
    assert!(run.verify(201, &receipt.to_string()).is_ok());
    receipt["sha"] = json!("c".repeat(40));
    assert!(run.verify(201, &receipt.to_string()).is_err());
    receipt["ref"] = json!("refs/merge-requests/7/merge");
    assert!(run.verify(201, &receipt.to_string()).is_ok());
    receipt["ref"] = json!("refs/merge-requests/8/merge");
    assert!(run.verify(201, &receipt.to_string()).is_err());
}

#[test]
fn remote_drift_or_forks_block_writes_and_drafts_block_merge_only() {
    for forge in [Forge::Github, Forge::Gitlab] {
        let (s, mut pr) = fixture(forge);
        pr["draft"] = json!(true);
        assert!(check(&s, &pr, Kind::Merge).is_err());
        assert!(check(&s, &pr, Kind::Run).is_ok());
        pr["draft"] = json!(false);
        let fields = if forge == Forge::Github {
            ["/head/repo/id", "/head/sha", "/base/ref", "/number"]
        } else {
            ["/source_project_id", "/sha", "/target_branch", "/iid"]
        };
        for path in fields {
            let mut changed = pr.clone();
            *changed.pointer_mut(path).unwrap() = json!(99);
            for kind in [Kind::Merge, Kind::Run] {
                assert!(check(&s, &changed, kind).is_err());
            }
        }
    }
}
