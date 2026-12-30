//! Explainable review hints for a displayed patch or Git status, not a safety verdict.
use gpui_kit::component::diff::{DiffFile, DiffFileStatus};

const LARGE_DELETION_LINES: usize = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Tests,
    Ci,
    Dependencies,
    Configuration,
    DeletedFile,
    LargeDeletion,
}

impl Reason {
    pub(crate) fn label(self) -> &'static str {
        conduit::i18n::text_static(match self {
            Self::Tests => "review.risk_tests",
            Self::Ci => "review.risk_ci",
            Self::Dependencies => "review.risk_dependencies",
            Self::Configuration => "review.risk_configuration",
            Self::DeletedFile => "review.risk_deleted_file",
            Self::LargeDeletion => "review.risk_large_deletion",
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Assessment {
    pub reasons: Vec<Reason>,
    pub limited: bool,
}

impl Assessment {
    pub(crate) fn for_edit(path: &str, deleted: bool, removed: usize) -> Self {
        let mut result = Self::default();
        result.path(path);
        if deleted {
            result.add(Reason::DeletedFile);
        }
        if removed >= LARGE_DELETION_LINES {
            result.add(Reason::LargeDeletion);
        }
        result
    }

    /// Status-only hints for every changed file, including untracked files and both
    /// rename paths. No staged patch is treated as the full working-tree contents.
    pub fn from_change(file: &crate::git::ChangedFile) -> Self {
        let mut result = Self::default();
        result.path(&file.path);
        if let Some(original) = &file.original {
            result.path(original);
        }
        if file.conflicted() {
            result.limited = true;
        } else if file.index == 'D' || file.worktree == 'D' {
            result.add(Reason::DeletedFile);
        }
        result
    }

    /// Conflicts, deletions, then path hints; ties retain deterministic path order.
    /// These are review categories, not estimated defect probabilities.
    fn priority(&self) -> u8 {
        if self.limited {
            0
        } else if self.reasons.contains(&Reason::DeletedFile) {
            1
        } else if !self.reasons.is_empty() {
            2
        } else {
            3
        }
    }

    pub fn change_details(&self) -> Option<String> {
        if self.reasons.is_empty() && !self.limited {
            return None;
        }
        let mut lines = vec![conduit::i18n::text("review.risk_suggested")];
        if self.limited {
            lines.push(conduit::i18n::text("review.order_conflict"));
        }
        lines.extend(
            self.reasons
                .iter()
                .map(|reason| format!("• {}", reason.label())),
        );
        lines.push(conduit::i18n::text("review.order_scope"));
        Some(lines.join("\n"))
    }

    /// Reuse the viewer's parsed files and counts; never inspect newer disk contents.
    /// Notes are conservatively treated as incomplete context, regardless of locale.
    pub fn from_files(files: &[DiffFile], has_notes: bool) -> Self {
        let mut result = Self {
            limited: has_notes,
            ..Self::default()
        };
        for file in files {
            if !file.has_changes() {
                continue;
            }
            for path in [file.original_path(), file.modified_path()]
                .into_iter()
                .flatten()
            {
                result.path(path);
            }
            if file.status() == DiffFileStatus::Deleted {
                result.add(Reason::DeletedFile);
            }
            if file.deletions() >= LARGE_DELETION_LINES {
                result.add(Reason::LargeDeletion);
            }
            result.limited |= file.is_binary() || file.status() == DiffFileStatus::Conflicted;
        }
        result
    }

    pub fn details(&self) -> Option<String> {
        if self.reasons.is_empty() && !self.limited {
            return None;
        }
        let mut lines = Vec::new();
        if !self.reasons.is_empty() {
            lines.push(conduit::i18n::text("review.risk_suggested"));
            lines.extend(
                self.reasons
                    .iter()
                    .map(|reason| format!("• {}", reason.label())),
            );
        }
        if self.limited {
            lines.push(conduit::i18n::text("review.risk_limited"));
        }
        lines.push(conduit::i18n::text("review.risk_hint"));
        Some(lines.join("\n"))
    }

    fn add(&mut self, reason: Reason) {
        if !self.reasons.contains(&reason) {
            self.reasons.push(reason);
        }
    }

    fn path(&mut self, path: &str) {
        let original_name = path.rsplit(['/', '\\']).next().unwrap_or_default();
        let path = path.replace('\\', "/").to_ascii_lowercase();
        let parts: Vec<_> = path.split('/').collect();
        let name = parts.last().copied().unwrap_or_default();
        if parts
            .iter()
            .any(|part| matches!(*part, "test" | "tests" | "__tests__" | "spec" | "specs"))
            || name == "tests.rs"
            || name.starts_with("test_")
            || name.contains(".test.")
            || name.contains(".spec.")
            || name.ends_with("_test.go")
            || name.ends_with("_test.py")
            || original_name.ends_with("Test.java")
            || original_name.ends_with("Tests.java")
            || original_name.ends_with("Tests.cs")
        {
            self.add(Reason::Tests);
        }
        if path.starts_with(".github/workflows/")
            || path.starts_with(".circleci/")
            || path.starts_with(".buildkite/")
            || matches!(
                name,
                ".gitlab-ci.yml"
                    | ".gitlab-ci.yaml"
                    | "jenkinsfile"
                    | "azure-pipelines.yml"
                    | ".travis.yml"
            )
        {
            self.add(Reason::Ci);
        }
        if matches!(
            name,
            "cargo.toml"
                | "cargo.lock"
                | "package.json"
                | "package-lock.json"
                | "npm-shrinkwrap.json"
                | "yarn.lock"
                | "pnpm-lock.yaml"
                | "bun.lock"
                | "bun.lockb"
                | "go.mod"
                | "go.sum"
                | "pyproject.toml"
                | "poetry.lock"
                | "uv.lock"
                | "pipfile"
                | "pipfile.lock"
                | "setup.py"
                | "setup.cfg"
                | "pom.xml"
                | "build.gradle"
                | "build.gradle.kts"
                | "gradle.lockfile"
                | "gemfile"
                | "gemfile.lock"
                | "composer.json"
                | "composer.lock"
                | "packages.config"
                | "packages.lock.json"
        ) || (name.starts_with("requirements") && name.ends_with(".txt"))
            || name.ends_with(".csproj")
        {
            self.add(Reason::Dependencies);
        }
        if parts
            .iter()
            .any(|part| matches!(*part, "config" | "configs" | ".cargo"))
            || name == ".env"
            || name.starts_with(".env.")
            || name.contains(".config.")
            || name.starts_with("tsconfig.") && name.ends_with(".json")
            || [".toml", ".yaml", ".yml", ".ini", ".cfg", ".conf"]
                .iter()
                .any(|ext| name.ends_with(ext))
            || matches!(
                name,
                "dockerfile" | "makefile" | ".gitignore" | ".gitattributes"
            )
        {
            self.add(Reason::Configuration);
        }
    }
}

pub fn prioritize_changes(files: &mut [&crate::git::ChangedFile]) {
    files.sort_by_cached_key(|file| (Assessment::from_change(file).priority(), file.path.as_str()));
}

#[cfg(test)]
mod tests;
