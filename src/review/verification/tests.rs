use super::{copy::Copy, *};
use crate::run_configs::Template;
use std::{os::windows::process::CommandExt, sync::Arc};

struct Repo(PathBuf);

#[test]
fn controlled_history_binds_config_turn_tasks_and_tree_independently() {
    use evidence::Applicability;
    use requirements::Requirements;
    let repo = Repo::new();
    let config = repo.config("exit 0");
    let mut source = crate::app::tests::session();
    source.transcript.loaded = true;
    source.messages = serde_json::from_value(serde_json::json!([
        {"kind":"User","key":"first","text":"Fix it"}
    ]))
    .unwrap();
    let req = Requirements::capture(&repo.0, Some(&source), &[]).unwrap();
    let mut ledger = Ledger::default();
    let request = ledger.reserve(&config, Some(req.clone())).unwrap();
    let mut result = evidence::tests::ledger(&repo.0).records()[0]
        .result
        .clone()
        .unwrap();
    let mut tree = result.snapshot.clone().unwrap();
    result.outcome = Outcome::Exited(0);
    assert!(ledger.finish(&request, result));
    let ledger: Ledger = serde_json::from_slice(&serde_json::to_vec(&ledger).unwrap()).unwrap();
    let record = ledger.latest(&config).unwrap();
    assert_eq!(record.mismatch(&config, &req), None);
    assert_eq!(record.applicability(Some(&tree)), Applicability::Matches);
    tree.head.push('!');
    assert_eq!(record.applicability(Some(&tree)), Applicability::Changed);
    let edited = repo.config("exit 1");
    assert_eq!(
        ledger.latest(&edited).unwrap().mismatch(&edited, &req),
        Some("workflow.check_config_changed")
    );
    let mut other = config.clone();
    other.workspace.push("other");
    assert!(ledger.latest(&other).is_none());
    source.messages[0].text.push('!');
    let changed = Requirements::capture(&repo.0, Some(&source), &[]).unwrap();
    assert_eq!(
        record.mismatch(&config, &changed),
        Some("workflow.check_other_turn")
    );
    let mut legacy = record.clone();
    legacy.requirements.as_mut().unwrap().turn = None;
    assert_eq!(
        legacy.mismatch(&config, &req),
        Some("workflow.check_other_turn")
    );
}

#[test]
fn review_risk_respects_staged_and_unstaged_git_comparisons() {
    use crate::git::{ChangedFile, FileDiffScope, load_file_diff_scoped};
    use crate::review::risk::{Assessment, Reason};
    use gpui_kit::component::diff::DiffFile;
    let repo = Repo::new();
    let original = "line\n".repeat(60);
    fs::write(repo.0.join("input.txt"), &original).unwrap();
    repo.git(&["add", "input.txt"]);
    repo.git(&[
        "-c",
        "user.name=fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "baseline",
    ]);
    fs::write(repo.0.join("input.txt"), "line\n").unwrap();
    repo.git(&["add", "input.txt"]);
    // The worktree restores the deleted lines, while the index still deletes 59.
    fs::write(repo.0.join("input.txt"), &original).unwrap();
    let file = ChangedFile {
        index: 'M',
        worktree: 'M',
        path: "input.txt".into(),
        original: None,
    };
    let cancel = AtomicBool::new(false);
    let risk = |scope| {
        let diff = load_file_diff_scoped(&repo.0, &file, scope, &cancel).unwrap();
        Assessment::from_files(
            &DiffFile::parse(&diff.patch).unwrap(),
            !diff.notes.is_empty(),
        )
    };
    assert_eq!(risk(FileDiffScope::Staged).reasons, [Reason::LargeDeletion]);
    assert_eq!(risk(FileDiffScope::Unstaged), Assessment::default());
    assert_eq!(risk(FileDiffScope::All), Assessment::default());
}

