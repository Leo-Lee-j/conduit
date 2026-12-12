//! The exact Design selection that authorized an external browser request.
use crate::{
    app::files::browser::is_html,
    design::{DesignProject, DesignRevision, resolve_artwork_entry, verify_revision},
};
use std::{path::PathBuf, sync::Arc};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExternalEntry {
    project_id: u64,
    target: Target,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    WorkingCopy { root: PathBuf, entry: PathBuf },
    Revision(Arc<DesignRevision>),
}

impl ExternalEntry {
    /// Capture selection identity on the UI thread. All filesystem work is deferred to resolve.
    pub(super) fn for_project(project: &DesignProject) -> Option<Self> {
        project.ensure_supported().ok()?;
        let target = match project.viewed_revision.as_deref() {
            Some(id) => {
                let revision = project.revision(id)?;
                if revision.task_id != project.task_id || revision.workspace != project.workspace {
                    return None;
                }
                Target::Revision(Arc::new(revision.clone()))
            }
            None => Target::WorkingCopy {
                root: project.source_root.clone()?,
                entry: project.entry.clone()?,
            },
        };
        Some(Self {
            project_id: project.id,
            target,
        })
    }

    /// Blocking. A published entry also depends on the integrity of its scripts and assets.
    pub(super) fn resolve(&self) -> Result<PathBuf, String> {
        let entry = match &self.target {
            Target::WorkingCopy { entry, .. } => entry,
            Target::Revision(revision) => &revision.entry,
        };
        if !is_html(entry) {
            return Err(conduit::i18n::text("design.html_only"));
        }
        match &self.target {
            Target::WorkingCopy { root, .. } => resolve_artwork_entry(root, entry),
            Target::Revision(revision) => {
                verify_revision(revision)?;
                resolve_artwork_entry(&revision.snapshot_root.join("files"), entry)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ExternalEntry;
    use crate::{
        design::{DesignProject, capture_revision},
        workflow::WorkItem,
    };
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    const PAGE: &str = "页面/方案 #1.HtM";
    const STYLE: &str = "style.css";

    struct Fixture {
        base: PathBuf,
        source: PathBuf,
        project: DesignProject,
    }

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let base = std::env::temp_dir().join(format!(
                "conduit-external-entry-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&base).unwrap();
            let source = base.join("作品 目录");
            fs::create_dir_all(source.join("页面")).unwrap();
            fs::write(source.join(PAGE), "v1").unwrap();
            fs::write(source.join(STYLE), "body{}").unwrap();
            let project = DesignProject {
                id: 10,
                task_id: 42,
                workspace: base.clone(),
                source_root: Some(source.clone()),
                entry: Some(PAGE.into()),
                ..Default::default()
            };
            Self {
                base,
                source,
                project,
            }
        }

        fn selected(&self) -> ExternalEntry {
            ExternalEntry::for_project(&self.project).unwrap()
        }

        fn confirm(&mut self) {
            let task = WorkItem {
                id: self.project.task_id,
                workspace: self.project.workspace.clone(),
                title: "Prototype".into(),
                goal: "Review the page".into(),
                branch: None,
                sessions: vec![],
                criteria: vec![],
                status: Default::default(),
                archived: false,
                created_at: 1,
                origin: None,
                check_source: None,
                acceptance_revision: 0,
                acceptance_history: vec![],
            };
            let revision = capture_revision(
                &self.source,
                Path::new(PAGE),
                &self.base.join("revisions"),
                &task,
            )
            .unwrap();
            self.project.viewed_revision = Some(revision.id.clone());
            self.project.revisions.push(revision);
        }
    }

    // Every path passed here is a known file created by this fixture's capture.
    fn unseal(path: &Path) {
        let mut permissions = fs::metadata(path).unwrap().permissions();
        #[cfg(windows)]
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(permissions.mode() | 0o200);
        }
        fs::set_permissions(path, permissions).unwrap();
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            #[cfg(windows)]
            for revision in &self.project.revisions {
                for path in revision
                    .files
                    .iter()
                    .map(|file| revision.snapshot_root.join("files").join(&file.path))
                    .chain([revision.manifest_path()])
                {
                    if path.is_file() {
                        unseal(&path);
                    }
                }
            }
            let _ = fs::remove_dir_all(&self.base);
        }
    }

    #[test]
    fn pins_project_and_entry_before_resolving_unicode_paths_on_a_worker() {
        let mut fixture = Fixture::new();
        let pinned = fixture.selected();
        let worker = pinned.clone();
        let result = std::thread::spawn(move || worker.resolve())
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(result, fixture.source.join(PAGE).canonicalize().unwrap());
        fixture.project.id += 1;
        assert_ne!(pinned, fixture.selected());
        fixture.project.id -= 1;
        fixture.project.entry = Some("other.html".into());
        assert_ne!(pinned, fixture.selected());
        assert!(fixture.selected().resolve().is_err());
        assert_eq!(pinned.resolve().unwrap(), result);
        fs::remove_file(&result).unwrap();
        assert!(pinned.resolve().is_err());
    }

    #[test]
    fn rejects_incomplete_selections_and_invalid_working_paths() {
        let mut fixture = Fixture::new();
        fixture.project.viewed_revision = Some("unknown-revision".into());
        assert!(ExternalEntry::for_project(&fixture.project).is_none());
        fixture.project.viewed_revision = None;
        fixture.project.entry = None;
        assert!(ExternalEntry::for_project(&fixture.project).is_none());
        fs::write(fixture.base.join("outside.html"), "outside").unwrap();
        fs::create_dir(fixture.source.join("folder.html")).unwrap();
        for entry in [
            PathBuf::from(STYLE),
            "folder.html".into(),
            "../outside.html".into(),
            fixture.base.join("outside.html"),
        ] {
            fixture.project.entry = Some(entry);
            assert!(fixture.selected().resolve().is_err());
        }
        fixture.project.entry = Some(PAGE.into());
        fixture.project.source_root = Some(fixture.base.join("missing"));
        assert!(fixture.selected().resolve().is_err());
        fixture.project.source_root = None;
        assert!(ExternalEntry::for_project(&fixture.project).is_none());
    }

    #[test]
    fn rejects_a_linked_entry_even_when_its_contents_are_in_the_design_directory() {
        let mut fixture = Fixture::new();
        let alias = fixture.source.join("alias.html");
        fs::hard_link(fixture.source.join(PAGE), &alias).unwrap();
        fixture.project.entry = Some("alias.html".into());
        assert!(fixture.selected().resolve().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn rejects_junctions_in_the_entry_or_the_selected_root() {
        use std::os::windows::process::CommandExt;
        let mut fixture = Fixture::new();
        let linked = fixture.source.join("alias");
        let output = std::process::Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/J", "alias", "页面"])
            .current_dir(&fixture.source)
            .creation_flags(0x0800_0000)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        fixture.project.entry = Some("alias/方案 #1.HtM".into());
        assert!(fixture.selected().resolve().is_err());
        fixture.project.source_root = Some(linked);
        fixture.project.entry = Some("方案 #1.HtM".into());
        assert!(fixture.selected().resolve().is_err());
    }

    #[test]
    fn a_later_valid_snapshot_cannot_substitute_for_the_pinned_revision() {
        let mut fixture = Fixture::new();
        fixture.confirm();
        let first = fixture.selected();
        fs::write(fixture.source.join(PAGE), "v2").unwrap();
        fixture.confirm();
        assert_ne!(first, fixture.selected());
        assert_eq!(fs::read(first.resolve().unwrap()).unwrap(), b"v1");
        assert_eq!(
            fs::read(fixture.selected().resolve().unwrap()).unwrap(),
            b"v2"
        );

        let mut redirected = fixture.project.clone();
        redirected.viewed_revision = Some(redirected.revisions[0].id.clone());
        redirected.revisions[0].snapshot_root = redirected.revisions[1].snapshot_root.clone();
        assert!(
            ExternalEntry::for_project(&redirected)
                .unwrap()
                .resolve()
                .is_err()
        );
    }

    #[test]
    fn published_selection_survives_working_copy_deletion_and_checks_every_asset() {
        let mut fixture = Fixture::new();
        let working = fixture.selected();
        fixture.confirm();
        let pinned = fixture.selected();
        assert_ne!(working, pinned);
        let snapshot = fixture.project.viewed().unwrap();
        let expected = snapshot.entry_path().canonicalize().unwrap();
        let style = snapshot.snapshot_root.join("files").join(STYLE);
        fs::write(fixture.source.join(PAGE), "v2").unwrap();
        assert_eq!(pinned.resolve().unwrap(), expected);
        assert_eq!(fs::read(working.resolve().unwrap()).unwrap(), b"v2");
        assert_eq!(fs::read(&expected).unwrap(), b"v1");
        unseal(&style);
        fs::write(&style, "body[]").unwrap(); // Same byte length, different content.
        assert!(pinned.resolve().is_err()); // The working page is still available.
        fs::write(&style, "body{}").unwrap();
        fs::remove_dir_all(&fixture.source).unwrap();
        assert_eq!(pinned.resolve().unwrap(), expected);
        assert!(working.resolve().is_err());
    }
}
