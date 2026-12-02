use super::*;

#[test]
fn discovers_supported_languages_and_nested_projects_without_launching() {
    let root = std::env::temp_dir().join(format!("conduit-run-fixtures-{}", std::process::id()));
    let write = |file: &str, contents: &str| {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, contents).unwrap();
    };
    write(
        "package.json",
        r#"{"packageManager":"pnpm@9.0.0","workspaces":["packages/*"],"scripts":{"build":"exit 1","dev":"exit 1"}}"#,
    );
    write(
        "packages/ui/package.json",
        r#"{"scripts":{"start":"exit 1"}}"#,
    );
    write(
        "pom.xml",
        "<project><build><plugins><plugin><artifactId>spring-boot-maven-plugin</artifactId></plugin></plugins></build></project>",
    );
    write("build.gradle", "plugins { id 'org.springframework.boot' }");
    write("target/server.jar", "");
    write("src/main/resources/application-dev.yml", "");
    write(
        "pyproject.toml",
        "[project.scripts]\nrun='package.main:main'",
    );
    write("manage.py", "raise RuntimeError()");
    write("main.py", "raise RuntimeError()");
    write(".venv/Scripts/python.exe", "");
    write(
        "packages/ui/too/deep/package.json",
        r#"{"scripts":{"ignored":"exit 1"}}"#,
    );
    let result = scan(&root);
    assert!(!result.partial);
    assert_eq!(result.candidates.len(), 9);
    assert_eq!(result.candidates[0].config.name, "pnpm run dev");
    assert!(result.candidates.iter().any(|c| c.profiles == ["dev"]));
    assert!(
        result
            .candidates
            .iter()
            .any(|c| c.guessed && c.config.name.ends_with("main.py"))
    );
    assert!(
        result
            .candidates
            .iter()
            .any(|c| c.config.cwd.contains("packages"))
    );
    for item in [
        "packages/ui/too/deep/package.json",
        "packages/ui/package.json",
        "package.json",
        "pom.xml",
        "build.gradle",
        "target/server.jar",
        "src/main/resources/application-dev.yml",
        "pyproject.toml",
        "manage.py",
        "main.py",
        ".venv/Scripts/python.exe",
    ] {
        fs::remove_file(root.join(item)).unwrap();
    }
    for dir in [
        "packages/ui/too/deep",
        "packages/ui/too",
        "packages/ui",
        "packages",
        "target",
        "src/main/resources",
        "src/main",
        "src",
        ".venv/Scripts",
        ".venv",
        "",
    ] {
        fs::remove_dir(root.join(dir)).unwrap();
    }
}

const BOOT_POM: &str = r#"
<project>
  <artifactId>boot-web</artifactId>
  <build><plugins><plugin><artifactId>spring-boot-maven-plugin</artifactId></plugin></plugins></build>
</project>
"#;

struct Fixture(PathBuf);