#[test]
fn controlled_real_run_binds_requirements_and_keeps_review_evidence_after_changes() {
    use crate::review::{
        Target,
        evidence::{CodeQuery, Evidence},
        fingerprint,
    };
    use requirements::{Requirements, Status};
    let repo = Repo::new();
    let source = crate::app::tests::session();
    let mut tasks: Vec<crate::workflow::WorkItem> = vec![serde_json::from_value(serde_json::json!({
        "id":3,"workspace":repo.0,"title":"Check input","goal":"Read captured input",
        "sessions":[source.id],"criteria":[{"id":7,"text":"The copied file contains after", "done":false}],
        "status":"Active","archived":false,"created_at":10,"acceptance_revision":2
    })).unwrap()];
    fs::write(repo.0.join("input.txt"), "after\n").unwrap();
    let config = repo.config("if ((Get-Content -LiteralPath input.txt -Raw).Trim() -ne 'after') { exit 9 }; Write-Output 'captured input verified'; exit 0");
    let requirements = Requirements::capture(&repo.0, Some(&source), &tasks).unwrap();
    let mut ledger = Ledger::default();
    let request = ledger.reserve(&config, Some(requirements.clone())).unwrap();
    let result = execute(config, &AtomicBool::new(false));
    assert_eq!(result.outcome, Outcome::Exited(0));
    assert!(result.stdout.contains("captured input verified"));
    assert_eq!(result.inputs_unchanged, Some(true));
    assert!(ledger.finish(&request, result));
    let target = Target {
        workspace: repo.0.clone(),
        path: "input.txt".into(),
        source: "working-tree:All".into(),
    };
    let diff = crate::git::review_file_diff(
        &repo.0,
        "input.txt",
        crate::git::FileDiffScope::All,
        &AtomicBool::new(false),
    )
    .unwrap();
    let capture = |tasks: &[crate::workflow::WorkItem], ledger: &Ledger| {
        Evidence::capture(
            target.clone(),
            fingerprint(&diff.patch),
            Some(&source),
            tasks,
            Some(CodeQuery::WorkingTree {
                scope: crate::git::FileDiffScope::All,
            }),
            50,
            ledger,
        )
        .unwrap()
    };
    let (evidence, context) = capture(&tasks, &ledger);
    assert!(context.contains("captured input verified") && context.contains("Read captured input"));
    let record = &evidence.binding.controlled.as_ref().unwrap().records[0];
    assert_eq!(record.record.requirements, Some(requirements.clone()));
    assert_eq!(
        requirements.status(
            evidence.binding.source.as_ref(),
            &evidence.binding.requirements
        ),
        Status::Matches
    );
    tasks[0].goal = "A different requirement".into();
    let (changed, _) = capture(&tasks, &ledger);
    assert_eq!(
        requirements.status(
            changed.binding.source.as_ref(),
            &changed.binding.requirements
        ),
        Status::Changed
    );
    assert!(!tasks[0].criteria[0].done);
    assert!(ledger.remove(&repo.0, &request.id));
    let restored: Evidence =
        serde_json::from_slice(&serde_json::to_vec(&evidence).unwrap()).unwrap();
    assert!(restored.valid(&target, &fingerprint(&diff.patch)));
    assert_eq!(
        restored.binding.controlled.unwrap().records[0]
            .record
            .requirements,
        Some(requirements)
    );
}

