//! Explicit account-backed acceptance; never part of the default test run.
use super::*;
use crate::{
    chat_runtime::ChatRuntime,
    domain::{Provider, SessionRecord},
    protocol::Event,
    review::{
        evidence::{Checked, CodeQuery, Evidence, PreparedCheck},
        follow_up::{Repair, Verdict},
        verification::{self, Ledger, Outcome, requirements::Requirements},
    },
    run_configs::{RunConfig, Template},
    workflow::WorkItem,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    os::windows::process::CommandExt,
    path::Path,
    sync::{Arc, atomic::AtomicBool, mpsc::RecvTimeoutError},
    time::{Duration, Instant},
};

const FILE: &str = "config/limit.ps1";
const REQUIREMENT: &str = "Return true when Value is less than or equal to Limit, and false when it is greater. Equality must be accepted.";

struct Live {
    root: PathBuf,
    artifacts: PathBuf,
    source: SessionRecord,
    tasks: Vec<WorkItem>,
    ledger: Ledger,
}

impl Live {
    fn new() -> Self {
        let name = format!("review-live-{}-{}", verification::now(), std::process::id());
        let root = std::env::temp_dir().join(format!("conduit-{name}"));
        let artifacts = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(name);
        fs::create_dir_all(root.join("config")).unwrap();
        fs::create_dir_all(&artifacts).unwrap();
        let source = crate::app::tests::session();
        let tasks = vec![
            serde_json::from_value(json!({
                "id":1,"workspace":root,"title":"Inclusive limit","goal":REQUIREMENT,
                "sessions":[source.id],"criteria":[{"id":1,"text":REQUIREMENT,"done":false}],
                "status":"Active","archived":false,"created_at":1,"acceptance_revision":1
            }))
            .unwrap(),
        ];
        let fixture = Self {
            root,
            artifacts,
            source,
            tasks,
            ledger: Ledger::default(),
        };
        fixture.git(&["init", "-q"]);
        fs::write(
            fixture.root.join(FILE),
            "param([int]$Value, [int]$Limit)\n-not ($Value -gt $Limit)\n",
        )
        .unwrap();
        fixture.git(&["add", "config/limit.ps1"]);
        fixture.git(&[
            "-c",
            "user.name=Conduit fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "baseline",
        ]);
        fixture.write_operator("-lt");
        fixture.save(
            "fixture.json",
            &json!({"workspace":fixture.root,"requirement":REQUIREMENT}),
        );
        println!("live review artifacts: {}", fixture.artifacts.display());
        fixture
    }

