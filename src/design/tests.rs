#[test]
fn artboard_manifest_loads_relative_html_and_refuses_invalid_batches() {
    let fixture = Fixture::new();
    let root = &fixture.source;
    let manifest = root.join(board_manifest::NAME);
    assert!(board_manifest::entries(root).unwrap().is_empty());
    fs::write(root.join("assets/B.html"), "B").unwrap();
    fs::write(&manifest, r#"{"entries":["index.html","assets/B.html"]}"#).unwrap();
    assert_eq!(
        board_manifest::entries(root).unwrap(),
        [root.join("index.html"), root.join("assets/B.html")]
    );
    for entry in [
        "../outside.html",
        "style.css",
        "missing.html",
        "https://example.com/a.html",
    ] {
        fs::write(
            &manifest,
            serde_json::json!({"entries":["index.html",entry]}).to_string(),
        )
        .unwrap();
        assert!(board_manifest::entries(root).is_err());
    }
}

mod project_types;
mod working_copy;

use super::*;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

static FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    base: PathBuf,
    source: PathBuf,
    library: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "conduit-design-test-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            FIXTURE_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let source = base.join("artwork");
        let library = base.join("revisions");
        fs::create_dir_all(source.join("assets")).unwrap();
        fs::write(
            source.join("index.html"),
            "<img src='assets/logo.bin'><link href='style.css'>",
        )
        .unwrap();
        fs::write(source.join("style.css"), "body { color: #123456 }").unwrap();
        fs::write(source.join("assets/logo.bin"), [0, 255, 128, 1, 2, 0]).unwrap();
        Self {
            base,
            source,
            library,
        }
    }

    fn task(&self) -> crate::workflow::WorkItem {
        serde_json::from_value(serde_json::json!({
            "id": 42, "workspace": self.base, "title": "Subscription settings", "goal": "Show all plans",
            "branch": null, "sessions": [7], "criteria": [{"text": "Keyboard navigation works", "done": true}],
            "status": "Active", "archived": false, "created_at": 1
        })).unwrap()
    }

    fn capture(&self) -> DesignRevision {
        capture_revision(
            &self.source,
            Path::new("index.html"),
            &self.library,
            &self.task(),
        )
        .unwrap()
    }
}

fn make_writable(path: &Path) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    #[cfg(windows)]
    // Windows clears FILE_ATTRIBUTE_READONLY; Unix preserves all unrelated bits below.
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        permissions.set_mode(permissions.mode() | 0o200);
    }
    fs::set_permissions(path, permissions).unwrap();
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fn clear(path: &Path) {
            let Ok(info) = fs::symlink_metadata(path) else {
                return;
            };
            #[cfg(windows)]
            let link = {
                use std::os::windows::fs::MetadataExt;
                info.file_attributes() & 0x400 != 0
            };
            #[cfg(not(windows))]
            let link = info.file_type().is_symlink();
            if link {
                let _ = fs::remove_file(path);
                let _ = fs::remove_dir(path);
                return;
            }
            if info.is_dir() {
                if let Ok(entries) = fs::read_dir(path) {
                    for entry in entries.flatten() {
                        clear(&entry.path());
                    }
                }
                let _ = fs::remove_dir(path);
            } else {
                make_writable(path);
                let _ = fs::remove_file(path);
            }
        }
        // Only this unique, owned test fixture; never walk user paths or links.
        clear(&self.base);
    }
}

#[test]
fn snapshot_retains_binary_files_and_requirements_after_source_deletion() {
    let fixture = Fixture::new();
    let revision = fixture.capture();
    assert_eq!(revision.files.len(), 3);
    assert_eq!(
        fs::read(revision.snapshot_root.join("files/assets/logo.bin")).unwrap(),
        [0, 255, 128, 1, 2, 0]
    );
    assert_eq!(
        revision.requirements.criteria[0].text,
        "Keyboard navigation works"
    );
    assert!(revision.requirements.criteria[0].done);
    fs::remove_dir_all(&fixture.source).unwrap();
    let restored = load_revision(&revision.snapshot_root).unwrap();
    assert_eq!(restored, revision);
    verify_revision(&restored).unwrap();
    assert!(restored.entry_path().is_file());
}