#[test]
fn review_preparation_separates_staged_patch_from_later_worktree_changes() {
    use crate::review::evidence::{Checked, CodeQuery, Evidence, PreparedCheck};
    let _locale = crate::test_support::scoped("en");
    let repo = Repo::new();
    fs::write(repo.0.join("input.txt"), b"after\r\n").unwrap();
    repo.git(&["add", "input.txt"]);
    let target = crate::review::Target {
        workspace: repo.0.clone(),
        path: "input.txt".into(),
        source: "working-tree:Staged".into(),
    };
    let query = CodeQuery::WorkingTree {
        scope: crate::git::FileDiffScope::Staged,
    };
    let cancel = AtomicBool::new(false);
    let patch = query.read(&target, &cancel).unwrap();
    let source = crate::git::observation::read(&repo.0, &repo.0).unwrap();
    let mut value = serde_json::to_value(evidence::tests::ledger(&repo.0)).unwrap();
    value["records"][0]["result"]["snapshot"] = serde_json::to_value(&source).unwrap();
    let ledger = serde_json::from_value(value).unwrap();
    let (evidence, _) =
        Evidence::capture(target, patch.clone(), None, &[], Some(query), 50, &ledger).unwrap();
    let first = Checked::read(&evidence.binding, &cancel);
    assert_eq!(first.patch, Ok(patch.clone()));
    assert_eq!(first.worktree, Some(Ok(source)));
    fs::write(repo.0.join("outside-review.txt"), "new untracked source").unwrap();
    let changed = Checked::read(&evidence.binding, &cancel);
    assert_eq!(changed.patch, first.patch);
    assert_ne!(changed.worktree, first.worktree);
    let (_, context) = evidence
        .clone()
        .with_prepared_check(
            PreparedCheck {
                checked_at: 60,
                observed: changed,
            },
            &[],
        )
        .unwrap();
    assert!(context.contains(&evidence::Applicability::Changed.label()));
    assert!(context.contains(&conduit::i18n::text("review.prepared_patch_matches")));
    assert!(context.contains("failure output"));
    let cancelled = Checked::read(&evidence.binding, &AtomicBool::new(true));
    assert!(cancelled.worktree.unwrap().is_err());
    let _one = crate::review::execution::observation::Permit::acquire().unwrap();
    let _two = crate::review::execution::observation::Permit::acquire().unwrap();
    let busy = Checked::read(&evidence.binding, &cancel);
    assert_eq!(
        busy.worktree,
        Some(Err(conduit::i18n::text("review.snapshot_busy")))
    );
}

impl Repo {
    fn new() -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "conduit-verify-test-{}-{}-{}",
            std::process::id(),
            now(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let repo = Self(root);
        repo.git(&["init", "-q"]);
        fs::write(repo.0.join("input.txt"), b"before\r\n").unwrap();
        fs::write(repo.0.join(".gitignore"), "ignored/\n").unwrap();
        repo.git(&["add", "."]);
        repo.git(&[
            "-c",
            "user.name=fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "fixture",
        ]);
        repo
    }
    fn git(&self, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fn config(&self, script: &str) -> RunConfig {
        RunConfig {
            id: 1,
            workspace: self.0.clone(),
            name: "Verification fixture".into(),
            cwd: String::new(),
            env: vec![],
            ready: None,
            template: Template::Command {
                program: powershell().to_string_lossy().into_owned(),
                args: vec![
                    "-NoProfile".into(),
                    "-NonInteractive".into(),
                    "-Command".into(),
                    script.into(),
                ],
            },
        }
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn powershell() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap())
        .join("System32/WindowsPowerShell/v1.0/powershell.exe")
}

#[test]
fn controlled_bound_evidence_detects_changes_outside_the_reviewed_file() {
    use super::evidence::{Applicability, Runs};
    let repo = Repo::new();
    let config = repo.config("Write-Output 'ran'; exit 0");
    let mut ledger = Ledger::default();
    let request = ledger.reserve(&config, None).unwrap();
    let result = execute(config, &AtomicBool::new(false));
    assert_eq!(result.outcome, Outcome::Exited(0));
    assert!(ledger.finish(&request, result));
    let runs = Runs::capture(&ledger, &repo.0).unwrap();
    let run = &runs.records[0];
    let current = observation::read(&repo.0, &repo.0).unwrap();
    assert_eq!(run.applicability(Some(&current)), Applicability::Matches);
    // The reviewed input.txt is unchanged, but a new source file invalidates the run.
    fs::write(repo.0.join("other.rs"), "new source").unwrap();
    let changed = observation::read(&repo.0, &repo.0).unwrap();
    assert_eq!(run.applicability(Some(&changed)), Applicability::Changed);
    assert!(ledger.remove(&repo.0, &request.id));
    assert_eq!(
        run.record.result.as_ref().unwrap().outcome,
        Outcome::Exited(0)
    );
}

#[test]
fn controlled_copy_uses_captured_bytes_and_preserves_missing_and_ignored_scope() {
    let repo = Repo::new();
    fs::create_dir(repo.0.join("ignored")).unwrap();
    fs::write(repo.0.join("ignored/cache"), "outside scope").unwrap();
    fs::write(repo.0.join("new 中文.bin"), [0, 255, 10]).unwrap();
    fs::remove_file(repo.0.join("input.txt")).unwrap();
    let frozen = observation::freeze(&repo.0, &repo.0).unwrap();
    let fingerprint = frozen.snapshot.fingerprint.clone();
    fs::write(repo.0.join("new 中文.bin"), "later edits").unwrap();
    fs::write(repo.0.join("input.txt"), "restored later").unwrap();
    let mut copy = Copy::new(&frozen.snapshot.root).unwrap();
    copy.materialize(frozen, Path::new("subdir"), &AtomicBool::new(false))
        .unwrap();
    assert_eq!(
        fs::read(copy.root.join("new 中文.bin")).unwrap(),
        [0, 255, 10]
    );
    assert!(
        fs::read_to_string(copy.root.join(".git"))
            .unwrap()
            .contains("Git metadata is unavailable")
    );
    assert!(!copy.root.join("ignored").exists());
    assert!(!copy.root.join("input.txt").exists());
    assert!(copy.root.join("subdir").is_dir());
    assert!(copy.unchanged().unwrap());
    assert_ne!(
        fingerprint,
        observation::read(&repo.0, &repo.0).unwrap().fingerprint
    );
    fs::write(copy.root.join("generated.txt"), "not initially copied").unwrap();
    assert!(copy.unchanged().unwrap());
    fs::write(copy.root.join("input.txt"), "created in copy").unwrap();
    assert!(!copy.unchanged().unwrap());
    let root = copy.root.clone();
    copy.cleanup().unwrap();
    assert!(!root.exists());
    assert_eq!(
        fs::read_to_string(repo.0.join("input.txt")).unwrap(),
        "restored later"
    );
}

#[test]
fn controlled_copy_blocks_git_discovery_in_an_ancestor_repository() {
    let repo = Repo::new();
    let mut copy = Copy::new(&repo.0.canonicalize().unwrap()).unwrap();
    let nested = repo.0.join("nested-copy");
    fs::rename(&copy.root, &nested).unwrap();
    copy.root = nested;
    let output = std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(&copy.root)
        .creation_flags(0x08000000)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "must not discover the source repository"
    );
    copy.cleanup().unwrap();
    assert!(repo.0.join(".git/index").exists());
}

