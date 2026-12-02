use super::*;

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("conduit-cargo-{}-{name}", std::process::id()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn package(&self, path: &str, name: &str, extra: &str) {
        self.write(
            &format!("{path}/Cargo.toml"),
            &format!("[package]\nname = '{name}'\nversion = '0.1.0'\nedition = '2024'\n{extra}"),
        );
        self.write(
            &format!("{path}/src/main.rs"),
            "fn main() { panic!(\"must not run\") }",
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn discovers_cargo_targets_and_features_without_running_tools_or_build_scripts() {
    let fixture = Fixture::new("targets");
    fixture.package(
        ".",
        "server",
        r#"
default-run = "worker"
[[bin]]
name = "worker"
path = "tools/worker.rs"
required-features = ["jobs"]
[[example]]
name = "library"
path = "examples/library.rs"
crate-type = ["staticlib"]
[[example]]
name = "missing"
path = "absent.rs"
"#,
    );
    for path in [
        "tools/worker.rs",
        "src/bin/admin.rs",
        "src/bin/worker.rs",
        "src/bin/nested/main.rs",
        "examples/demo.rs",
        "examples/nested/main.rs",
        "examples/library.rs",
        "examples/missing.rs",
    ] {
        fixture.write(path, "fn main() {}");
    }
    fixture.write("build.rs", "compile_error!(\"must not build\");");
    fixture.write(
        "rust-toolchain.toml",
        "[toolchain]\nchannel = 'not-installed-test-toolchain'",
    );
    let result = scan(&fixture.0);
    assert!(!result.partial);
    let names: Vec<_> = result
        .candidates
        .iter()
        .map(|v| v.config.name.as_str())
        .collect();
    assert_eq!(
        names,
        [
            "Cargo · server · worker",
            "Cargo · server · server",
            "Cargo · server · admin",
            "Cargo · server · nested",
            "Cargo · server · example demo",
            "Cargo · server · example nested"
        ]
    );
    let Template::Cargo(config) = &result.candidates[0].config.template else {
        panic!("not Cargo");
    };
    assert_eq!(config.features, ["jobs"]);
    assert!(
        result
            .candidates
            .iter()
            .all(|v| v.config.ready.is_none() && !v.guessed)
    );
}

#[test]
fn workspace_discovers_deep_members_globs_and_implicit_dependencies_with_exclusions() {
    let fixture = Fixture::new("workspace");
    fixture.write(
        "Cargo.toml",
        r#"
[workspace]
members = ["services/**/api?", "crates/[ab]*"]
exclude = ["crates/bad"]
[workspace.dependencies]
shared = { path = "internal/shared" }
"#,
    );
    fixture.package(
        "services/very/deep/api1",
        "api",
        r#"
[dependencies]
shared = { workspace = true }
worker = { path = "../worker" }
bad = { path = "../../../../crates/bad" }
"#,
    );
    fixture.package("services/very/deep/worker", "worker", "");
    fixture.package("internal/shared", "shared", "");
    fixture.package("crates/app", "app", "");
    fixture.package("crates/bad", "bad", "");
    let result = scan(&fixture.0);
    assert!(!result.partial);
    let mut packages = result
        .candidates
        .iter()
        .map(|candidate| {
            let Template::Cargo(config) = &candidate.config.template else {
                panic!("not Cargo");
            };
            assert!(
                candidate.config.cwd.contains("services")
                    || candidate.config.cwd.contains("crates")
                    || candidate.config.cwd.contains("internal")
            );
            config.package.as_deref().unwrap()
        })
        .collect::<Vec<_>>();
    packages.sort();
    assert_eq!(packages, ["api", "app", "shared", "worker"]);
}

#[test]
fn respects_target_discovery_switches_legacy_editions_and_library_only_packages() {
    for (name, settings, expected) in [
        (
            "switches",
            "edition = '2024'\nautobins = false\nautoexamples = false",
            vec!["explicit"],
        ),
        ("legacy", "", vec!["explicit"]),
        (
            "modern",
            "edition = '2024'",
            vec!["explicit", "main", "tool", "example demo"],
        ),
    ] {
        let fixture = Fixture::new(name);
        fixture.write(
            "Cargo.toml",
            &format!(
                r#"
[package]
name = "main"
version = "0.1.0"
{settings}
[[bin]]
name = "explicit"
path = "custom.rs"
"#
            ),
        );
        for path in [
            "custom.rs",
            "src/main.rs",
            "src/bin/tool.rs",
            "examples/demo.rs",
        ] {
            fixture.write(path, "fn main() {}");
        }
        let result = scan(&fixture.0);
        let mut names = result
            .candidates
            .iter()
            .map(|v| v.config.name.rsplit(" · ").next().unwrap())
            .collect::<Vec<_>>();
        names.sort();
        let mut expected = expected;
        expected.sort();
        assert_eq!(names, expected, "{name}");
    }
    let fixture = Fixture::new("library");
    fixture.write("Cargo.toml", "[package]\nname='library'\nversion='0.1.0'");
    fixture.write("src/lib.rs", "pub fn library() {}");
    fixture.write("build.rs", "fn main() {}");
    fixture.write("tests/integration.rs", "#[test] fn works() {}");
    assert!(scan(&fixture.0).candidates.is_empty());
}

#[test]
fn discovers_workspace_targets_before_scanning_large_build_directories() {
    let fixture = Fixture::new("build-artifacts");
    fixture.package(".", "app", "[workspace]\nmembers = ['crates/worker']");
    fixture.package("crates/worker", "worker", "");
    for directory in ["target", "build/libs"] {
        for i in 0..MAX_ACCESSES {
            fixture.write(&format!("{directory}/artifact-{i}.txt"), "");
        }
    }
    let result = scan(&fixture.0);
    let names = result
        .candidates
        .iter()
        .map(|candidate| candidate.config.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["Cargo · app · app", "Cargo · worker · worker"]);
    assert!(
        result.partial,
        "artifact scanning must still respect its budget"
    );
}

#[test]
fn discovers_this_repository_default_binary() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml"))
        .unwrap()
        .parse::<Value>()
        .unwrap();
    let package = &manifest["package"];
    let name = package["name"].as_str().unwrap();
    let default = package
        .get("default-run")
        .and_then(Value::as_str)
        .unwrap_or(name);
    let result = scan(root);
    let cargo = result
        .candidates
        .iter()
        .filter_map(|candidate| match &candidate.config.template {
            Template::Cargo(config) => Some(config),
            _ => None,
        })
        .collect::<Vec<_>>();
    eprintln!(
        "repository Cargo targets: {cargo:?}; partial={}",
        result.partial
    );
    assert!(cargo.iter().any(|config| {
        config.manifest == "Cargo.toml"
            && config.package.as_deref() == Some(name)
            && matches!(&config.target, CargoTarget::Bin(target) if target == default)
    }));
}

#[test]
fn shared_project_budget_limits_cargo_workspaces_and_reports_partial_results() {
    let fixture = Fixture::new("budget");
    let members = (0..40)
        .map(|i| format!("'p{i}'"))
        .collect::<Vec<_>>()
        .join(",");
    fixture.write("Cargo.toml", &format!("[workspace]\nmembers=[{members}]"));
    for i in 0..40 {
        fixture.package(&format!("p{i}"), &format!("p{i}"), "");
    }
    let result = scan(&fixture.0);
    assert!(result.partial);
    assert!(result.candidates.len() < MAX_PROJECTS);
}

#[test]
fn respects_inherited_editions_and_keeps_targets_and_members_inside_the_workspace() {
    let fixture = Fixture::new("boundaries");
    let outside = Fixture::new("outside");
    outside.package(".", "outside", "");
    let outside_path = outside.0.to_string_lossy().replace(char::from(92), "/");
    fixture.write(
        "Cargo.toml",
        &format!(
            r#"
[workspace]
members = ["crates/*", '{outside_path}']
[workspace.package]
edition = '2024'
"#
        ),
    );
    fixture.write(
        "crates/api/Cargo.toml",
        &format!(
            r#"
[package]
name = 'api'
version = '0.1.0'
edition.workspace = true
[[bin]]
name = 'escape'
path = '{outside_path}/src/main.rs'
"#
        ),
    );
    fixture.write("crates/api/src/main.rs", "fn main() {}");
    let result = scan(&fixture.0);
    assert!(!result.partial);
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.candidates[0].config.name, "Cargo · api · api");
    let Template::Cargo(mut config) = result.candidates[0].config.template.clone() else {
        unreachable!()
    };
    let root = fixture.0.canonicalize().unwrap();
    config.check_manifest(&root).unwrap();
    config.manifest = "../outside/Cargo.toml".into();
    assert!(config.validate().is_err());
    // If directory links are available, canonical checks must also reject them.
    #[cfg(windows)]
    if std::os::windows::fs::symlink_dir(&outside.0, fixture.0.join("linked")).is_ok() {
        config.manifest = "linked/Cargo.toml".into();
        assert!(config.check_manifest(&root).is_err());
        fixture.write("Cargo.toml", "[workspace]\nmembers=['linked']");
        assert!(scan(&fixture.0).candidates.is_empty());
    }
}
