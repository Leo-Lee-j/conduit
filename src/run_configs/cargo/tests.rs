use super::*;

fn config() -> CargoConfig {
    CargoConfig {
        manifest: "crates/server/Cargo.toml".into(),
        target: CargoTarget::Bin("server".into()),
        package: Some("my-server".into()),
        features: vec!["tls".into(), "my-server/logging".into()],
        no_default_features: true,
        profile: Some("release".into()),
        args: vec![
            "--port".into(),
            "8080".into(),
            "two words".into(),
            "--release".into(),
        ],
    }
}

#[test]
fn cargo_preserves_separate_build_and_application_arguments_and_roundtrips() {
    let root = std::env::temp_dir().join("conduit cargo 中文");
    let template = Template::Cargo(config());
    let serialized = serde_json::to_string(&template).unwrap();
    let restored: Template = serde_json::from_str(&serialized).unwrap();
    let (_, program, args) = restored.invocation(&root.join("other"), &root).unwrap();
    assert_eq!(program, "cargo");
    assert_eq!(args[0..2], ["run", "--manifest-path"]);
    let manifest = crate::child::normalized_dir(&root.join("crates/server/Cargo.toml"));
    assert_eq!(Path::new(&args[2]), manifest);
    assert_eq!(
        args[3..],
        [
            "--package",
            "my-server",
            "--bin",
            "server",
            "--features",
            "tls,my-server/logging",
            "--no-default-features",
            "--profile",
            "release",
            "--",
            "--port",
            "8080",
            "two words",
            "--release",
        ]
    );
    let Template::Cargo(mut example) = restored else {
        panic!("Cargo template lost");
    };
    example.target = CargoTarget::Example("demo".into());
    example.package = None;
    example.features.clear();
    example.args.clear();
    example.profile = None;
    example.no_default_features = false;
    assert_eq!(
        example.invocation(&root).unwrap()[3..],
        ["--example", "demo"]
    );

    // Existing saved template JSON remains readable; new optional flags default safely.
    let old: Template =
        serde_json::from_str(r#"{"kind":"command","program":"cmd","args":[]}"#).unwrap();
    assert!(matches!(old, Template::Command { .. }));
    let minimal: Template = serde_json::from_str(
        r#"{"kind":"cargo","manifest":"Cargo.toml","target":{"kind":"bin","name":"app"}}"#,
    )
    .unwrap();
    let Template::Cargo(minimal) = minimal else {
        unreachable!()
    };
    assert!(!minimal.no_default_features);
    assert!(minimal.features.is_empty());
}

#[test]
fn cargo_rejects_escaping_manifests_and_invalid_options() {
    for manifest in [
        "../Cargo.toml",
        "Cargo.lock",
        "",
        "a/../../Cargo.toml",
        "C:/Cargo.toml",
    ] {
        let mut config = config();
        config.manifest = manifest.into();
        assert!(config.validate().is_err(), "{manifest}");
    }
    for name in ["--example", "bad name", "../bin", "a\nb", ""] {
        let mut config = config();
        config.target = CargoTarget::Bin(name.into());
        assert!(config.validate().is_err(), "{name:?}");
    }
    let mut config = config();
    config.features = vec!["--all-features".into()];
    assert!(config.validate().is_err());
    config.features.clear();
    config.profile = Some("--target".into());
    assert!(config.validate().is_err());
}
