use super::*;

#[derive(Clone, Debug)]
pub struct PushPreview {
    pub commits: Vec<(String, String)>,
    pub has_more: bool,
    pub target_known: bool,
}

/// Review local commits without contacting or modifying the remote. Fetch mappings
/// are used rather than assuming every remote tracks refs under its own name.
pub fn load_push_preview(
    workspace: &Path,
    request: &BranchRequest,
    remote: &str,
    destination: &str,
    cancel: &AtomicBool,
) -> Result<PushPreview> {
    let git = resolve_git()
        .ok_or_else(|| anyhow!(conduit::i18n::text("git.branches.git_exe_not_found")))?;
    let branch = request
        .selected
        .as_ref()
        .ok_or_else(|| anyhow!("Missing branch"))?;
    let check = || -> Result<()> {
        if branches::context(&git, workspace, cancel)? != request.expected
            || log::resolve_commit(&git, workspace, &branch.full_ref, cancel)? != branch.oid
        {
            bail!(conduit::i18n::text(
                "git.branches.branch_or_head_changed_refresh_and_retry"
            ));
        }
        Ok(())
    };
    check()?;
    branches::validate_name(&git, workspace, destination, cancel)?;
    let target = format!("refs/heads/{destination}");
    let tracking = if remote == "." {
        Some(target.clone())
    } else {
        let remotes = run_git(&git, workspace, &["remote"], cancel)?;
        if !remotes.lines().any(|name| name == remote) {
            bail!(conduit::i18n::text(
                "git.branches.remote_no_longer_exists_refresh_to_continue"
            ));
        }
        let mappings = run_git(
            &git,
            workspace,
            &["config", "--get-all", &format!("remote.{remote}.fetch")],
            cancel,
        )
        .unwrap_or_default();
        mappings.lines().find_map(|mapping| {
            let (source, tracking) = mapping.trim_start_matches('+').split_once(':')?;
            if let Some((prefix, suffix)) = source.split_once('*') {
                let middle = target.strip_prefix(prefix)?.strip_suffix(suffix)?;
                Some(tracking.replace('*', middle))
            } else {
                (source == target).then(|| tracking.to_string())
            }
        })
    };
    let base = tracking
        .and_then(|reference| log::resolve_commit(&git, workspace, &reference, cancel).ok());
    let exclude = base.as_ref().map(|oid| format!("^{oid}"));
    let mut args = vec![
        "--no-optional-locks",
        "log",
        "--topo-order",
        "--no-show-signature",
        "--max-count=201",
        "-z",
        "--format=%H%x00%s",
        &branch.oid,
    ];
    if let Some(exclude) = &exclude {
        args.push(exclude);
    }
    args.push("--");
    let output = run_git_bounded(
        &git,
        workspace,
        &args,
        cancel,
        MAX_COMMAND_BYTES,
        COMMAND_TIMEOUT,
        false,
    )?;
    let fields: Vec<_> = output.text.split_terminator('\0').collect();
    let (rows, remainder) = fields.as_chunks::<2>();
    if !output.truncated && !remainder.is_empty() {
        bail!(conduit::i18n::text(
            "git.log.incomplete_git_log_output_refresh_and_retry"
        ));
    }
    let mut commits: Vec<_> = rows
        .iter()
        .map(|row| (row[0].to_string(), row[1].to_string()))
        .collect();
    let has_more = commits.len() > 200 || output.truncated;
    commits.truncate(200);
    check()?;
    Ok(PushPreview {
        commits,
        has_more,
        target_known: base.is_some(),
    })
}
