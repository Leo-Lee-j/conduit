use super::*;

pub(crate) fn source(forge: Forge) -> Source {
    let remote = if forge == Forge::Github {
        "https://github.com/team/repo"
    } else {
        "https://gitlab.example.com:8443/a/b/repo"
    };
    Source {
        target: forge::parse_remote(remote).unwrap(),
        branch: "feat/中文#1".into(),
        head: "a".repeat(40),
        default_branch: "main".into(),
        project_id: 42,
    }
}

fn draft() -> Draft {
    Draft {
        base: "main".into(),
        title: "Fix 'upload'".into(),
        body: "body\n$HOME **markdown**".into(),
    }
}

fn capture(source: &Source, project: u64, head: &str, base: &str) -> Result<Review> {
    let github = source.target.forge == Forge::Github;
    let project_path = if github {
        "repos/team/repo"
    } else {
        "projects/a%2Fb%2Frepo"
    };
    let branches = if github {
        "repos/team/repo/branches/"
    } else {
        "projects/42/repository/branches/"
    };
    inspect(source, &draft(), &mut |path| {
        if path == project_path {
            return Ok(if github {
                json!({"full_name":"Team/Repo", "id":project})
            } else {
                json!({"path_with_namespace":"a/b/repo", "id":project})
            });
        }
        if path.contains("?state=open&") || path.contains("?scope=all&state=opened&") {
            return Ok(json!([]));
        }
        let (name, sha) = match path.strip_prefix(branches).unwrap() {
            "main" => ("main", base),
            "feat%2F%E4%B8%AD%E6%96%87%231" => ("feat/中文#1", head),
            _ => panic!("unexpected {path}"),
        };
        Ok(json!({"name":name,"commit": if github {json!({"sha":sha})} else {json!({"id":sha})}}))
    })
}

#[test]
fn duplicate_check_distinguishes_forks_and_target_branches() {
    let github = source(Forge::Github);
    let existing =
        json!({"number":17,"head":{"ref":github.branch,"repo":{"id":42}},"base":{"ref":"main"}});
    let result = check_existing(&github, &draft(), &mut |path| {
        assert_eq!(
            path,
            "repos/team/repo/pulls?state=open&head=team%3Afeat%2F%E4%B8%AD%E6%96%87%231&base=main&per_page=100"
        );
        Ok(json!([existing]))
    });
    assert!(result.unwrap_err().to_string().contains("PR #17"));
    let other = Draft {
        base: "stable".into(),
        ..draft()
    };
    assert!(check_existing(&github, &other, &mut |_| Ok(json!([existing]))).is_ok());
    let gitlab = source(Forge::Gitlab);
    let mut mr = json!({"iid":9,"source_branch":gitlab.branch,"source_project_id":99});
    assert!(check_existing(&gitlab, &draft(), &mut |_| Ok(json!([mr]))).is_ok());
    mr["source_project_id"] = json!(42);
    let result = check_existing(&gitlab, &draft(), &mut |path| {
        assert_eq!(
            path,
            "projects/42/merge_requests?scope=all&state=opened&source_branch=feat%2F%E4%B8%AD%E6%96%87%231&per_page=100"
        );
        Ok(json!([mr]))
    });
    assert!(result.unwrap_err().to_string().contains("MR !9"));
}

#[test]
fn preview_rejects_wrong_project_unpushed_head_and_identical_tips() {
    for forge in [Forge::Github, Forge::Gitlab] {
        let source = source(forge);
        let base = "b".repeat(40);
        let other = "c".repeat(40);
        assert!(capture(&source, 33, &source.head, &base).is_err());
        assert!(capture(&source, 42, &other, &base).is_err());
        assert!(capture(&source, 42, &source.head, &source.head).is_err());
        assert_ne!(
            capture(&source, 42, &source.head, &base).unwrap(),
            capture(&source, 42, &source.head, &other).unwrap()
        );
    }
}

#[test]
fn invalid_drafts_are_rejected_before_remote_checks() {
    let source = source(Forge::Github);
    for base in [
        "",
        "..",
        "bad branch",
        "a//b",
        "bad\\name",
        "ref.lock",
        "x?key",
        &source.branch,
    ] {
        let draft = Draft {
            base: base.into(),
            ..draft()
        };
        assert!(inspect(&source, &draft, &mut |_| panic!("unexpected read")).is_err());
    }
    for title in ["  ", "bad\ntitle", &"x".repeat(256)] {
        assert!(
            Draft {
                title: title.into(),
                ..draft()
            }
            .validate(&source)
            .is_err()
        );
    }
    assert!(
        Draft {
            body: "x".repeat(65537),
            ..draft()
        }
        .validate(&source)
        .is_err()
    );
}

#[test]
fn github_creation_uses_exact_refs_and_checks_both_revisions() {
    let source = source(Forge::Github);
    let review = capture(&source, 42, &source.head, &"b".repeat(40)).unwrap();
    let request = review.request();
    assert_eq!(request.method, api::Method::Post);
    assert_eq!(request.url, "https://api.github.com/repos/team/repo/pulls");
    assert_eq!(
        request.body,
        json!({"head":source.branch,"base":"main","title":draft().title,"body":draft().body})
    );
    let value = json!({"number":7,"state":"open","html_url":"https://github.com/team/repo/pull/7",
        "head":{"ref":source.branch,"sha":source.head,"repo":{"id":42}},"base":{"ref":"main","sha":review.base_sha,"repo":{"id":42}}});
    assert_eq!(review.verify(&value.to_string()).unwrap().number, 7);
    for key in [
        "/head/ref",
        "/head/sha",
        "/base/sha",
        "/base/ref",
        "/head/repo/id",
        "/base/repo/id",
        "/html_url",
        "/number",
    ] {
        let mut invalid = value.clone();
        *invalid.pointer_mut(key).unwrap() = Value::Null;
        assert!(review.verify(&invalid.to_string()).is_err());
    }
}

#[test]
fn gitlab_creation_keeps_project_host_and_rejects_mismatched_results() {
    let source = source(Forge::Gitlab);
    let review = capture(&source, 42, &source.head, &"b".repeat(40)).unwrap();
    let request = review.request();
    assert_eq!(
        request.url,
        "https://gitlab.example.com:8443/api/v4/projects/42/merge_requests"
    );
    assert_eq!(
        request.body,
        json!({"source_branch":source.branch,"target_branch":"main","target_project_id":42,"title":draft().title,"description":draft().body})
    );
    let value = json!({"iid":5,"state":"opened","web_url":"https://gitlab.example.com:8443/a/b/repo/-/merge_requests/5",
        "source_project_id":42,"target_project_id":42,"source_branch":source.branch,"target_branch":"main","sha":source.head});
    assert_eq!(review.verify(&value.to_string()).unwrap().number, 5);
    for key in [
        "source_project_id",
        "target_project_id",
        "source_branch",
        "target_branch",
        "sha",
        "iid",
        "web_url",
    ] {
        let mut invalid = value.clone();
        invalid[key] = json!("https://wrong.example/a/b/repo/-/merge_requests/5");
        assert!(review.verify(&invalid.to_string()).is_err());
    }
}
