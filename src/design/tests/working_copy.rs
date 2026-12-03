use super::*;
use revision_diff::{CriterionEdit, FileEdit};

#[test]
fn compares_the_selected_root_after_the_original_directory_is_gone() {
    let fixture = Fixture::new();
    let revision = fixture.capture();
    let moved = fixture.base.join("moved");
    fs::rename(&fixture.source, &moved).unwrap();

    let compare =
        |entry: &Path| working_copy_diff(&revision, &moved, entry, &revision.requirements);
    // The UI receives this result from a background worker and labels the directory change itself.
    let unchanged = std::thread::scope(|s| s.spawn(|| compare(&revision.entry)).join().unwrap());
    assert!(unchanged.unwrap().is_empty());

    let entry_only = compare(Path::new("style.css")).unwrap();
    assert!(entry_only.files.is_empty());
    assert_eq!(
        entry_only.entry,
        Some((revision.entry.clone(), "style.css".into()))
    );

    fs::rename(moved.join("index.html"), moved.join("assets/preview.html")).unwrap();
    fs::write(moved.join("assets/logo.bin"), [0, 254, 128, 1, 2, 0]).unwrap();
    let removed_entry = compare(&revision.entry).unwrap();
    assert!(
        removed_entry
            .files
            .contains(&("index.html".into(), FileEdit::Removed))
    );
    let diff = compare(Path::new(r"assets\preview.html")).unwrap();
    assert_eq!(
        diff.entry,
        Some((revision.entry.clone(), "assets/preview.html".into()))
    );
    assert_eq!(
        diff.files.as_ref(),
        &[
            ("assets/logo.bin".into(), FileEdit::Modified),
            ("assets/preview.html".into(), FileEdit::Added),
            ("index.html".into(), FileEdit::Removed),
        ]
    );
}

#[test]
fn compares_current_requirements_even_when_artwork_and_entry_are_unchanged() {
    let fixture = Fixture::new();
    let revision = fixture.capture();
    let mut current = revision.requirements.clone();
    current.title = "Settings".into();
    current.goal = "Explain available plans".into();
    current.criteria[0].done = false;
    current.criteria.push(AcceptanceSnapshot {
        text: "Show monthly prices".into(),
        done: true,
    });

    let diff = working_copy_diff(&revision, &fixture.source, &revision.entry, &current).unwrap();
    assert!(!diff.is_empty());
    assert!(diff.files.is_empty());
    assert!(diff.entry.is_none());
    assert_eq!(
        diff.title,
        Some((revision.requirements.title.clone(), current.title))
    );
    assert_eq!(
        diff.goal,
        Some((revision.requirements.goal.clone(), current.goal))
    );
    assert!(
        matches!(diff.criteria.as_slice(), [CriterionEdit::Removed(1, old), CriterionEdit::Added(1, toggled), CriterionEdit::Added(2, new)]
        if old == &revision.requirements.criteria[0] && toggled == &current.criteria[0] && new == &current.criteria[1])
    );
}

#[test]
fn requires_an_existing_root_and_an_included_relative_file() {
    let fixture = Fixture::new();
    let revision = fixture.capture();
    let compare = |root: &Path, entry: &Path| {
        working_copy_diff(&revision, root, entry, &revision.requirements)
    };
    assert!(compare(&fixture.base.join("missing"), &revision.entry).is_err());
    assert!(compare(&fixture.source.join("index.html"), &revision.entry).is_err());
    fs::create_dir(fixture.source.join("target")).unwrap();
    fs::write(fixture.source.join("target/ignored.html"), "ignored").unwrap();
    for entry in [
        "",
        "../index.html",
        "missing.html",
        "assets",
        "target/ignored.html",
    ] {
        assert!(
            compare(&fixture.source, Path::new(entry)).is_err(),
            "entry {entry:?}"
        );
    }
    assert!(compare(&fixture.source, &fixture.source.join("index.html")).is_err());
}

#[test]
fn enforces_revision_scan_limits_and_current_requirement_limits() {
    let fixture = Fixture::new();
    let entry = Path::new("index.html");
    let revision = capture_revision_with_limits(
        &fixture.source,
        entry,
        &fixture.library,
        &fixture.task(),
        CaptureLimits {
            max_files: 3,
            ..Default::default()
        },
    )
    .unwrap();
    let compare = |requirements: &RequirementSnapshot| {
        working_copy_diff(&revision, &fixture.source, entry, requirements)
    };
    let mut oversized = revision.requirements.clone();
    oversized
        .criteria
        .resize(51, revision.requirements.criteria[0].clone());
    assert!(compare(&oversized).is_err());
    fs::write(fixture.source.join("fourth"), "extra").unwrap();
    assert!(compare(&revision.requirements).is_err());
}
