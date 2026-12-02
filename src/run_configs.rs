//! Workspace-owned launch templates. Validation and command assembly do not depend on GPUI.
pub(crate) mod cargo;
pub(crate) mod detect;
pub(crate) mod ready;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct RunConfig {
    pub id: u64,
    pub workspace: PathBuf,
    pub name: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub env: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<String>,
    pub template: Template,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum Key {
    Saved(u64),
    Detected { cwd: String, name: String },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Template {
    Cargo(cargo::CargoConfig),
    Command {
        program: String,
        args: Vec<String>,
    },
    Maven {
        goals: Vec<String>,
        jvm_args: Vec<String>,
        profiles: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        app_args: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        app_cwd: Option<String>,
    },
    Gradle {
        task: String,
        jvm_args: Vec<String>,
        profiles: Vec<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        app_args: Vec<String>,
    },
    JavaJar {
        jar: String,
        jvm_args: Vec<String>,
        profiles: Vec<String>,
        app_args: Vec<String>,
    },
    NodeScript {
        manager: NodeManager,
        script: String,
        args: Vec<String>,
    },
    Python {
        interpreter: Option<String>,
        target: PyTarget,
        args: Vec<String>,
    },
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum NodeManager {
    #[default]
    Npm,
    Pnpm,
    Yarn,
    Bun,
}

impl NodeManager {
    pub const ALL: [Self; 4] = [Self::Npm, Self::Pnpm, Self::Yarn, Self::Bun];

    pub fn program(self) -> &'static str {
        match self {
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Bun => "bun",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(crate) enum PyTarget {
    Script(String),
    Module(String),
    EntryPoint(String),
}

pub(crate) const VENV_PYTHON: &str = ".venv/Scripts/python.exe";
pub(crate) const SPRING_READY: &str = r"Tomcat started on port\(?s?\)?:?\s*(\d+)";
pub(crate) const NODE_READY: &str = r"Local:\s+(https?://\S+)";
pub(crate) const PYTHON_READY: &str =
    r"(?:Uvicorn running on|Starting development server at)\s+(https?://\S+)";

fn invalid() -> anyhow::Error {
    anyhow::anyhow!(conduit::i18n::text("run_configs.invalid"))
}

fn relative(value: &str) -> Result<&Path> {
    let path = Path::new(value);
    ensure!(
        path.components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
        conduit::i18n::text("run_configs.outside_workspace")
    );
    Ok(path)
}

pub(crate) fn ready_regex(pattern: &str) -> Result<regex::Regex> {
    ensure!(
        pattern.len() <= 512,
        conduit::i18n::text("run_configs.invalid_ready")
    );
    regex::RegexBuilder::new(pattern)
        .size_limit(64 * 1024)
        .dfa_size_limit(64 * 1024)
        .build()
        .map_err(|_| anyhow::anyhow!(conduit::i18n::text("run_configs.invalid_ready")))
}

impl RunConfig {
    pub fn key(&self) -> Key {
        if self.id == 0 {
            Key::Detected {
                cwd: self.cwd.clone(),
                name: self.name.clone(),
            }
        } else {
            Key::Saved(self.id)
        }
    }

    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.name.len() > 256
            || self.name.chars().any(char::is_control)
            || !self.workspace.is_absolute()
            || self.cwd.len() > 2048
            || self.cwd.contains('\0')
            || self.env.len() > 128
            || self.env.iter().any(|(key, value)| {
                key.is_empty()
                    || key.len() > 256
                    || key.contains('=')
                    || key.chars().any(char::is_control)
                    || value.len() > 8192
                    || value.contains('\0')
            })
        {
            return Err(invalid());
        }
        relative(&self.cwd)?;
        if let Some(pattern) = &self.ready {
            ready_regex(pattern)?;
        }
        self.template.validate()
    }

    pub fn preview(&self) -> Result<String> {
        self.template.validate()?;
        relative(&self.cwd)?;
        let cwd = self.workspace.join(&self.cwd);
        let (_, program, args) = self.template.invocation(&cwd, &self.workspace)?;
        Ok(std::iter::once(program.as_str())
            .chain(args.iter().map(String::as_str))
            .map(|value| {
                if value.is_empty() || value.contains([' ', '\t', '"']) {
                    crate::child::quote_arg(value)
                } else {
                    value.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" "))
    }

    pub fn command(&self) -> Result<crate::terminal::Command> {
        self.validate()?;
        let root = self.workspace.canonicalize()?;
        let cwd = root.join(relative(&self.cwd)?).canonicalize()?;
        ensure!(
            cwd.starts_with(&root) && cwd.is_dir(),
            conduit::i18n::text("run_configs.outside_workspace")
        );
        if let Template::Cargo(config) = &self.template {
            config.check_manifest(&root)?;
        }
        if let Template::Maven {
            app_cwd: Some(path),
            ..
        } = &self.template
        {
            let path = root.join(relative(path)?).canonicalize()?;
            ensure!(
                path.starts_with(&root) && path.is_dir(),
                conduit::i18n::text("run_configs.outside_workspace")
            );
        }
        let (venv, program, args) = self.template.invocation(&cwd, &root)?;
        let mut env = self.env.clone();
        if venv {
            env.push((
                "VIRTUAL_ENV".into(),
                crate::child::normalized_dir(&cwd.join(".venv"))
                    .to_string_lossy()
                    .into(),
            ));
        }
        if let Template::Gradle { jvm_args, .. } = &self.template
            && !jvm_args.is_empty()
        {
            let runtime_options = jvm_words(jvm_args);
            let existing = override_value(&env, "JAVA_TOOL_OPTIONS")
                .map(str::to_owned)
                .or_else(|| std::env::var("JAVA_TOOL_OPTIONS").ok())
                .unwrap_or_default();
            env.push((
                "JAVA_TOOL_OPTIONS".into(),
                format!("{existing} {runtime_options}").trim().to_owned(),
            ));
        }
        let exe = resolve_program(&program, &cwd, &root, &env)?;
        if matches!(&self.template, Template::Python { .. }) {
            ensure!(
                exe.extension()
                    .and_then(OsStr::to_str)
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")),
                conduit::i18n::text("run_configs.python_native")
            );
        }
        match &self.template {
            Template::JavaJar { jar, .. }
            | Template::Python {
                target: PyTarget::Script(jar),
                ..
            } => {
                let path = cwd.join(relative(jar)?).canonicalize()?;
                ensure!(
                    path.starts_with(&root) && path.is_file(),
                    conduit::i18n::text("run_configs.outside_workspace")
                );
            }
            _ => {}
        }
        Ok(crate::terminal::Command {
            exe,
            args,
            cwd,
            env,
        })
    }
}

fn override_value<'a>(env: &'a [(String, String)], key: &str) -> Option<&'a str> {
    env.iter()
        .rev()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value.as_str())
}

fn resolve_program(
    program: &str,
    cwd: &Path,
    root: &Path,
    env: &[(String, String)],
) -> Result<PathBuf> {
    let path = Path::new(program);
    let supported = |path: &Path| {
        path.extension().and_then(OsStr::to_str).is_some_and(|ext| {
            ["exe", "com", "cmd", "bat"]
                .iter()
                .any(|valid| ext.eq_ignore_ascii_case(valid))
        }) && path.is_file()
    };
    if path.is_absolute() {
        if supported(path) {
            return Ok(path.to_owned());
        }
    } else if path.components().count() != 1 || program.contains(['/', '\\', ':']) {
        let path = cwd.join(relative(program)?).canonicalize()?;
        ensure!(
            path.starts_with(root),
            conduit::i18n::text("run_configs.outside_workspace")
        );
        if supported(&path) {
            return Ok(path);
        }
    } else if let Some(search) = override_value(env, "PATH")
        .map(OsString::from)
        .or_else(|| std::env::var_os("PATH"))
    {
        for dir in std::env::split_paths(&search).filter(|dir| dir.is_absolute()) {
            if path.extension().is_some() {
                let candidate = dir.join(path);
                if supported(&candidate) {
                    return Ok(candidate);
                }
            } else {
                for ext in ["exe", "com", "cmd", "bat"] {
                    let file = dir.join(format!("{program}.{ext}"));
                    if supported(&file) {
                        return Ok(file);
                    }
                }
            }
        }
    }
    bail!(conduit::i18n::format(
        "run_configs.program_missing",
        &[("program", program.to_owned())]
    ));
}

fn word(value: &str) -> bool {
    !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control)
}
fn dotted(value: &str) -> bool {
    value.split('.').all(|part| {
        let mut chars = part.chars();
        chars
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
            && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
    })
}
fn profile_arg(profiles: &[String]) -> Option<String> {
    (!profiles.is_empty()).then(|| format!("--spring.profiles.active={}", profiles.join(",")))
}
fn jvm_words(args: &[String]) -> String {
    args.iter()
        .map(|word| {
            if word.contains(' ') {
                crate::child::quote_arg(word)
            } else {
                word.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// Maven and Gradle split these values a second time. Single quotes group
// whitespace without adding nested double quotes to a Windows batch invocation.
fn build_arg_line(args: &[String]) -> Result<String> {
    args.iter()
        .map(|arg| {
            ensure!(build_arg_supported(arg), invalid());
            Ok(if arg.is_empty() || arg.chars().any(char::is_whitespace) {
                format!("'{arg}'")
            } else {
                arg.clone()
            })
        })
        .collect::<Result<Vec<_>>>()
        .map(|args| args.join(" "))
}

fn build_arg_supported(arg: &str) -> bool {
    !arg.contains(['\'', '"']) && !arg.chars().any(char::is_control)
}

impl Template {
    fn validate(&self) -> Result<()> {
        let (target, lists): (&str, &[&[String]]) = match self {
            Self::Cargo(config) => return config.validate(),
            Self::Command { program, args } => (program, &[args]),
            Self::Maven {
                goals,
                jvm_args,
                profiles,
                app_args,
                app_cwd,
            } => {
                if let Some(path) = app_cwd {
                    relative(path)?;
                }
                for arg in jvm_args.iter().chain(app_args) {
                    ensure!(build_arg_supported(arg), invalid());
                }
                (
                    goals.first().map(String::as_str).unwrap_or(""),
                    &[goals, jvm_args, profiles, app_args],
                )
            }
            Self::Gradle {
                task,
                jvm_args,
                profiles,
                app_args,
            } => {
                for arg in app_args {
                    ensure!(build_arg_supported(arg), invalid());
                }
                (task, &[jvm_args, profiles, app_args])
            }
            Self::JavaJar {
                jar,
                jvm_args,
                profiles,
                app_args,
            } => {
                relative(jar)?;
                (jar, &[jvm_args, profiles, app_args])
            }
            Self::NodeScript { script, args, .. } => {
                ensure!(
                    !script.starts_with('-'),
                    conduit::i18n::text("run_configs.invalid")
                );
                (script, &[args])
            }
            Self::Python {
                interpreter,
                target,
                args,
            } => {
                if interpreter.as_ref().is_some_and(|value| !word(value)) {
                    return Err(invalid());
                }
                let value = match target {
                    PyTarget::Script(path) => {
                        relative(path)?;
                        path
                    }
                    PyTarget::Module(name) if dotted(name) => name,
                    PyTarget::EntryPoint(entry)
                        if entry
                            .split_once(':')
                            .is_some_and(|(module, func)| dotted(module) && dotted(func)) =>
                    {
                        entry
                    }
                    _ => return Err(invalid()),
                };
                (value, &[args])
            }
        };
        if !word(target)
            || lists.iter().any(|list| {
                list.len() > 128
                    || list
                        .iter()
                        .any(|arg| arg.len() > 4096 || arg.contains('\0'))
            })
        {
            return Err(invalid());
        }
        Ok(())
    }

    fn invocation(&self, cwd: &Path, root: &Path) -> Result<(bool, String, Vec<String>)> {
        let (program, args) = match self {
            Self::Cargo(config) => ("cargo".into(), config.invocation(root)?),
            Self::Command { program, args } => (program.clone(), args.clone()),
            Self::Maven {
                goals,
                jvm_args,
                profiles,
                app_args,
                app_cwd,
            } => {
                let mut args = goals.clone();
                if !jvm_args.is_empty() {
                    args.push(format!(
                        "-Dspring-boot.run.jvmArguments={}",
                        build_arg_line(jvm_args)?
                    ));
                }
                if !profiles.is_empty() {
                    args.push(format!("-Dspring-boot.run.profiles={}", profiles.join(",")));
                }
                if !app_args.is_empty() {
                    args.push(format!(
                        "-Dspring-boot.run.arguments={}",
                        build_arg_line(app_args)?
                    ));
                }
                if let Some(path) = app_cwd {
                    let path = crate::child::normalized_dir(&root.join(relative(path)?));
                    args.push(format!(
                        "-Dspring-boot.run.workingDirectory={}",
                        path.display()
                    ));
                }
                (preferred_build(cwd, root, "mvnw.cmd", "mvn"), args)
            }
            Self::Gradle {
                task,
                profiles,
                app_args,
                ..
            } => {
                let mut args = vec![task.clone()];
                let application_args = profile_arg(profiles)
                    .into_iter()
                    .chain(app_args.iter().cloned())
                    .collect::<Vec<_>>();
                if !application_args.is_empty() {
                    args.push(format!("--args={}", build_arg_line(&application_args)?));
                }
                (preferred_build(cwd, root, "gradlew.bat", "gradle"), args)
            }
            Self::JavaJar {
                jar,
                jvm_args,
                profiles,
                app_args,
            } => {
                let mut args = jvm_args.clone();
                args.extend(["-jar".into(), jar.clone()]);
                args.extend(profile_arg(profiles));
                args.extend(app_args.iter().cloned());
                ("java".into(), args)
            }
            Self::NodeScript {
                manager,
                script,
                args,
            } => {
                let mut command = vec!["run".into(), script.clone()];
                if !args.is_empty() && matches!(manager, NodeManager::Npm) {
                    command.push("--".into());
                }
                command.extend(args.iter().cloned());
                (manager.program().into(), command)
            }
            Self::Python {
                interpreter,
                target,
                args,
            } => {
                let program = interpreter
                    .clone()
                    .unwrap_or_else(|| preferred(cwd, VENV_PYTHON, "python.exe"));
                let mut command = match target {
                    PyTarget::Script(path) => vec![format!("./{path}")],
                    PyTarget::Module(name) => vec!["-m".into(), name.clone()],
                    PyTarget::EntryPoint(entry) => {
                        vec!["-c".into(), PYTHON_ENTRY.into(), entry.clone()]
                    }
                };
                command.extend(args.iter().cloned());
                return Ok((
                    program == format!("./{VENV_PYTHON}") || program == VENV_PYTHON,
                    program,
                    command,
                ));
            }
        };
        Ok((false, program, args))
    }
}

const PYTHON_ENTRY: &str = "import importlib,sys; from functools import reduce; entry=sys.argv.pop(1); sys.argv[0]=entry; module,func=entry.split(':',1); sys.exit(reduce(getattr,func.split('.'),importlib.import_module(module))())";

fn preferred(cwd: &Path, wrapper: &str, fallback: &str) -> String {
    if cwd.join(wrapper).is_file() {
        format!("./{wrapper}")
    } else {
        fallback.into()
    }
}

fn preferred_build(cwd: &Path, root: &Path, wrapper: &str, fallback: &str) -> String {
    if cwd.join(wrapper).is_file() {
        return format!("./{wrapper}");
    }
    for dir in cwd
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
    {
        let candidate = dir.join(wrapper);
        if candidate.is_file()
            && let (Ok(path), Ok(root)) = (candidate.canonicalize(), root.canonicalize())
            && path.starts_with(root)
        {
            return crate::child::normalized_dir(&path)
                .to_string_lossy()
                .into_owned();
        }
    }
    fallback.into()
}

pub(crate) fn parse_env(source: &str) -> Result<Vec<(String, String)>> {
    source
        .lines()
        .filter_map(|line| {
            let line = line.trim_start();
            if line.trim_end().is_empty() || line.starts_with('#') {
                return None;
            }
            Some((|| {
                let (key, value) = line
                    .strip_prefix("export ")
                    .unwrap_or(line)
                    .split_once('=')
                    .ok_or_else(invalid)?;
                let key = key.trim();
                if key.is_empty() {
                    return Err(invalid());
                }
                let quoted = |quote| {
                    value
                        .trim()
                        .strip_prefix(quote)
                        .and_then(|v| v.strip_suffix(quote))
                };
                Ok((
                    key.into(),
                    quoted('"').or_else(|| quoted('\'')).unwrap_or(value).into(),
                ))
            })())
        })
        .collect()
}