    fn git(&self, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&self.root)
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(output.status.success(), "fixture git failed");
    }

    fn save(&self, name: &str, value: &impl Serialize) {
        fs::write(
            self.artifacts.join(name),
            serde_json::to_vec_pretty(value).unwrap(),
        )
        .unwrap();
    }

    fn write_operator(&self, operator: &str) {
        // Only a comparison token can come from the model, never arbitrary shell code.
        assert!(["-lt", "-le", "-gt", "-ge", "-eq", "-ne"].contains(&operator));
        fs::write(
            self.root.join(FILE),
            format!("param([int]$Value, [int]$Limit)\n$Value {operator} $Limit\n"),
        )
        .unwrap();
    }

    fn verify_command(&mut self, name: &str, expected: u32) {
        let config = RunConfig {
            id: 1, workspace: self.root.clone(), name: "Inclusive limit boundaries".into(),
            cwd: String::new(), env: vec![], ready: None,
            template: Template::Command {
                program: PathBuf::from(std::env::var_os("SystemRoot").unwrap())
                    .join("System32/WindowsPowerShell/v1.0/powershell.exe").to_string_lossy().into_owned(),
                args: vec!["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(),
                    "if (!(& ./config/limit.ps1 4 5)) { exit 11 }; if (!(& ./config/limit.ps1 5 5)) { Write-Output 'equality rejected'; exit 12 }; if (& ./config/limit.ps1 6 5) { exit 13 }; Write-Output 'all three boundary cases passed'; exit 0".into()],
            },
        };
        let requirements =
            Requirements::capture(&self.root, Some(&self.source), &self.tasks).unwrap();
        let request = self.ledger.reserve(&config, Some(requirements)).unwrap();
        let result = verification::execute(config, &AtomicBool::new(false));
        self.save(&format!("{name}-command.json"), &result);
        assert_eq!(result.outcome, Outcome::Exited(expected), "{result:?}");
        assert_eq!(result.inputs_unchanged, Some(true));
        assert!(result.cleanup_error.is_none());
        assert!(self.ledger.finish(&request, result));
    }

    fn review(&self) -> Review {
        let diff = crate::git::review_file_diff(
            &self.root,
            FILE,
            crate::git::FileDiffScope::All,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert!(diff.notes.is_empty());
        let target = Target {
            workspace: self.root.clone(),
            path: FILE.into(),
            source: "working-tree:All".into(),
        };
        let mut review = Review::capture(target, &diff.patch).unwrap();
        let (evidence, _) = Evidence::capture(
            review.target.clone(),
            review.fingerprint.clone(),
            Some(&self.source),
            &self.tasks,
            Some(CodeQuery::WorkingTree {
                scope: crate::git::FileDiffScope::All,
            }),
            crate::review::evidence::now(),
            &self.ledger,
        )
        .unwrap();
        let checked = Checked::read(&evidence.binding, &AtomicBool::new(false));
        assert_eq!(checked.patch, Ok(review.fingerprint.clone()));
        let (evidence, context) = evidence
            .with_prepared_check(
                PreparedCheck {
                    checked_at: crate::review::evidence::now(),
                    observed: checked,
                },
                &self.tasks,
            )
            .unwrap();
        let hints = crate::review::risk::Assessment::from_files(
            &gpui_kit::component::diff::DiffFile::parse(&diff.patch).unwrap(),
            false,
        )
        .details()
        .unwrap();
        review.evidence = Some(Arc::new(evidence));
        review.brief = Some(Brief::new(format!(
            "Review this captured patch against the requirements. Report only actionable defects.\n{context}\n{hints}\n```diff\n{}\n```",
            diff.patch
        )));
        review
    }

    fn turn(
        &self,
        name: &str,
        provider: Provider,
        executable: PathBuf,
        prompt: String,
    ) -> (String, String) {
        let variable = match provider {
            Provider::Claude => "CONDUIT_CLAUDE_TEST_MODEL",
            Provider::Codex => "CONDUIT_CODEX_TEST_MODEL",
            _ => unreachable!(),
        };
        let model = std::env::var(variable).ok().filter(|m| !m.is_empty());
        fs::write(self.artifacts.join(format!("{name}-prompt.txt")), &prompt).unwrap();
        self.save(
            &format!("{name}-launch.json"),
            &json!({"provider":provider,"configured_model":model,"executable":executable}),
        );
        let runtime = ChatRuntime::start_text_with_route_in(
            provider,
            executable,
            prompt,
            model,
            Default::default(),
            self.root.clone(),
        );
        let mut messages = BTreeMap::<String, String>::new();
        let mut last = None;
        let mut native_id = None;
        let mut usage = None;
        let mut failures = VecDeque::new();
        let mut activity = None;
        let start = Instant::now();
        let mut cancelled_at = None;
        let mut cancel_reason = None;
        loop {
            if start.elapsed() > Duration::from_secs(180) && cancelled_at.is_none() {
                runtime.cancel();
                cancelled_at = Some(Instant::now());
                cancel_reason = Some("model response deadline exceeded");
            }
            if cancelled_at.is_some_and(|at| at.elapsed() > Duration::from_secs(20)) {
                self.save(
                    &format!("{name}-result.json"),
                    &json!({"success":false,"error":"cleanup deadline exceeded",
                        "cancel_reason":cancel_reason,"failures":failures,"last_activity":activity}),
                );
                panic!(
                    "live model cleanup deadline exceeded; see {}",
                    self.artifacts.display()
                );
            }
            match runtime.events.recv_timeout(Duration::from_millis(250)) {
                Ok(Event::Delta { key, text }) => {
                    messages.entry(key.clone()).or_default().push_str(&text);
                    last = Some(key);
                }
                Ok(Event::Text { key, text }) => {
                    messages.insert(key.clone(), text);
                    last = Some(key);
                }
                Ok(Event::NativeId(id)) => native_id = Some(id),
                Ok(Event::Usage(value)) => usage = Some(value),
                Ok(Event::Activity(value)) => {
                    activity = Some(crate::protocol::presentation::bounded(&value));
                }
                Ok(Event::Failure(failure)) => {
                    activity = failure.retry_message().map(|message| message.render());
                    if failures.len() == 32 {
                        failures.pop_front();
                    }
                    failures.push_back(json!({
                        "diagnostic":crate::protocol::presentation::bounded(&failure.diagnostic),
                        "will_retry":failure.will_retry,"elapsed_ms":start.elapsed().as_millis()
                    }));
                    // Preserve causes even if the runtime later stalls or disconnects.
                    self.save(&format!("{name}-failures.json"), &failures);
                }
                Ok(Event::Approval(approval)) => runtime.decide(approval.id, false),
                Ok(Event::Finished { error, cancelled }) => {
                    self.save(&format!("{name}-messages.json"), &messages);
                    self.save(&format!("{name}-result.json"), &json!({
                        "success":error.is_none() && !cancelled,"error":error,"cancelled":cancelled,
                        "native_id":native_id,"usage":usage,"elapsed_ms":start.elapsed().as_millis(),
                        "cancel_reason":cancel_reason,"failures":failures,"last_activity":activity
                    }));
                    assert!(
                        error.is_none() && !cancelled,
                        "live model failed; see {}",
                        self.artifacts.display()
                    );
                    let key = last.expect("missing assistant reply");
                    let reply = messages.remove(&key).unwrap();
                    assert!(!reply.trim().is_empty() && reply.len() <= MAX_REPLY_BYTES);
                    return (key, reply);
                }
                Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => panic!("live event stream disconnected"),
            }
            if messages.values().map(String::len).sum::<usize>() > MAX_REPLY_BYTES
                && cancelled_at.is_none()
            {
                runtime.cancel();
                cancelled_at = Some(Instant::now());
                cancel_reason = Some("assistant reply size exceeded");
            }
        }
    }

    fn import(
        &self,
        name: &str,
        reviews: &mut Reviews,
        mut review: Review,
        provider: Provider,
        exe: PathBuf,
    ) -> Review {
        review.session = reviews.ai.len() as u64 + 100;
        review.session_created_at = crate::review::evidence::now();
        review.reviewer = Some(Reviewer {
            provider,
            model: std::env::var(match provider {
                Provider::Claude => "CONDUIT_CLAUDE_TEST_MODEL",
                _ => "CONDUIT_CODEX_TEST_MODEL",
            })
            .ok(),
        });
        let prompt = format!(
            "{}\n\n{}",
            review.brief.as_ref().unwrap().text,
            review.instructions()
        );
        review.request_fingerprint = Some(fingerprint(&prompt));
        self.save(&format!("{name}-request.json"), &review);
        let (message, reply) = self.turn(name, provider, exe, prompt);
        let key = review.key.clone();
        reviews.ai.push(review);
        reviews.accept_ai(&key, Some(message), Ok(&reply)).unwrap();
        self.save(&format!("{name}-reviews.json"), reviews);
        let imported = reviews.ai.last().unwrap().clone();
        assert!(
            imported.state.complete(),
            "report rejected: {:?}; see {}",
            imported.state,
            self.artifacts.display()
        );
        imported
    }
}

