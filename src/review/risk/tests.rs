use super::*;

fn patch(path: &str, removed: usize) -> String {
    format!(
        "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -1,{removed} +1 @@\n{}+new\n",
        "-old\n".repeat(removed)
    )
}

fn assess(patch: &str) -> Assessment {
    Assessment::from_files(&DiffFile::parse(patch).unwrap(), false)
}

#[test]
fn review_risk_recognizes_paths_without_reading_file_contents() {
    for (path, reason) in [
        ("src/tests.rs", Reason::Tests),
        ("src/__tests__/input.ts", Reason::Tests),
        ("src/input.spec.tsx", Reason::Tests),
        ("test/parser.py", Reason::Tests),
        ("src/input_test.go", Reason::Tests),
        ("src/InputTest.java", Reason::Tests),
        ("src/InputTests.cs", Reason::Tests),
        (".github/workflows/build.yml", Reason::Ci),
        (".circleci/config.yml", Reason::Ci),
        (".gitlab-ci.yml", Reason::Ci),
        ("Jenkinsfile", Reason::Ci),
        ("crates/example/Cargo.toml", Reason::Dependencies),
        ("web/package-lock.json", Reason::Dependencies),
        ("requirements-dev.txt", Reason::Dependencies),
        ("server/pom.xml", Reason::Dependencies),
        (".cargo/config.toml", Reason::Configuration),
        ("config/runtime.json", Reason::Configuration),
        (".env.production", Reason::Configuration),
        ("vite.config.ts", Reason::Configuration),
    ] {
        assert!(assess(&patch(path, 1)).reasons.contains(&reason), "{path}");
    }
    for path in [
        "src/latest.rs",
        "docs/testing.md",
        "docs/configuration.md",
        "src/context.rs",
        "src/Latest.java",
        "src/Contest.java",
        "src/protests.cs",
    ] {
        assert_eq!(assess(&patch(path, 1)), Assessment::default(), "{path}");
    }
    // Source text that happens to name these paths is not itself a path signal.
    assert_eq!(
        assess(&patch("src/main.rs", 1).replace("+new", "+tests/Cargo.toml")),
        Assessment::default()
    );
}

#[test]
fn review_risk_uses_both_sides_of_renames_and_deduplicates_reasons() {
    let renamed = "diff --git a/tests/input.rs b/src/input.rs\nsimilarity index 100%\nrename from tests/input.rs\nrename to src/input.rs\n";
    assert_eq!(assess(renamed).reasons, [Reason::Tests]);
    let changed = assess(&patch("tests/input.test.ts", 1));
    assert_eq!(changed.reasons, [Reason::Tests]);
    let mut windows = Assessment::default();
    windows.path("Tests\\Input.RS");
    assert_eq!(windows.reasons, [Reason::Tests]);
}

#[test]
fn review_risk_counts_deletions_in_hunks_at_the_documented_threshold() {
    assert!(
        !assess(&patch("src/main.rs", 49))
            .reasons
            .contains(&Reason::LargeDeletion)
    );
    assert_eq!(
        assess(&patch("src/main.rs", 50)).reasons,
        [Reason::LargeDeletion]
    );
    // File headers are not removed source lines; neither is hunk context.
    let context = format!(
        "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1,61 +1,61 @@\n{}-old\n+new\n",
        " context\n".repeat(60)
    );
    assert_eq!(assess(&context), Assessment::default());
    let empty_deleted =
        "diff --git a/empty.rs b/empty.rs\ndeleted file mode 100644\nindex e69de29..0000000\n";
    assert_eq!(assess(empty_deleted).reasons, [Reason::DeletedFile]);
}

#[test]
fn review_risk_keeps_incomplete_and_binary_inputs_distinct_from_no_signal() {
    let binary = "diff --git a/image.png b/image.png\nindex 1111111..2222222 100644\nBinary files a/image.png and b/image.png differ\n";
    let result = assess(binary);
    assert!(result.limited && result.reasons.is_empty());
    assert!(Assessment::from_files(&[], true).limited);
    assert_eq!(Assessment::from_files(&[], false), Assessment::default());
    let files = DiffFile::parse(&patch("Cargo.toml", 1)).unwrap();
    let result = Assessment::from_files(&files, true);
    assert!(result.limited && result.reasons.contains(&Reason::Dependencies));
}

#[test]
fn review_risk_does_not_flag_unchanged_context_and_localizes_explanations() {
    let unchanged = "--- a/tests.rs\n+++ b/tests.rs\n@@ -1 +1 @@\n context\n";
    assert_eq!(assess(unchanged), Assessment::default());
    for locale in ["en", "zh-CN"] {
        let _locale = crate::test_support::scoped(locale);
        let details = assess(&patch("tests.rs", 50)).details().unwrap();
        assert!(details.contains(Reason::Tests.label()));
        assert!(details.contains(Reason::LargeDeletion.label()));
        assert!(!details.contains("review.risk_") && !details.contains("%{"));
        assert!(Assessment::default().details().is_none());
    }
}

#[test]
fn workspace_priority_uses_all_status_paths_without_claiming_content_coverage() {
    use crate::git::ChangedFile;
    let change = |path: &str, index, worktree, original: Option<&str>| ChangedFile {
        path: path.into(),
        index,
        worktree,
        original: original.map(str::to_owned),
    };
    let files = vec![
        change("a.rs", 'M', 'M', None),
        change("z.rs", 'M', 'D', None),
        change("b.rs", 'R', ' ', Some("tests/input.rs")),
        change("Cargo.toml", 'M', ' ', None),
        change("config/new.json", '?', '?', None),
        change("conflict.rs", 'D', 'U', None),
        change("docs/testing.md", ' ', 'M', None),
    ];
    let original = files.clone();
    let mut ordered: Vec<_> = files.iter().collect();
    prioritize_changes(&mut ordered);
    assert_eq!(
        ordered
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        [
            "conflict.rs",
            "z.rs",
            "Cargo.toml",
            "b.rs",
            "config/new.json",
            "a.rs",
            "docs/testing.md"
        ]
    );
    assert_eq!(files, original);
    let renamed = Assessment::from_change(&files[2]);
    assert_eq!(renamed.reasons, [Reason::Tests]);
    assert_eq!(
        Assessment::from_change(&files[1]).reasons,
        [Reason::DeletedFile]
    );
    assert!(Assessment::from_change(&files[5]).limited);
    for locale in ["en", "zh-CN"] {
        let _locale = crate::test_support::scoped(locale);
        for file in &files {
            let hint = Assessment::from_change(file);
            assert!(!hint.reasons.contains(&Reason::LargeDeletion));
            if let Some(details) = hint.change_details() {
                assert!(details.contains(conduit::i18n::text_static("review.order_scope")));
                assert!(!details.contains("review.order_") && !details.contains("%{"));
            }
        }
    }
    assert!(
        Assessment::from_change(&files[0])
            .change_details()
            .is_none()
    );
    // A fresh status must replace the old rename/deletion hints, without retaining a score.
    assert_eq!(
        Assessment::from_change(&change("z.rs", ' ', 'M', None)),
        Assessment::default()
    );
    assert_eq!(
        Assessment::from_change(&change("b.rs", ' ', 'M', None)),
        Assessment::default()
    );
    ordered.reverse();
    prioritize_changes(&mut ordered);
    assert_eq!(ordered[0].path, "conflict.rs");
    assert_eq!(ordered[3].path, "b.rs");
}