#[test]
fn defaults_roundtrip_and_new_revision_never_changes_implementation_baseline() {
    let fixture = Fixture::new();
    let mut state: DesignState = serde_json::from_str("{}").unwrap();
    let id = state.create_project(&fixture.task(), Some(7)).unwrap();
    let first = fixture.capture();
    state.add_revision(id, first.clone()).unwrap();
    state.bind_implementation(id, 8, &first.id).unwrap();
    fs::write(fixture.source.join("style.css"), "body { color: red }").unwrap();
    let second = fixture.capture();
    state.add_revision(id, second.clone()).unwrap();
    assert_eq!(state.project(id).unwrap().viewed().unwrap().id, second.id);
    assert_eq!(state.project(id).unwrap().adopted().unwrap().id, first.id);
    state.select_revision(id, &first.id).unwrap();
    state.select_revision(id, &second.id).unwrap();
    assert_eq!(state.project(id).unwrap().adopted().unwrap().id, first.id);
    let restored: DesignState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    restored.validate().unwrap();
    assert_eq!(restored, state);
    let prompt = handoff_prompt(restored.project(id).unwrap(), &first);
    assert!(prompt.contains(&first.entry_path().display().to_string()));
    assert!(prompt.contains("Show all plans") && prompt.contains("Keyboard navigation works"));
    assert!(!prompt.contains(&second.id));
    verify_revision(&first).unwrap();
    let before = state.clone();
    assert!(state.bind_implementation(id, 0, &first.id).is_err());
    assert!(state.bind_implementation(id, 7, &first.id).is_err());
    assert!(state.select_revision(id, "missing").is_err());
    assert_eq!(before, state);
}

#[test]
fn upsert_cannot_rewrite_history_identity_or_baseline() {
    let fixture = Fixture::new();
    let mut state = DesignState::default();
    let id = state.create_project(&fixture.task(), None).unwrap();
    let first = fixture.capture();
    state.add_revision(id, first.clone()).unwrap();
    state.bind_implementation(id, 8, &first.id).unwrap();
    let saved = state.clone();
    let mut changed = state.project(id).unwrap().clone();
    changed.revisions[0].requirements.goal = "altered".into();
    assert!(state.upsert_project(changed).is_err());
    let mut changed = state.project(id).unwrap().clone();
    changed.implementation = None;
    assert!(state.upsert_project(changed).is_err());
    let mut changed = state.project(id).unwrap().clone();
    changed.task_id += 1;
    assert!(state.upsert_project(changed).is_err());
    assert!(state.add_revision(id, first).is_err());
    assert_eq!(state, saved);
    let mut changed = state.project(id).unwrap().clone();
    changed.title = "Edited title".into();
    state.upsert_project(changed).unwrap();
    assert_eq!(state.project(id).unwrap().title, "Edited title");
}

#[test]
fn newer_coding_session_preserves_history_and_old_sessions_cannot_change_baselines() {
    let fixture = Fixture::new();
    let mut state = DesignState::default();
    let id = state.create_project(&fixture.task(), Some(7)).unwrap();
    let first = fixture.capture();
    state.add_revision(id, first.clone()).unwrap();
    state.bind_implementation(id, 8, &first.id).unwrap();
    // Old persisted data without the added history field still loads.
    let mut old_json = serde_json::to_value(&state).unwrap();
    old_json["projects"][0]
        .as_object_mut()
        .unwrap()
        .remove("implementation_history");
    let mut state: DesignState = serde_json::from_value(old_json).unwrap();
    state.validate().unwrap();
    assert!(state.project(id).unwrap().implementation_history.is_empty());
    assert_eq!(
        state
            .project(id)
            .unwrap()
            .binding_for_session(8)
            .unwrap()
            .revision_id,
        first.id
    );

    fs::write(fixture.source.join("style.css"), "body { color: blue }").unwrap();
    let second = fixture.capture();
    state.add_revision(id, second.clone()).unwrap();
    let before = state.clone();
    assert!(state.bind_implementation(id, 8, &second.id).is_err());
    assert_eq!(state, before);
    state.bind_implementation(id, 9, &second.id).unwrap();
    let project = state.project(id).unwrap();
    assert_eq!(
        project.binding_for_session(8).unwrap().revision_id,
        first.id
    );
    assert_eq!(
        project.binding_for_session(9).unwrap().revision_id,
        second.id
    );
    assert_eq!(project.implementation.as_ref().unwrap().coding_session, 9);
    assert_eq!(project.implementation_history.len(), 1);
    assert!(project.binding_for_session(99).is_none());
    let before = state.clone();
    assert!(state.bind_implementation(id, 8, &second.id).is_err());
    assert!(state.bind_implementation(id, 9, &first.id).is_err());
    state.bind_implementation(id, 8, &first.id).unwrap();
    state.bind_implementation(id, 9, &second.id).unwrap();
    assert_eq!(state, before);
    let mut update = state.project(id).unwrap().clone();
    update.implementation_history.clear();
    assert!(state.upsert_project(update).is_err());
    let restored: DesignState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    restored.validate().unwrap();
    assert_eq!(restored, state);
    let mut duplicate = restored.clone();
    let project = duplicate.project_mut(id).unwrap();
    project
        .implementation_history
        .push(project.implementation.as_ref().unwrap().clone());
    assert!(duplicate.validate().is_err());

    let other = state.create_project(&fixture.task(), None).unwrap();
    state.add_revision(other, second.clone()).unwrap();
    let before = state.clone();
    assert!(state.bind_implementation(other, 8, &second.id).is_err());
    assert!(state.bind_implementation(other, 9, &second.id).is_err());
    assert_eq!(state, before);
    state.project_mut(other).unwrap().implementation = Some(ImplementationBinding {
        coding_session: 9,
        revision_id: second.id,
    });
    assert!(state.validate().is_err());
}

