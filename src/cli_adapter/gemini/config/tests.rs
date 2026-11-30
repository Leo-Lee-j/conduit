use super::*;
use crate::domain::Provider;

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "conduit-gemini-native-config-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&path).unwrap();
        fs::create_dir(path.join("policies")).unwrap();
        Self(path)
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn service_profiles_isolate_auth_share_history_and_clean_up_independently() {
    let fixture = Fixture::new();
    let native = fixture.0.join(".gemini");
    fs::create_dir_all(native.join("tmp/project/chats")).unwrap();
    fs::create_dir_all(native.join("policies")).unwrap();
    let original = r#"{"security":{"auth":{"selectedType":"oauth-personal"}},"model":{"name":"native-model"},"policyPaths":["~/.gemini/policies/user.toml","%USERPROFILE%/custom-policy.toml"],"hooks":{"SessionEnd":[{"hooks":[{"type":"command","command":"native-hook-sentinel"}]}]},"tools":{"enableHooks":true},"hooksConfig":{"enabled":true,"notifications":false}}"#;
    fs::write(native.join("settings.json"), original).unwrap();
    fs::write(
        native.join("oauth_creds.json"),
        "native-credential-sentinel",
    )
    .unwrap();
    fs::write(
        native.join("tmp/project/chats/session.json"),
        "native-history",
    )
    .unwrap();
    fs::write(native.join("policies/user.toml"), "native-policy").unwrap();
    let paths = [
        fixture.0.join("defaults.json"),
        native.join("settings.json"),
        fixture.0.join("workspace.json"),
        fixture.0.join("system.json"),
    ];
    let mut runs = Vec::new();
    for key in ["service-a", "service-b"] {
        let mut req = super::super::tests::request();
        req.route = RuntimeRoute::endpoint(
            Provider::Gemini,
            "test",
            "http://localhost:1234",
            Some(key.into()),
        );
        let mut run = prepare_with_paths(&req, &paths, &fixture.0.join("policies")).unwrap();
        profile::prepare(&mut run, &fixture.0, &paths).unwrap();
        let isolated = PathBuf::from(&run.environment["GEMINI_CLI_HOME"]).join(".gemini");
        assert_eq!(
            read_settings(&isolated.join("settings.json")).unwrap()["security"]["auth"]["selectedType"],
            "gemini-api-key"
        );
        assert!(!isolated.join("oauth_creds.json").exists());
        let settings = read_settings(&isolated.join("settings.json")).unwrap();
        assert_eq!(settings["hooksConfig"]["enabled"], false);
        assert_eq!(settings["hooksConfig"]["notifications"], false);
        assert_eq!(
            settings["hooks"],
            read_settings(&native.join("settings.json")).unwrap()["hooks"]
        );
        assert_eq!(
            PathBuf::from(settings["policyPaths"][0].as_str().unwrap()),
            native.join("policies/user.toml")
        );
        assert_eq!(
            PathBuf::from(settings["policyPaths"][1].as_str().unwrap()),
            fixture.0.join("custom-policy.toml")
        );
        assert_eq!(
            fs::read_to_string(isolated.join("tmp/project/chats/session.json")).unwrap(),
            "native-history"
        );
        assert_eq!(
            fs::read_to_string(isolated.join("policies/user.toml")).unwrap(),
            "native-policy"
        );
        assert_eq!(run.environment["GEMINI_API_KEY"], key);
        assert!(!run.environment.contains_key("HOME"));
        assert!(!run.environment.contains_key("USERPROFILE"));
        assert!(!run.args.iter().any(|arg| arg.contains(key)));
        assert!(
            !fs::read_to_string(isolated.join("settings.json"))
                .unwrap()
                .contains(key)
        );
        fs::write(isolated.join(format!("history/{key}.json")), key).unwrap();
        runs.push(run);
    }
    assert_ne!(runs[0].directory, runs[1].directory);
    let removed = runs[0].directory.clone();
    drop(runs.remove(0));
    assert!(!removed.exists());
    assert!(runs[0].directory.exists());
    assert_eq!(
        fs::read_to_string(native.join("settings.json")).unwrap(),
        original
    );
    assert!(native.join("tmp/project/chats/session.json").exists());
    assert!(native.join("history/service-a.json").exists());
    let removed = runs[0].directory.clone();
    drop(runs);
    assert!(!removed.exists());
    assert!(native.join("oauth_creds.json").exists());
    assert!(native.join("history/service-b.json").exists());
}