#[test]
fn controlled_commands_record_real_exit_output_and_copy_mutations() {
    let repo = Repo::new();
    let original_index = fs::read(repo.0.join(".git/index")).unwrap();
    let config = repo.config("[Console]::Write([IO.File]::ReadAllText((Join-Path (Get-Location) 'input.txt'))); [IO.File]::WriteAllText((Join-Path (Get-Location) 'input.txt'), 'changed'); [Console]::Error.Write('diagnostic'); exit 7");
    let result = execute(config, &AtomicBool::new(false));
    assert_eq!(result.outcome, Outcome::Exited(7), "{result:?}");
    assert_eq!(result.failure_stage, None);
    assert_eq!(result.stdout, "before\r\n");
    assert_eq!(result.stderr, "diagnostic");
    assert_eq!(result.inputs_unchanged, Some(false));
    assert!(result.snapshot.is_some());
    assert!(result.inputs.is_some());
    assert!(result.started_at_ms.unwrap() <= result.finished_at_ms);
    assert!(!result.copy_root.unwrap().exists());
    assert!(result.cleanup_error.is_none());
    assert_eq!(fs::read(repo.0.join("input.txt")).unwrap(), b"before\r\n");
    assert_eq!(fs::read(repo.0.join(".git/index")).unwrap(), original_index);
}