impl Fixture {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("conduit-idea-{}-{name}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.0.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn discovers_standalone_jars_with_profiles_after_source_detection() {
    let fixture = Fixture::new("standalone-jars");
    fixture.write("target/server.jar", "");
    fixture.write("target/server-sources.jar", "");
    fixture.write("target/server-javadoc.jar", "");
    fixture.write("build/libs/worker.jar", "");
    fixture.write("build/libs/worker-plain.jar", "");
    fixture.write("src/main/resources/application-dev.yml", "");
    let result = scan(&fixture.0);
    assert!(!result.partial);
    let names = result
        .candidates
        .iter()
        .map(|candidate| {
            assert!(matches!(
                &candidate.config.template,
                Template::JavaJar { .. }
            ));
            assert_eq!(candidate.profiles, ["dev"]);
            candidate.config.name.as_str()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        ["Java · target/server.jar", "Java · build/libs/worker.jar"]
    );
}

#[test]
fn imports_shared_and_local_idea_spring_boot_configs_for_maven_module() {
    let fixture = Fixture::new("maven");
    fixture.write(
        "pom.xml",
        "<project><modules><module>services/api</module></modules></project>",
    );
    fixture.write("mvnw.cmd", "@exit /b 99");
    fixture.write("services/api/pom.xml", BOOT_POM);
    fixture.write("services/api/src/main/resources/application-local.yml", "");
    fixture.write("config/example.txt", "");
    fixture.write(".idea/runConfigurations/Dev.xml", r#"
<component name="ProjectRunConfigurationManager">
  <configuration default="false" name="Boot Dev" type="SpringBootApplicationConfigurationType">
    <module name="boot-web" />
    <option name="SPRING_BOOT_MAIN_CLASS" value="com.example.Boot" />
    <option name="ACTIVE_PROFILES" value="local, integration" />
    <option name="VM_PARAMETERS" value="-Xmx512m -Dpath=&quot;C:\my files&quot;" />
    <option name="PROGRAM_PARAMETERS" value="--server.port=8081 --message=&quot;hello world&quot;" />
    <option name="WORKING_DIRECTORY" value="$PROJECT_DIR$/config" />
    <envs><env name="FEATURE_MODE" value="enabled" /></envs>
    <method v="2"><option name="Make" enabled="true" /></method>
  </configuration>
</component>"#);
    fixture.write(".idea/workspace.xml", r#"
<project version="4">
  <component name="RunManager">
    <configuration name="Boot Dev" type="SpringBootApplicationConfigurationType"><module name="boot-web" /></configuration>
    <configuration name="Boot Local" type="SpringBootApplicationConfigurationType">
      <module name="boot-web" /><option name="WORKING_DIRECTORY" value="$MODULE_DIR$" />
    </configuration>
    <configuration default="true" name="Template" type="SpringBootApplicationConfigurationType"><module name="boot-web" /></configuration>
    <configuration name="Unrelated Application" type="Application"><module name="boot-web" /></configuration>
  </component>
</project>"#);
    let result = scan(&fixture.0);
    assert!(!result.partial);
    assert_eq!(result.candidates.len(), 3);
    let dev = result
        .candidates
        .iter()
        .find(|item| item.config.name == "Boot Dev")
        .unwrap();
    assert_eq!(dev.reason, "IDEA · .idea/runConfigurations/Dev.xml");
    assert!(!dev.guessed);
    assert_eq!(dev.profiles, ["local"]);
    let config = &dev.config;
    assert_eq!(Path::new(&config.cwd), Path::new("services/api"));
    assert_eq!(config.env, [("FEATURE_MODE".into(), "enabled".into())]);
    let command = config.command().unwrap();
    assert!(command.exe.ends_with("mvnw.cmd"));
    assert!(command.cwd.ends_with("services/api"));
    assert_eq!(
        command.args[..5],
        [
            "spring-boot:run",
            "-Dspring-boot.run.main-class=com.example.Boot",
            r"-Dspring-boot.run.jvmArguments=-Xmx512m '-Dpath=C:\my files'",
            "-Dspring-boot.run.profiles=local,integration",
            "-Dspring-boot.run.arguments=--server.port=8081 '--message=hello world'",
        ]
    );
    let working_dir = command.args[5]
        .strip_prefix("-Dspring-boot.run.workingDirectory=")
        .expect("missing Spring Boot working directory argument");
    // Windows temp_dir() may use an 8.3 alias while command() resolves the long path.
    assert_eq!(
        Path::new(working_dir).canonicalize().unwrap(),
        fixture.0.join("config").canonicalize().unwrap()
    );
    let local = result
        .candidates
        .iter()
        .find(|item| item.config.name == "Boot Local")
        .unwrap();
    assert_eq!(local.reason, "IDEA · .idea/workspace.xml");
    let Template::Maven {
        app_cwd: Some(path),
        ..
    } = &local.config.template
    else {
        panic!("missing module working directory")
    };
    assert_eq!(Path::new(path), Path::new("services/api"));
}

#[test]
fn idea_finds_gradle_module_and_rejects_invalid_or_unresolved_configs() {
    let fixture = Fixture::new("gradle");
    fixture.write("settings.gradle.kts", "include(\":api\", \":worker\")");
    fixture.write("gradlew.bat", "@exit /b 99");
    for name in ["api", "worker"] {
        fixture.write(
            &format!("{name}/build.gradle.kts"),
            "plugins { id(\"org.springframework.boot\") }",
        );
    }
    fixture.write("api/src/main/kotlin/com/example/Boot.kt", "");
    fixture.write(".idea/runConfigurations/Broken.xml", "<component>");
    fixture.write(".idea/workspace.xml", r#"
<project><component name="RunManager">
  <configuration name="API" type="SpringBootApplicationConfigurationType">
    <module name="idea-alias.main" /><option name="SPRING_BOOT_MAIN_CLASS" value="com.example.BootKt" />
    <option name="ACTIVE_PROFILES" value="dev" /><option name="PROGRAM_PARAMETERS" value="--message=&quot;hello world&quot;" />
  </configuration>
  <configuration name="Worker" type="SpringBootApplicationConfigurationType"><module name="root.worker.main" /></configuration>
  <configuration name="Ambiguous" type="SpringBootApplicationConfigurationType" />
  <configuration name="Unknown module" type="SpringBootApplicationConfigurationType"><module name="unknown" /></configuration>
  <configuration name="Outside" type="SpringBootApplicationConfigurationType">
    <module name="root.worker.main" /><option name="WORKING_DIRECTORY" value="$PROJECT_DIR$/.." />
  </configuration>
  <configuration name="Unknown macro" type="SpringBootApplicationConfigurationType">
    <module name="root.worker.main" /><option name="WORKING_DIRECTORY" value="$CUSTOM_DIR$" />
  </configuration>
  <configuration name="Invalid argument" type="SpringBootApplicationConfigurationType">
    <module name="root.worker.main" /><option name="PROGRAM_PARAMETERS" value="&quot;unterminated" />
  </configuration>
</component></project>"#);
    let result = scan(&fixture.0);
    assert!(!result.partial);
    assert_eq!(result.candidates.len(), 4);
    let api = result
        .candidates
        .iter()
        .find(|item| item.config.name == "API")
        .unwrap();
    assert!(api.guessed); // Gradle uses the build's configured main class.
    assert_eq!(api.config.cwd, "api");
    let command = api.config.command().unwrap();
    assert!(command.exe.ends_with("gradlew.bat"));
    assert_eq!(
        command.args,
        [
            "bootRun",
            "--args=--spring.profiles.active=dev '--message=hello world'"
        ]
    );
    let worker = result
        .candidates
        .iter()
        .find(|item| item.config.name == "Worker")
        .unwrap();
    assert!(!worker.guessed);
    assert_eq!(worker.config.cwd, "worker");
}

#[test]
fn old_maven_and_gradle_configs_deserialize_with_empty_application_arguments() {
    for (json, kind) in [
        (
            r#"{"kind":"maven","goals":["spring-boot:run"],"jvm_args":[],"profiles":[]}"#,
            "maven",
        ),
        (
            r#"{"kind":"gradle","task":"bootRun","jvm_args":[],"profiles":[]}"#,
            "gradle",
        ),
    ] {
        let template: Template = serde_json::from_str(json).unwrap();
        let saved = serde_json::to_value(template).unwrap();
        assert_eq!(saved["kind"], kind);
        assert!(saved.get("app_args").is_none());
        assert!(saved.get("app_cwd").is_none());
    }
}

#[test]
fn idea_spring_boot_config_can_hint_at_a_convention_based_build() {
    let fixture = Fixture::new("convention");
    fixture.write(
        "build.gradle.kts",
        "plugins { id(\"com.example.java-service\") }",
    );
    fixture.write(
        ".idea/runConfigurations/Boot.xml",
        r#"
<component name="ProjectRunConfigurationManager">
  <configuration name="Boot" type="SpringBootApplicationConfigurationType" />
</component>"#,
    );
    let result = scan(&fixture.0);
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.candidates[0].config.name, "Boot");
    assert!(result.candidates[0].guessed);
    assert!(matches!(
        result.candidates[0].config.template,
        Template::Gradle { .. }
    ));
}
