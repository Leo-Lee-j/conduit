use super::*;
use crate::run_configs::SPRING_READY;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum BuildTool {
    Maven,
    Gradle,
}

pub(super) struct Build {
    pub dir: PathBuf,
    pub name: Option<String>,
    pub tool: BuildTool,
    pub boot_plugin: bool,
    pub profiles: Vec<String>,
}

pub(super) struct Java;
impl Detector for Java {
    fn detect(&self, view: &mut WorkspaceView, project: &Path, found: &mut Project<'_>) {
        let pom = view.text(&project.join("pom.xml"));
        let maven = pom
            .as_deref()
            .and_then(|pom| roxmltree::Document::parse(pom).ok());
        let maven_boot = maven.as_ref().is_some_and(|pom| {
            found.children.extend(
                pom.root_element()
                    .children()
                    .filter(|node| node.has_tag_name("modules"))
                    .flat_map(|node| node.children())
                    .filter(|node| node.has_tag_name("module"))
                    .filter_map(|node| node.text().map(str::trim))
                    .take(MAX_PROJECTS)
                    .map(str::to_owned),
            );
            pom.descendants().any(|node| {
                node.has_tag_name("artifactId")
                    && node
                        .parent()
                        .is_some_and(|parent| parent.has_tag_name("plugin"))
                    && node
                        .text()
                        .is_some_and(|text| text.trim() == "spring-boot-maven-plugin")
            })
        });
        let mut gradle = false;
        let gradle_boot = ["build.gradle.kts", "build.gradle"]
            .into_iter()
            .find(|name| {
                view.text(&project.join(name)).is_some_and(|text| {
                    gradle = true;
                    text.contains("org.springframework.boot")
                })
            });
        for settings in ["settings.gradle.kts", "settings.gradle"] {
            if let Some(text) = view.text(&project.join(settings)) {
                for line in text.lines().map(str::trim_start) {
                    let Some(specs) = line
                        .strip_prefix("include")
                        .filter(|tail| tail.starts_with([' ', '\t', '(']))
                    else {
                        continue;
                    };
                    found.children.extend(
                        specs
                            .split(['\'', '"'])
                            .skip(1)
                            .step_by(2)
                            .filter(|name| !name.is_empty())
                            .take(MAX_PROJECTS)
                            .map(|name| name.trim_start_matches(':').replace(':', "/")),
                    );
                    if found.children.len() >= MAX_PROJECTS {
                        break;
                    }
                }
            }
        }
        let profiles = view
            .entries(&project.join("src/main/resources"), false)
            .into_iter()
            .filter_map(|name| {
                let (profile, ext) = name.strip_prefix("application-")?.rsplit_once('.')?;
                (matches!(ext, "yml" | "yaml" | "properties") && !profile.is_empty())
                    .then(|| profile.to_owned())
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        if let Some(pom) = &maven {
            let root = pom.root_element();
            let element = |name| {
                root.children()
                    .find(|node| node.has_tag_name(name))?
                    .text()
                    .map(str::trim)
            };
            if root.has_tag_name("project") && element("packaging") != Some("pom") {
                found.java.push(Build {
                    dir: project.to_owned(),
                    name: element("artifactId").map(str::to_owned),
                    tool: BuildTool::Maven,
                    boot_plugin: maven_boot,
                    profiles: profiles.clone(),
                });
            }
        }
        if maven_boot {
            found.add(
                "Maven · spring-boot:run".into(),
                Template::Maven {
                    goals: vec!["spring-boot:run".into()],
                    jvm_args: Vec::new(),
                    profiles: Vec::new(),
                    app_args: Vec::new(),
                    app_cwd: None,
                },
                false,
                "pom.xml · spring-boot-maven-plugin".into(),
                Some(SPRING_READY),
                profiles.clone(),
            );
        }
        if gradle {
            found.java.push(Build {
                dir: project.to_owned(),
                name: None,
                tool: BuildTool::Gradle,
                boot_plugin: gradle_boot.is_some(),
                profiles: profiles.clone(),
            });
        }
        if let Some(name) = gradle_boot {
            found.add(
                "Gradle · bootRun".into(),
                Template::Gradle {
                    task: "bootRun".into(),
                    jvm_args: Vec::new(),
                    profiles: Vec::new(),
                    app_args: Vec::new(),
                },
                false,
                format!("{name} · org.springframework.boot"),
                Some(SPRING_READY),
                profiles.clone(),
            );
        }
        found.jar_profiles = profiles;
    }
}

pub(super) fn detect_jars(
    view: &mut WorkspaceView,
    project: &Path,
    found: &mut Project<'_>,
    profiles: &[String],
) {
    for dir in ["target", "build/libs"] {
        for name in view
            .entries(&project.join(dir), false)
            .into_iter()
            .filter(|name| {
                name.ends_with(".jar")
                    && !["-sources.jar", "-javadoc.jar", "-plain.jar"]
                        .iter()
                        .any(|suffix| name.ends_with(suffix))
            })
        {
            let jar = format!("{dir}/{name}");
            found.add(
                format!("Java · {jar}"),
                Template::JavaJar {
                    jar: jar.clone(),
                    jvm_args: Vec::new(),
                    profiles: Vec::new(),
                    app_args: Vec::new(),
                },
                false,
                jar,
                Some(SPRING_READY),
                profiles.to_vec(),
            );
        }
    }
}