#[test]
fn controlled_running_copy_is_independent_of_later_source_edits() {
    let repo = Repo::new();
    fs::create_dir(repo.0.join("ignored")).unwrap();
    let marker = repo.0.join("ignored/started");
    let quoted = marker.to_string_lossy().replace('\'', "''");
    let config = repo.config(&format!("[IO.File]::WriteAllText('{quoted}', 'ready'); while (!(Test-Path '{quoted}.go')) {{ Start-Sleep -Milliseconds 10 }}; [Console]::Write([IO.File]::ReadAllText((Join-Path (Get-Location) 'input.txt'))); exit 0"));
    let worker = std::thread::spawn(move || execute(config, &AtomicBool::new(false)));
    let until = Instant::now() + Duration::from_secs(15);
    while !marker.exists() {
        assert!(Instant::now() < until, "command did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    fs::write(repo.0.join("input.txt"), "changed after launch").unwrap();
    fs::write(marker.with_extension("go"), "continue").unwrap();
    let result = worker.join().unwrap();
    assert_eq!(result.outcome, Outcome::Exited(0), "{result:?}");
    assert_eq!(result.stdout, "before\r\n");
    assert_eq!(result.inputs_unchanged, Some(true));
}

#[test]
fn controlled_cancellation_timeout_and_preparation_failures_are_not_exits() {
    let repo = Repo::new();
    let cancelled = execute(repo.config("exit 0"), &AtomicBool::new(true));
    assert_eq!(cancelled.outcome, Outcome::Cancelled);
    assert_eq!(cancelled.failure_stage, None);
    assert!(cancelled.started_at_ms.is_none());
    let result = execute_with_timeout(
        repo.config("Start-Sleep -Seconds 60"),
        &AtomicBool::new(false),
        Duration::from_millis(50),
    );
    assert_eq!(result.outcome, Outcome::TimedOut, "{result:?}");
    assert_eq!(result.failure_stage, None);
    assert!(result.cleanup_error.is_none());
    assert!(!result.copy_root.unwrap().exists());
    let signal = Arc::new(AtomicBool::new(false));
    let stop = signal.clone();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(250));
        stop.store(true, Ordering::Release);
    });
    let result = execute(repo.config("Start-Sleep -Seconds 60"), &signal);
    stopper.join().unwrap();
    assert_eq!(result.outcome, Outcome::Cancelled);
    assert!(result.cleanup_error.is_none());
    if let Some(root) = result.copy_root {
        assert!(!root.exists());
    }
    let mut config = repo.config("exit 0");
    config.cwd = "missing".into();
    let failed = execute(config, &AtomicBool::new(false));
    assert!(matches!(failed.outcome, Outcome::Failed(_)));
    assert!(failed.started_at_ms.is_none());
    assert_eq!(failed.failure_stage, Some(FailureStage::SourceSnapshot));

    let mut config = repo.config("exit 0");
    config.template = Template::Command {
        program: repo
            .0
            .join("missing-verification-program.exe")
            .to_string_lossy()
            .into_owned(),
        args: vec![],
    };
    let failed = execute(config, &AtomicBool::new(false));
    assert!(matches!(failed.outcome, Outcome::Failed(_)), "{failed:?}");
    assert!(failed.started_at_ms.is_none());
    assert_eq!(failed.failure_stage, Some(FailureStage::CommandLaunch));
}

#[test]
fn controlled_invalid_executable_records_launch_failure_before_process_start() {
    let repo = Repo::new();
    fs::write(repo.0.join("invalid.exe"), b"not a Windows executable").unwrap();
    let mut config = repo.config("");
    config.template = Template::Command {
        program: "./invalid.exe".into(),
        args: vec![],
    };
    let result = execute(config, &AtomicBool::new(false));
    assert!(matches!(result.outcome, Outcome::Failed(_)), "{result:?}");
    assert_eq!(result.failure_stage, Some(FailureStage::CommandLaunch));
    assert!(result.executable.is_some());
    assert!(result.started_at_ms.is_none());
    assert!(result.cleanup_error.is_none());
    assert!(!result.copy_root.unwrap().exists());
}

#[test]
fn controlled_output_is_bounded_without_blocking_either_pipe() {
    let repo = Repo::new();
    let result = execute(
        repo.config(
            "[Console]::Write(('o' * 100000)); [Console]::Error.Write(('e' * 100000)); exit 0",
        ),
        &AtomicBool::new(false),
    );
    assert_eq!(result.outcome, Outcome::Exited(0), "{result:?}");
    assert_eq!(result.stdout.len(), MAX_OUTPUT);
    assert_eq!(result.stderr.len(), MAX_OUTPUT);
    assert!(result.output_truncated);
}

#[test]
fn controlled_batch_wrappers_fail_before_process_start() {
    let repo = Repo::new();
    fs::write(repo.0.join("fixture.cmd"), "@echo should not run\r\n").unwrap();
    let mut config = repo.config("");
    config.template = Template::Command {
        program: "./fixture.cmd".into(),
        args: vec![],
    };
    let result = execute(config, &AtomicBool::new(false));
    assert!(matches!(result.outcome, Outcome::Failed(_)), "{result:?}");
    assert!(result.started_at_ms.is_none());
    assert!(result.stdout.is_empty());
    assert!(!result.copy_root.unwrap().exists());
}