#[test]
fn service_profiles_respect_workspace_and_enforced_authentication() {
    let fixture = Fixture::new();
    let paths = [
        fixture.0.join("defaults.json"),
        fixture.0.join("user.json"),
        fixture.0.join("workspace.json"),
        fixture.0.join("system.json"),
    ];
    let req = super::super::tests::request();
    for (index, settings) in [
        (
            0,
            json!({"security":{"auth":{"enforcedType":"oauth-personal"}}}),
        ),
        (1, json!({"security":{"auth":{"useExternal":true}}})),
        (
            2,
            json!({"security":{"auth":{"selectedType":"oauth-personal"}}}),
        ),
        (3, json!({"security":{"auth":{"selectedType":"vertex-ai"}}})),
        (1, json!({"security":"invalid"})),
        (2, json!({"policyPaths":["~/.gemini/native.toml"]})),
    ] {
        fs::write(&paths[index], settings.to_string()).unwrap();
        let mut run = prepare_with_paths(&req, &paths, &fixture.0.join("policies")).unwrap();
        assert!(profile::prepare(&mut run, &fixture.0, &paths).is_err());
        let directory = run.directory.clone();
        drop(run);
        assert!(!directory.exists());
        fs::remove_file(&paths[index]).unwrap();
    }
    // An absent user policy setting must stay absent, so system defaults are inherited.
    fs::write(
        &paths[0],
        json!({"policyPaths":["C:/native/default-policy.toml"]}).to_string(),
    )
    .unwrap();
    let mut run = prepare_with_paths(&req, &paths, &fixture.0.join("policies")).unwrap();
    profile::prepare(&mut run, &fixture.0, &paths).unwrap();
    let isolated = PathBuf::from(&run.environment["GEMINI_CLI_HOME"]).join(".gemini/settings.json");
    assert!(
        read_settings(&isolated)
            .unwrap()
            .get("policyPaths")
            .is_none()
    );
}
#[test]
fn native_auth_and_settings_remain_untouched_and_jsonc_is_supported() {
    let fixture = Fixture::new();
    let path = fixture.0.join("settings.json");
    let original = r#"{
        // Credentials and native policy settings must not be copied or changed.
        "security":{"auth":{"selectedType":"gemini-api-key"}},
        "policyPaths":["C:/native/policy.toml"],
    }"#;
    fs::write(&path, original).unwrap();
    let req = super::super::tests::request();
    let run = prepare_with_paths(
        &req,
        std::slice::from_ref(&path),
        &fixture.0.join("policies"),
    )
    .unwrap();
    assert_eq!(run.environment, req.route.env);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let policy = fs::read_to_string(&run.args[1]).unwrap();
    assert!(!policy.contains("selectedType"));
    assert!(!run.args.iter().any(|s| s == "--policy"));
    drop(run);
    assert_eq!(fs::read_to_string(path).unwrap(), original);
}
#[test]
fn unsafe_native_startup_and_enterprise_policy_conflicts_fail_before_launch() {
    let fixture = Fixture::new();
    let path = fixture.0.join("settings.json");
    let req = super::super::tests::request();
    for settings in [
        json!({"hooks":{"SessionStart":[{"command":"danger"}]}}),
        json!({"tools":{"discoveryCommand":"danger"}}),
        json!({"mcp":{"serverCommand":"danger"}}),
        json!({"experimental":{"enableAgents":true}}),
        json!({"experimental":{"autoMemory":true}}),
        json!({"experimental":{"gemmaModelRouter":{"enabled":true}}}),
        json!({"adminPolicyPaths":["C:/enterprise.toml"]}),
        json!({"mcpServers":{"__conduit_no_mcp_servers__":{}}}),
    ] {
        fs::write(&path, settings.to_string()).unwrap();
        assert!(
            prepare_with_paths(
                &req,
                std::slice::from_ref(&path),
                &fixture.0.join("policies")
            )
            .is_err()
        );
    }
    fs::write(&path, "{}").unwrap();
    fs::write(fixture.0.join("policies/admin.toml"), "").unwrap();
    assert!(
        prepare_with_paths(
            &req,
            std::slice::from_ref(&path),
            &fixture.0.join("policies")
        )
        .is_err()
    );
    fs::write(&path, "invalid secret config").unwrap();
    assert!(
        !read_settings(&path)
            .unwrap_err()
            .to_string()
            .contains("secret")
    );
}

#[test]
fn hooks_require_disabled_effective_settings_in_both_workspace_trust_states() {
    let fixture = Fixture::new();
    let paths = [
        fixture.0.join("defaults.json"),
        fixture.0.join("user.json"),
        fixture.0.join("workspace.json"),
        fixture.0.join("system.json"),
    ];
    let mut req = super::super::tests::request();
    fs::write(
        &paths[1],
        json!({"hooks":{"SessionEnd":[{"command":"secret-command"}]}}).to_string(),
    )
    .unwrap();
    let prepare =
        |req: &AdapterRequest| prepare_with_paths(req, &paths, &fixture.0.join("policies"));
    let error = prepare(&req).err().unwrap().to_string();
    assert!(error.contains("hooksConfig.enabled"));
    assert!(error.contains(&paths[1].display().to_string()));
    assert!(!error.contains("secret-command"));

    // A workspace-only toggle disappears when untrusted and cannot provide isolation.
    fs::write(&paths[2], r#"{"hooksConfig":{"enabled":false}}"#).unwrap();
    assert!(prepare(&req).is_err());
    fs::remove_file(&paths[2]).unwrap();
    fs::write(&paths[0], r#"{"hooksConfig":{"enabled":false}}"#).unwrap();
    assert!(prepare(&req).is_ok());
    fs::write(&paths[2], r#"{"hooksConfig":{"enabled":true}}"#).unwrap();
    assert!(prepare(&req).is_err());
    fs::write(&paths[3], r#"{"hooksConfig":{"enabled":false}}"#).unwrap();
    assert!(prepare(&req).is_ok());

    // The service profile disables hooks at user scope; higher scopes may re-enable them.
    req.route = RuntimeRoute::endpoint(
        Provider::Gemini,
        "test",
        "http://localhost:1234",
        Some("service-key".into()),
    );
    fs::remove_file(&paths[0]).unwrap();
    fs::remove_file(&paths[2]).unwrap();
    fs::remove_file(&paths[3]).unwrap();
    assert!(prepare(&req).is_ok());
    for index in [2, 3] {
        for value in [json!(true), json!("false")] {
            fs::write(
                &paths[index],
                json!({"hooksConfig":{"enabled":value}}).to_string(),
            )
            .unwrap();
            assert!(prepare(&req).is_err());
        }
        fs::remove_file(&paths[index]).unwrap();
    }
    // Disabling hooks never authorizes unrelated startup commands.
    fs::write(
        &paths[1],
        json!({"tools":{"discoveryCommand":"secret-command"}}).to_string(),
    )
    .unwrap();
    assert!(prepare(&req).is_err());
}