#[test]
fn a_captured_revision_cannot_be_redirected_before_add() {
    let fixture = Fixture::new();
    let mut state = DesignState::default();
    let id = state.create_project(&fixture.task(), None).unwrap();
    let mut revision = fixture.capture();
    revision.snapshot_root = fixture.source.clone();
    assert!(state.add_revision(id, revision).is_err());
    assert!(state.project(id).unwrap().revisions.is_empty());
}

#[test]
fn detects_same_size_changes_additions_and_removals_while_ignoring_build_trees() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.source.join("node_modules/pkg")).unwrap();
    fs::write(fixture.source.join("node_modules/pkg/ignored"), "ignored").unwrap();
    fs::create_dir(fixture.source.join("target")).unwrap();
    fs::write(fixture.source.join("target/ignored"), "ignored").unwrap();
    let revision = fixture.capture();
    assert_eq!(revision.files.len(), 3);
    let compare = || {
        working_copy_diff(
            &revision,
            &fixture.source,
            &revision.entry,
            &revision.requirements,
        )
        .unwrap()
    };
    assert!(compare().is_empty());
    fs::write(
        fixture.source.join("assets/logo.bin"),
        [0, 254, 128, 1, 2, 0],
    )
    .unwrap();
    fs::remove_file(fixture.source.join("style.css")).unwrap();
    fs::write(fixture.source.join("new.txt"), "new").unwrap();
    use revision_diff::FileEdit;
    assert_eq!(
        compare().files.as_ref(),
        &[
            ("assets/logo.bin".into(), FileEdit::Modified),
            ("new.txt".into(), FileEdit::Added),
            ("style.css".into(), FileEdit::Removed),
        ]
    );
    verify_revision(&revision).unwrap();
}