#[test]
#[ignore = "calls authenticated model services; set CONDUIT_REVIEW_LIVE_CLAUDE and optionally CONDUIT_REVIEW_LIVE_CODEX"]
fn real_model_review_repair_and_verification() {
    let _locale = crate::test_support::scoped("en");
    let claude = PathBuf::from(
        std::env::var_os("CONDUIT_REVIEW_LIVE_CLAUDE")
            .expect("set an absolute Claude executable path to opt in"),
    );
    assert!(claude.is_absolute() && claude.is_file());
    let cross = std::env::var_os("CONDUIT_REVIEW_LIVE_CODEX").map(PathBuf::from);
    if let Some(exe) = &cross {
        assert!(exe.is_absolute() && exe.is_file());
    }
    let mut live = Live::new();
    live.verify_command("before", 12);
    let mut reviews = Reviews::default();
    let original = live.import(
        "review",
        &mut reviews,
        live.review(),
        Provider::Claude,
        claude.clone(),
    );
    assert!(matches!(original.state, ReportState::Imported(n) if n > 0));
    let id = reviews.comments[0].id;
    assert!(
        reviews
            .comments
            .iter()
            .all(|note| note.status == Status::NeedsReview)
    );
    if let Some(exe) = &cross {
        let next = original.cross_check(Provider::Codex).unwrap();
        assert_eq!(
            next.brief.as_ref().unwrap().text,
            original.brief.as_ref().unwrap().text
        );
        let next = live.import("cross", &mut reviews, next, Provider::Codex, exe.clone());
        assert!(matches!(next.state, ReportState::Imported(n) if n > 0));
    }
    let feedback = reviews
        .feedback(&original.target, &[id], &original.fingerprint)
        .unwrap();
    let repair_prompt = format!(
        "{REQUIREMENT}\nCurrent file:\n{}\nReview feedback:\n{feedback}\nPropose the replacement comparison operator only as a JSON object with one key, operator. Allowed operators: -lt, -le, -gt, -ge, -eq, -ne. Do not output code fences or other text.",
        fs::read_to_string(live.root.join(FILE)).unwrap()
    );
    let (_, repair) = live.turn("repair", Provider::Claude, claude.clone(), repair_prompt);
    let repair: serde_json::Value =
        serde_json::from_str(&repair).expect("repair must be a JSON object");
    assert_eq!(repair.as_object().unwrap().len(), 1);
    live.write_operator(repair["operator"].as_str().unwrap());
    live.verify_command("after", 0);
    reviews
        .comments
        .iter_mut()
        .find(|note| note.id == id)
        .unwrap()
        .repair = Some(Repair {
        revision: 1,
        session: 200,
        session_created_at: 1,
        prepared_at: 1,
        reported_at: Some(crate::review::evidence::now()),
    });
    let mut verification = live.review();
    verification.follow_up = Some(
        reviews
            .verification_targets(&original.target, &[id])
            .unwrap(),
    );
    let (provider, exe) = cross
        .clone()
        .map_or((Provider::Claude, claude), |exe| (Provider::Codex, exe));
    let verification = live.import("verify", &mut reviews, verification, provider, exe);
    assert!(matches!(verification.state, ReportState::Verified(1)));
    let note = reviews.comments.iter().find(|note| note.id == id).unwrap();
    assert_eq!(note.verifications.len(), 1);
    assert_eq!(note.verifications[0].verdict, Verdict::Fixed);
    assert!(note.verification_current(&note.verifications[0]));
    assert_eq!(note.status, Status::NeedsReview);
    assert!(reviews.viewed.is_empty());
    assert!(!live.tasks[0].criteria[0].done);
    let restored: Reviews = serde_json::from_slice(&serde_json::to_vec(&reviews).unwrap()).unwrap();
    assert_eq!(restored.comments[0].verifications.len(), 1);
    live.save(
        "summary.json",
        &json!({"passed":true,"cross_engine":cross.is_some(),
        "boundary_before_exit":12,"boundary_after_exit":0,"verification":"fixed",
        "comment_status":"NeedsReview","acceptance_checked":false,
        "scope":"runtime and domain; no desktop clicks or unrestricted model edits"}),
    );
}
