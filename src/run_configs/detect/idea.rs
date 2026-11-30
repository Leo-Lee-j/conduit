//! Translate IntelliJ Spring Boot configurations to the corresponding build runner.
use super::{
    java::{Build, BuildTool},
    *,
};
use crate::run_configs::SPRING_READY;
use roxmltree::{Document, Node};

pub(super) fn detect(
    view: &mut WorkspaceView,
    workspace: &Path,
    builds: &[Build],
    results: &mut Results,
) {
    if builds.is_empty() {
        return;
    }
    let mut projects = HashSet::new();
    for project in
        std::iter::once(Path::new("")).chain(builds.iter().map(|build| build.dir.as_path()))
    {
        if !projects.insert(project) || !view.access() {
            continue;
        }
        let shared = project.join(".idea/runConfigurations");
        for name in view
            .entries(&shared, false)
            .into_iter()
            .filter(|name| name.ends_with(".xml"))
        {
            scan_file(
                view,
                workspace,
                project,
                builds,
                results,
                &shared.join(name),
                "ProjectRunConfigurationManager",
            );
        }
        scan_file(
            view,
            workspace,
            project,
            builds,
            results,
            &project.join(".idea/workspace.xml"),
            "RunManager",
        );
    }
}

fn scan_file(
    view: &mut WorkspaceView,
    workspace: &Path,
    project: &Path,
    builds: &[Build],
    results: &mut Results,
    file: &Path,
    component: &str,
) {
    let Some(xml) = view.text(file) else { return };
    let Ok(doc) = Document::parse(&xml) else {
        return;
    };
    let root = doc.root_element();
    let components = if root.has_tag_name("component") {
        vec![root]
    } else {
        root.children()
            .filter(|node| node.has_tag_name("component"))
            .collect()
    };
    for configuration in components
        .into_iter()
        .filter(|node| node.attribute("name") == Some(component))
        .flat_map(|node| node.children())
        .filter(|node| {
            node.has_tag_name("configuration")
                && node.attribute("type") == Some("SpringBootApplicationConfigurationType")
                && node.attribute("default") != Some("true")
        })
    {
        if !view.access() {
            break;
        }
        if let Some(candidate) = candidate(view, workspace, project, builds, file, configuration) {
            results.add(candidate);
        }
    }
}

fn candidate(
    view: &mut WorkspaceView,
    workspace: &Path,
    project: &Path,
    builds: &[Build],
    file: &Path,
    node: Node<'_, '_>,
) -> Option<Candidate> {
    let name = node.attribute("name")?.trim();
    let option = |name| {
        node.children()
            .find(|item| item.has_tag_name("option") && item.attribute("name") == Some(name))?
            .attribute("value")
            .map(str::trim)
            .filter(|value| !value.is_empty())
    };
    let main = option("SPRING_BOOT_MAIN_CLASS");
    if main.is_some_and(|value| !valid_main(value)) {
        return None;
    }
    let module = node
        .children()
        .find(|item| item.has_tag_name("module"))
        .and_then(|item| item.attribute("name"));
    let build = find_build(view, project, builds, main, module)?;
    let mut reason = format!("IDEA · {}", file.to_string_lossy().replace('\\', "/"));
    let working_dir = match option("WORKING_DIRECTORY") {
        Some(value) => Some(working_dir(view, project, &build.dir, value)?),
        None => None,
    };
    let jvm_args = parse_parameters(option("VM_PARAMETERS").unwrap_or_default())?;
    let app_args = parse_parameters(option("PROGRAM_PARAMETERS").unwrap_or_default())?;
    let profiles = option("ACTIVE_PROFILES")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect();
    let env = node
        .children()
        .filter(|item| item.has_tag_name("envs"))
        .flat_map(|item| item.children())
        .filter(|item| item.has_tag_name("env"))
        .map(|item| {
            let value = item.attribute("value")?;
            (!value.chars().any(char::is_control))
                .then_some((item.attribute("name")?.to_owned(), value.to_owned()))
        })
        .collect::<Option<Vec<_>>>()?;
    if !build.boot_plugin {
        reason.push_str(" · ");
        reason.push_str(&conduit::i18n::text("run_configs.idea_unverified_build"));
    }
    let (template, guessed) = match build.tool {
        BuildTool::Maven => {
            let mut goals = vec!["spring-boot:run".into()];
            if let Some(class) = main {
                goals.push(format!("-Dspring-boot.run.main-class={class}"));
            }
            (
                Template::Maven {
                    goals,
                    jvm_args,
                    profiles,
                    app_args,
                    app_cwd: working_dir,
                },
                false,
            )
        }
        BuildTool::Gradle => {
            let guessed = main.is_some()
                || working_dir.is_some_and(|path| {
                    Path::new(&path) != build.dir
                        && !(path == "." && build.dir.as_os_str().is_empty())
                });
            if guessed {
                reason.push_str(" · ");
                reason.push_str(&conduit::i18n::text("run_configs.idea_gradle"));
            }
            (
                Template::Gradle {
                    task: "bootRun".into(),
                    jvm_args,
                    profiles,
                    app_args,
                },
                guessed,
            )
        }
    };
    Some(Candidate {
        config: RunConfig {
            id: 0,
            workspace: workspace.to_owned(),
            name: name.to_owned(),
            cwd: build.dir.to_string_lossy().into_owned(),
            env,
            ready: Some(SPRING_READY.into()),
            template,
        },
        guessed: guessed || !build.boot_plugin,
        reason,
        profiles: build.profiles.clone(),
    })
}