#[test]
fn rejects_traversal_absolute_entries_streams_and_destination_inside_artwork() {
    let fixture = Fixture::new();
    for entry in [
        "../outside.html",
        "assets/../../index.html",
        "assets\\..\\index.html",
        "C:\\outside.html",
        "/outside.html",
        "index.html:payload",
        "CON",
        "index.html.",
    ] {
        assert!(
            capture_revision(
                &fixture.source,
                Path::new(entry),
                &fixture.library,
                &fixture.task()
            )
            .is_err(),
            "{entry}"
        );
    }
    assert!(
        capture_revision(
            &fixture.source,
            Path::new("index.html"),
            &fixture.source.join("snapshots"),
            &fixture.task()
        )
        .is_err()
    );
    assert!(!fixture.source.join("snapshots").exists());
    assert!(
        capture_revision(
            &fixture.source,
            Path::new("missing.html"),
            &fixture.library,
            &fixture.task()
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(&fixture.library).unwrap().count(), 0);
}

#[test]
fn all_capture_limits_fail_without_publishing() {
    let fixture = Fixture::new();
    for limits in [
        CaptureLimits {
            max_files: 1,
            ..Default::default()
        },
        CaptureLimits {
            max_file_bytes: 2,
            ..Default::default()
        },
        CaptureLimits {
            max_total_bytes: 3,
            ..Default::default()
        },
        CaptureLimits {
            max_entries: 1,
            ..Default::default()
        },
    ] {
        assert!(
            capture_revision_with_limits(
                &fixture.source,
                Path::new("index.html"),
                &fixture.library,
                &fixture.task(),
                limits
            )
            .is_err()
        );
        assert_eq!(fs::read_dir(&fixture.library).unwrap().count(), 0);
    }
    fs::create_dir_all(fixture.source.join("one/two/three")).unwrap();
    assert!(
        capture_revision_with_limits(
            &fixture.source,
            Path::new("index.html"),
            &fixture.library,
            &fixture.task(),
            CaptureLimits {
                max_depth: 1,
                ..Default::default()
            }
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(&fixture.library).unwrap().count(), 0);
}

#[test]
fn rejects_source_hard_links_and_preserves_existing_revisions() {
    let fixture = Fixture::new();
    let previous = fixture.capture();
    let outside = fixture.base.join("outside-secret.bin");
    fs::write(&outside, "secret").unwrap();
    fs::hard_link(&outside, fixture.source.join("linked.bin")).unwrap();
    assert!(
        capture_revision(
            &fixture.source,
            Path::new("index.html"),
            &fixture.library,
            &fixture.task()
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(&fixture.library).unwrap().count(), 1);
    verify_revision(&previous).unwrap();
    assert_eq!(fs::read_to_string(outside).unwrap(), "secret");
}

#[test]
fn concurrent_addition_is_detected_before_publication() {
    let fixture = Fixture::new();
    let result = capture::capture_with_hook(
        &fixture.source,
        Path::new("index.html"),
        &fixture.library,
        &fixture.task(),
        || {
            fs::write(fixture.source.join("new-during-capture.txt"), "new").unwrap();
        },
    );
    assert!(result.unwrap_err().contains("changed during capture"));
    assert_eq!(fs::read_dir(&fixture.library).unwrap().count(), 0);
}

#[test]
fn publication_collision_never_replaces_an_existing_directory_or_confirms_state() {
    let fixture = Fixture::new();
    let previous = fixture.capture();
    let mut state = DesignState::default();
    let project = state.create_project(&fixture.task(), None).unwrap();
    state.add_revision(project, previous.clone()).unwrap();
    state.bind_implementation(project, 8, &previous.id).unwrap();
    let before = state.clone();
    let result = capture::capture_with_hook(
        &fixture.source,
        Path::new("index.html"),
        &fixture.library,
        &fixture.task(),
        || {
            let stage = fs::read_dir(&fixture.library)
                .unwrap()
                .flatten()
                .find(|entry| entry.file_name().to_string_lossy().starts_with(".capture-"))
                .unwrap();
            let name = stage
                .file_name()
                .to_string_lossy()
                .trim_start_matches(".capture-")
                .to_owned();
            let collision = fixture.library.join(name);
            fs::create_dir(&collision).unwrap();
            fs::write(collision.join("existing.txt"), "preserve").unwrap();
        },
    );
    assert!(result.is_err());
    assert_eq!(state, before);
    let entries: Vec<_> = fs::read_dir(&fixture.library).unwrap().flatten().collect();
    assert_eq!(entries.len(), 2);
    assert!(
        entries
            .iter()
            .all(|entry| !entry.file_name().to_string_lossy().starts_with(".capture-"))
    );
    assert!(entries.iter().any(|entry| {
        fs::read_to_string(entry.path().join("existing.txt"))
            .ok()
            .as_deref()
            == Some("preserve")
    }));
    verify_revision(&previous).unwrap();
}

#[cfg(windows)]
#[test]
fn capture_pins_source_files_and_directory_identity_until_publication() {
    let fixture = Fixture::new();
    let revision = capture::capture_with_hook(
        &fixture.source,
        Path::new("index.html"),
        &fixture.library,
        &fixture.task(),
        || {
            assert!(
                fs::write(fixture.source.join("index.html"), "changed while capturing").is_err()
            );
            assert!(
                fs::rename(
                    fixture.source.join("assets"),
                    fixture.base.join("moved-assets")
                )
                .is_err()
            );
            assert!(fs::rename(&fixture.source, fixture.base.join("moved-source")).is_err());
        },
    )
    .unwrap();
    verify_revision(&revision).unwrap();
    let compare = || {
        working_copy_diff(
            &revision,
            &fixture.source,
            &revision.entry,
            &revision.requirements,
        )
        .unwrap()
    };
    assert!(compare().is_empty());
}

#[test]
fn tampered_content_manifest_and_unexpected_files_fail_verification() {
    let fixture = Fixture::new();
    let revision = fixture.capture();
    let entry = revision.entry_path();
    let original = fs::read(&entry).unwrap();
    make_writable(&entry);
    fs::write(&entry, "tampered").unwrap();
    assert!(load_revision(&revision.snapshot_root).is_err());
    fs::write(&entry, original).unwrap();
    fs::write(revision.snapshot_root.join("files/extra.txt"), "extra").unwrap();
    assert!(verify_revision(&revision).is_err());
    fs::remove_file(revision.snapshot_root.join("files/extra.txt")).unwrap();
    let manifest = revision.manifest_path();
    make_writable(&manifest);
    let mut json: serde_json::Value =
        serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    json["requirements"]["goal"] = "invented requirement".into();
    fs::write(&manifest, serde_json::to_vec(&json).unwrap()).unwrap();
    assert!(load_revision(&revision.snapshot_root).is_err());
}

#[test]
fn library_can_be_restored_at_another_location() {
    let fixture = Fixture::new();
    let revision = fixture.capture();
    let restored_path = fixture.base.join("restored");
    fs::rename(&revision.snapshot_root, &restored_path).unwrap();
    let restored = load_revision(&restored_path).unwrap();
    assert_eq!(restored.sha256, revision.sha256);
    assert_eq!(restored.id, revision.id);
    assert!(restored.entry_path().is_file());
    verify_revision(&restored).unwrap();
}

#[cfg(windows)]
#[test]
fn rejects_junction_in_source_root_ancestor_and_destination() {
    use std::os::windows::process::CommandExt;
    let fixture = Fixture::new();
    let outside = fixture.base.join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("index.html"), "outside").unwrap();
    let junction = fixture.source.join("escape");
    let create = |link: &Path, target: &Path| {
        let output = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .creation_flags(0x08000000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    create(&junction, &outside);
    assert!(
        capture_revision(
            &fixture.source,
            Path::new("index.html"),
            &fixture.library,
            &fixture.task()
        )
        .is_err()
    );
    assert!(
        capture_revision(
            &junction,
            Path::new("index.html"),
            &fixture.library,
            &fixture.task()
        )
        .is_err()
    );
    fs::remove_dir(&junction).unwrap();
    let library_link = fixture.base.join("library-link");
    create(&library_link, &outside);
    assert!(
        capture_revision(
            &fixture.source,
            Path::new("index.html"),
            &library_link,
            &fixture.task()
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(outside.join("index.html")).unwrap(),
        "outside"
    );
}

#[cfg(unix)]
#[test]
fn rejects_symbolic_links_in_source_and_ancestors() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    symlink(
        fixture.base.join("not-existing"),
        fixture.source.join("broken"),
    )
    .unwrap();
    assert!(
        capture_revision(
            &fixture.source,
            Path::new("index.html"),
            &fixture.library,
            &fixture.task()
        )
        .is_err()
    );
    fs::remove_file(fixture.source.join("broken")).unwrap();
    let alias = fixture.base.join("alias");
    symlink(&fixture.source, &alias).unwrap();
    assert!(
        capture_revision(
            &alias,
            Path::new("index.html"),
            &fixture.library,
            &fixture.task()
        )
        .is_err()
    );
}

#[test]
fn legacy_project_conversations_roundtrip_without_rebinding_the_coding_baseline() {
    let fixture = Fixture::new();
    let mut state = DesignState::default();
    let project = state.create_project(&fixture.task(), Some(7)).unwrap();
    let revision = fixture.capture();
    state.add_revision(project, revision.clone()).unwrap();
    state.bind_implementation(project, 8, &revision.id).unwrap();
    let mut legacy = serde_json::to_value(&state).unwrap();
    legacy["projects"][0]
        .as_object_mut()
        .unwrap()
        .remove("design_session_history");
    let mut state: DesignState = serde_json::from_value(legacy).unwrap();
    state.activate_conversation(project, 9).unwrap();
    state.activate_conversation(project, 7).unwrap();
    state.activate_conversation(project, 7).unwrap();
    let state: DesignState = serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    state.validate().unwrap();
    let saved = state.project(project).unwrap();
    assert_eq!(saved.conversations().collect::<Vec<_>>(), [7, 9]);
    assert_eq!(saved.viewed().unwrap().id, revision.id);
    assert_eq!(
        saved.binding_for_session(8).unwrap().revision_id,
        revision.id
    );
    let mut state = state;
    assert!(state.bind_implementation(project, 9, &revision.id).is_err());
    assert!(state.activate_conversation(project, 8).is_err());
    let other = state.create_project(&fixture.task(), None).unwrap();
    assert!(state.activate_conversation(other, 9).is_err());
    assert!(state.conversation_owner(8).is_none());
}