#[test]
fn controlled_descendants_are_stopped_and_original_exit_is_retained() {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    let repo = Repo::new();
    let result = execute(repo.config("$p = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList '-NoProfile -NonInteractive -Command Start-Sleep -Seconds 60' -WindowStyle Hidden -PassThru; [Console]::Write($p.Id); exit 3"), &AtomicBool::new(false));
    assert_eq!(result.outcome, Outcome::Descendants(3), "{result:?}");
    assert!(result.cleanup_error.is_none());
    let pid: u32 = result.stdout.parse().unwrap();
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            // Job accounting can reach zero before the process handle signals.
            let state = WaitForSingleObject(process, 5000);
            CloseHandle(process);
            assert_eq!(state, WAIT_OBJECT_0, "descendant still running");
        }
    }
    assert!(!result.copy_root.unwrap().exists());
}

#[test]
fn controlled_failed_copy_cleanup_keeps_path_and_process_result() {
    use std::os::windows::fs::OpenOptionsExt;
    let repo = Repo::new();
    fs::create_dir(repo.0.join("ignored")).unwrap();
    let marker = repo.0.join("ignored/copy");
    let quoted = marker.to_string_lossy().replace('\'', "''");
    let config = repo.config(&format!("[IO.File]::WriteAllText('{quoted}', (Get-Location).Path); while (!(Test-Path '{quoted}.go')) {{ Start-Sleep -Milliseconds 10 }}; exit 9"));
    let worker = std::thread::spawn(move || {
        execute_with_timeout(config, &AtomicBool::new(false), Duration::from_secs(20))
    });
    let until = Instant::now() + Duration::from_secs(15);
    let path = loop {
        if let Ok(path) = fs::read_to_string(&marker)
            && !path.is_empty()
        {
            break PathBuf::from(path);
        }
        assert!(Instant::now() < until, "command did not start");
        std::thread::sleep(Duration::from_millis(10));
    };
    // Hold a real Windows handle without FILE_SHARE_DELETE across cleanup.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(3)
        .open(path.join("input.txt"))
        .unwrap();
    fs::write(marker.with_extension("go"), "continue").unwrap();
    let result = worker.join().unwrap();
    drop(held);
    assert_eq!(result.outcome, Outcome::Exited(9), "{result:?}");
    assert!(result.cleanup_error.is_some(), "{result:?}");
    let root = result.copy_root.unwrap();
    assert!(root.is_dir());
    fs::remove_dir_all(root).unwrap();
    assert!(
        !fs::metadata(repo.0.join("input.txt"))
            .unwrap()
            .permissions()
            .readonly()
    );
}

#[test]
fn controlled_ledger_keeps_unknown_interrupted_records_and_rejects_rebinding() {
    let repo = Repo::new();
    let config = repo.config("exit 0");
    let mut ledger = Ledger::default();
    let request = ledger.reserve(&config, None).unwrap();
    assert!(ledger.reserve(&config, None).is_err());
    assert!(!ledger.remove(&repo.0, &request.id));
    let mut rebound = request.clone();
    rebound.configuration.push('x');
    assert!(!ledger.finish(&rebound, ResultRecord::empty()));
    assert!(ledger.active(&request.id));
    let mut restored: Ledger =
        serde_json::from_str(&serde_json::to_string(&ledger).unwrap()).unwrap();
    assert!(restored.records()[0].result.is_none());
    assert!(!restored.active(&request.id));
    assert!(!restored.finish(&request, ResultRecord::empty()));
    assert!(!restored.remove(Path::new("elsewhere"), &request.id));
    assert!(restored.remove(&repo.0, &request.id));
    assert!(ledger.finish(&request, ResultRecord::empty()));
    assert!(!ledger.finish(&request, ResultRecord::empty()));
    for _ in 1..MAX_RECORDS {
        let request = ledger.reserve(&config, None).unwrap();
        assert!(ledger.finish(&request, ResultRecord::empty()));
    }
    assert!(ledger.reserve(&config, None).is_err());
}