fn find_build<'a>(
    view: &mut WorkspaceView,
    project: &Path,
    builds: &'a [Build],
    main: Option<&str>,
    module: Option<&str>,
) -> Option<&'a Build> {
    let matching = || builds.iter().filter(|build| build.dir.starts_with(project));
    let unique = |mut matches: std::vec::IntoIter<&'a Build>| {
        let candidate = matches.next()?;
        matches.next().is_none().then_some(candidate)
    };
    let module_matches = if let Some(module) = module {
        let module = module.strip_suffix(".main").unwrap_or(module);
        matching()
            .filter(|build| {
                let dir_name = build
                    .dir
                    .file_name()
                    .or_else(|| view.root.file_name())
                    .and_then(|name| name.to_str());
                build
                    .name
                    .as_deref()
                    .into_iter()
                    .chain(dir_name)
                    .any(|name| {
                        module.eq_ignore_ascii_case(name)
                            || module
                                .rsplit_once('.')
                                .is_some_and(|(_, tail)| tail.eq_ignore_ascii_case(name))
                    })
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    if let [build] = module_matches.as_slice() {
        return Some(build);
    }
    if let Some(main) = main {
        let source = main.split('$').next()?.replace('.', "/");
        let kotlin = source.strip_suffix("Kt").unwrap_or(&source);
        let sources = [
            format!("src/main/java/{source}.java"),
            format!("src/main/kotlin/{kotlin}.kt"),
        ];
        let scoped = if module_matches.is_empty() {
            matching().collect()
        } else {
            module_matches
        };
        let source_matches = scoped
            .into_iter()
            .filter(|build| {
                sources
                    .iter()
                    .any(|source| view.file(&build.dir.join(source)))
            })
            .collect::<Vec<_>>();
        if !source_matches.is_empty() || module.is_some() {
            return unique(source_matches.into_iter());
        }
    }
    if module.is_none() {
        return unique(matching().collect::<Vec<_>>().into_iter());
    }
    None
}

fn valid_main(value: &str) -> bool {
    value.len() <= 512
        && value.split('.').all(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | '$'))
                && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
        })
}

fn working_dir(
    view: &mut WorkspaceView,
    project: &Path,
    module: &Path,
    value: &str,
) -> Option<String> {
    let (base, suffix) = [("$PROJECT_DIR$", project), ("$MODULE_DIR$", module)]
        .into_iter()
        .find_map(|(prefix, base)| {
            let suffix = value.strip_prefix(prefix)?;
            if suffix.is_empty() || suffix.starts_with(['/', '\\']) {
                Some((base, suffix.trim_start_matches(['/', '\\'])))
            } else {
                None
            }
        })
        .unwrap_or((project, value));
    if suffix.contains('$') {
        return None;
    }
    let path = view.inside(&base.join(suffix))?;
    if !path.is_dir() {
        return None;
    }
    let relative = path.strip_prefix(&view.root).ok()?.to_str()?;
    Some(if relative.is_empty() {
        ".".into()
    } else {
        relative.into()
    })
}

fn parse_parameters(value: &str) -> Option<Vec<String>> {
    // IDEA uses double quotes for grouping and keeps ordinary Windows path separators.
    let mut args = Vec::new();
    let mut arg = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if chars.peek() == Some(&'"') => {
                arg.push(chars.next()?);
                started = true;
            }
            ch if ch.is_whitespace() && !quoted => {
                if started {
                    args.push(std::mem::take(&mut arg));
                    started = false;
                }
            }
            ch => {
                arg.push(ch);
                started = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if started {
        args.push(arg);
    }
    Some(args)
}
