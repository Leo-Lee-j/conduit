use super::*;
use std::fs;

#[test]
fn managed_design_missing_legacy_entry_can_be_replaced_without_losing_the_original_metadata() {
    let mut f = Fixture::new();
    f.project.source_root = Some(f.base.join("missing"));
    f.project.entry = Some("missing.html".into());
    assert!(prepare(&f.project, &f.data).is_err());
    let external = f.artwork();
    let recovered = import(&f.project, &f.data, &[external.join("index.html")], false).unwrap();
    assert!(recovered.source_root.unwrap().join("index.html").is_file());
    assert_eq!(f.project.entry, Some("missing.html".into()));
}

struct Fixture {
    base: PathBuf,
    data: PathBuf,
    project: DesignProject,
}
impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "conduit-storage-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data = base.join("app-data");
        let project = DesignProject {
            id: 1,
            task_id: 42,
            title: "Design".into(),
            workspace: base.join("repo"),
            ..Default::default()
        };
        fs::create_dir_all(&project.workspace).unwrap();
        Self {
            base,
            data,
            project,
        }
    }
    fn artwork(&self) -> PathBuf {
        let root = self.base.join("external");
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::write(
            root.join("index.html"),
            "<link href='style.css'><img src='assets/image.bin'>",
        )
        .unwrap();
        fs::write(root.join("B.html"), "B").unwrap();
        fs::write(root.join("style.css"), "body{color:red}").unwrap();
        fs::write(root.join("assets/image.bin"), [0, 255, 4]).unwrap();
        root
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn managed_design_storage_is_separate_for_workspaces_and_projects_and_survives_reload() {
    let mut f = Fixture::new();
    initialize(&mut f.project, &f.data).unwrap();
    let directory = f.project.working_directory(&f.data).unwrap();
    assert!(directory.starts_with(f.data.join("design")));
    assert!(!directory.starts_with(&f.project.workspace));
    let mut second = f.project.clone();
    second.id = 2;
    assert_ne!(second.working_directory(&f.data).unwrap(), directory);
    second.storage = None;
    second.workspace = f.base.join("other/repo");
    initialize(&mut second, &f.data).unwrap();
    assert_ne!(second.storage, f.project.storage);
    let mut restored: DesignProject =
        serde_json::from_slice(&serde_json::to_vec(&f.project).unwrap()).unwrap();
    restored.workspace = f.base.join("relocated/repo");
    assign(&mut restored);
    assert_eq!(restored.working_directory(&f.data).unwrap(), directory);
    restored.storage.as_mut().unwrap().workspace_id = "../escape".into();
    assert!(restored.working_directory(&f.data).is_err());
}

#[test]
fn managed_design_import_copies_resources_and_keeps_original_and_previous_import_unchanged() {
    let f = Fixture::new();
    let external = f.artwork();
    let project = import(
        &f.project,
        &f.data,
        &[external.join("index.html"), external.join("B.html")],
        true,
    )
    .unwrap();
    assert_eq!(project.artboards().len(), 2);
    let first = project.source_root.as_ref().unwrap();
    assert!(first.starts_with(execution_directory(&project, &f.data).unwrap()));
    assert_eq!(project.artboards()[1].root, *first);
    assert_eq!(
        fs::read(first.join("assets/image.bin")).unwrap(),
        [0, 255, 4]
    );
    fs::write(first.join("style.css"), "body{color:blue}").unwrap();
    assert_eq!(
        fs::read_to_string(external.join("style.css")).unwrap(),
        "body{color:red}"
    );
    let again = import(&project, &f.data, &[external.join("index.html")], false).unwrap();
    assert_ne!(again.source_root, project.source_root);
    assert_eq!(
        fs::read_to_string(first.join("style.css")).unwrap(),
        "body{color:blue}"
    );
    assert_eq!(
        fs::read_to_string(again.source_root.unwrap().join("style.css")).unwrap(),
        "body{color:red}"
    );
}

#[test]
fn managed_design_migration_preserves_selection_history_and_is_idempotent() {
    let mut f = Fixture::new();
    let external = f.artwork();
    f.project
        .append_artboards(&[external.join("index.html"), external.join("B.html")])
        .unwrap();
    f.project.select_artboard(1);
    f.project.design_session = Some(5);
    f.project.design_session_history = vec![3, 4];
    let migrated = prepare(&f.project, &f.data).unwrap();
    assert_eq!(migrated.entry, Some("B.html".into()));
    assert_eq!(migrated.selected_artboard(), 1);
    assert_eq!(migrated.design_session_history, vec![3, 4]);
    assert_eq!(migrated.design_session, Some(5));
    assert_eq!(prepare(&migrated, &f.data).unwrap(), migrated);
    assert_eq!(f.project.storage, None);
    assert!(external.join("index.html").is_file());
    fs::remove_file(external.join("B.html")).unwrap();
    assert!(prepare(&f.project, &f.data).is_err());
    assert_eq!(f.project.storage, None);
}

#[test]
fn managed_design_first_output_and_manifest_entries_are_discovered_without_a_picker() {
    let mut f = Fixture::new();
    initialize(&mut f.project, &f.data).unwrap();
    assert!(discover(&f.project, &f.data).unwrap().is_empty());
    let root = execution_directory(&f.project, &f.data).unwrap();
    fs::write(root.join("index.html"), "first preview").unwrap();
    fs::write(root.join("B.html"), "variant").unwrap();
    // Entry discovery is separate from the snapshot's binary asset inventory.
    fs::write(root.join("sprite.png"), [0, 255, 4]).unwrap();
    fs::write(root.join("sound.wav"), [1, 2, 3]).unwrap();
    assert_eq!(
        discover(&f.project, &f.data).unwrap(),
        vec![root.join("index.html"), root.join("B.html")]
    );
    f.project
        .append_artboards(&discover(&f.project, &f.data).unwrap())
        .unwrap();
    fs::create_dir(root.join("nested")).unwrap();
    fs::write(root.join("nested/C.html"), "nested").unwrap();
    fs::write(
        root.join(board_manifest::NAME),
        r#"{"entries":["nested/C.html"]}"#,
    )
    .unwrap();
    assert_eq!(
        discover(&f.project, &f.data).unwrap(),
        vec![root.join("nested/C.html")]
    );
    fs::write(
        root.join(board_manifest::NAME),
        r#"{"entries":["../escape.html"]}"#,
    )
    .unwrap();
    assert!(discover(&f.project, &f.data).is_err());
}

#[test]
fn game_assets_prefer_gallery_and_unknown_types_never_prepare_storage() {
    let mut f = Fixture::new();
    f.project.project_type = super::super::ProjectType::game_assets();
    initialize(&mut f.project, &f.data).unwrap();
    let root = execution_directory(&f.project, &f.data).unwrap();
    for name in ["index.html", "gallery.html", "sprite.png", "sound.wav"] {
        fs::write(root.join(name), name).unwrap();
    }
    assert_eq!(
        discover(&f.project, &f.data).unwrap(),
        vec![root.join("gallery.html"), root.join("index.html")]
    );
    f.project.project_type = serde_json::from_value(serde_json::json!({"type": "future"})).unwrap();
    assert!(execution_directory(&f.project, &f.data).is_err());
    assert!(discover(&f.project, &f.data).is_err());
    let unknown_data = f.base.join("must-not-be-created");
    assert!(initialize(&mut f.project, &unknown_data).is_err());
    assert!(!unknown_data.exists());
}

#[test]
fn managed_design_import_rejects_links_without_changing_project_or_external_files() {
    let f = Fixture::new();
    let external = f.artwork();
    fs::hard_link(external.join("index.html"), external.join("alias.html")).unwrap();
    assert!(import(&f.project, &f.data, &[external.join("index.html")], true).is_err());
    assert!(f.project.source_root.is_none());
    assert!(external.join("index.html").is_file());
}
