//! Read-only discovery. All detectors share a file, byte, directory-entry and time budget.
mod idea;
mod java;
mod node;
mod python;

use super::{RunConfig, Template};
use std::{
    collections::{HashSet, VecDeque},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const FILE_BYTES: usize = 1024 * 1024;
const TOTAL_BYTES: usize = 8 * FILE_BYTES;
const MAX_ACCESSES: usize = 512;
const MAX_PROJECTS: usize = 32;
const MAX_CANDIDATES: usize = 128;

pub(crate) struct Candidate {
    pub config: RunConfig,
    pub guessed: bool,
    pub reason: String,
    pub profiles: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Results {
    pub candidates: Vec<Candidate>,
    pub partial: bool,
}

struct WorkspaceView {
    root: PathBuf,
    deadline: Instant,
    accesses: usize,
    bytes: usize,
    partial: bool,
}

impl WorkspaceView {
    fn access(&mut self) -> bool {
        if self.accesses >= MAX_ACCESSES || Instant::now() >= self.deadline {
            self.partial = true;
            return false;
        }
        self.accesses += 1;
        true
    }
    fn inside(&mut self, path: &Path) -> Option<PathBuf> {
        if !self.access() {
            return None;
        }
        let resolved = self.root.join(path).canonicalize().ok()?;
        resolved.starts_with(&self.root).then_some(resolved)
    }
    fn file(&mut self, path: &Path) -> bool {
        self.inside(path).is_some_and(|path| path.is_file())
    }
    fn text(&mut self, path: &Path) -> Option<String> {
        let path = self.inside(path)?;
        let limit = FILE_BYTES.min(TOTAL_BYTES.saturating_sub(self.bytes));
        let mut bytes = Vec::new();
        File::open(path)
            .ok()?
            .take((limit + 1) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        self.bytes += bytes.len().min(limit);
        if bytes.len() > limit {
            self.partial = true;
            return None;
        }
        String::from_utf8(bytes).ok()
    }
    fn entries(&mut self, path: &Path, directories: bool) -> Vec<String> {
        let Some(path) = self.inside(path) else {
            return Vec::new();
        };
        let Ok(iter) = fs::read_dir(path) else {
            return Vec::new();
        };
        let mut result = Vec::new();
        for entry in iter {
            if !self.access() {
                break;
            }
            let Ok(entry) = entry else { continue };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if (if directories {
                kind.is_dir()
            } else {
                kind.is_file()
            }) && let Ok(name) = entry.file_name().into_string()
            {
                result.push(name);
            }
        }
        result.sort();
        result
    }
}

trait Detector {
    fn detect(&self, view: &mut WorkspaceView, project: &Path, found: &mut Project<'_>);
}

struct Project<'a> {
    workspace: &'a Path,
    cwd: &'a Path,
    results: &'a mut Results,
    children: Vec<String>,
    java: Vec<java::Build>,
}

impl Project<'_> {
    fn add(
        &mut self,
        name: String,
        template: Template,
        guessed: bool,
        reason: String,
        ready: Option<&str>,
        profiles: Vec<String>,
    ) {
        let config = RunConfig {
            id: 0,
            workspace: self.workspace.to_owned(),
            name,
            cwd: self.cwd.to_string_lossy().into(),
            env: Vec::new(),
            ready: ready.map(str::to_owned),
            template,
        };
        self.results.add(Candidate {
            config,
            guessed,
            reason,
            profiles,
        });
    }
}

impl Results {
    fn add(&mut self, candidate: Candidate) {
        if self.candidates.len() >= MAX_CANDIDATES {
            self.partial = true;
            return;
        }
        if candidate.config.validate().is_ok()
            && !self
                .candidates
                .iter()
                .any(|entry| entry.config.key() == candidate.config.key())
        {
            self.candidates.push(candidate);
        }
    }
}

pub(crate) fn scan(workspace: &Path) -> Results {
    let Ok(root) = workspace.canonicalize() else {
        return Results::default();
    };
    let mut view = WorkspaceView {
        root: root.clone(),
        deadline: Instant::now() + Duration::from_millis(600),
        accesses: 0,
        bytes: 0,
        partial: false,
    };
    let mut projects = VecDeque::from([PathBuf::new()]);
    let mut visited = HashSet::new();
    let mut result = Results::default();
    let mut java_builds = Vec::new();
    while let Some(path) = projects.pop_front() {
        if visited.len() >= MAX_PROJECTS || !view.access() {
            result.partial = true;
            break;
        }
        let Some(canonical) = view.inside(&path).filter(|path| path.is_dir()) else {
            continue;
        };
        if !visited.insert(canonical) {
            continue;
        }
        let mut project = Project {
            workspace,
            cwd: &path,
            results: &mut result,
            children: Vec::new(),
            java: Vec::new(),
        };
        for detector in [&node::Node as &dyn Detector, &java::Java, &python::Python] {
            if view.access() {
                detector.detect(&mut view, &path, &mut project);
            }
        }
        java_builds.extend(project.java);
        for spec in project.children {
            let Ok(parts) = super::relative(&spec) else {
                continue;
            };
            let mut paths = vec![path.clone()];
            for component in parts.components() {
                let Some(component) = component.as_os_str().to_str() else {
                    paths.clear();
                    break;
                };
                if component == "." {
                    continue;
                }
                let mut expanded = Vec::new();
                for parent in paths {
                    if parent.components().count() >= 2 {
                        continue;
                    }
                    if let Some((prefix, suffix)) = component.split_once('*') {
                        for name in view.entries(&parent, true) {
                            if name.starts_with(prefix) && name.ends_with(suffix) {
                                expanded.push(parent.join(name));
                            }
                        }
                    } else {
                        expanded.push(parent.join(component));
                    }
                }
                paths = expanded;
            }
            projects.extend(paths.into_iter().take(MAX_PROJECTS));
            if projects.len() > MAX_PROJECTS {
                projects.truncate(MAX_PROJECTS);
                result.partial = true;
            }
        }
    }
    idea::detect(&mut view, workspace, &java_builds, &mut result);
    result.partial |= view.partial;
    result
}

#[cfg(test)]
mod tests;
