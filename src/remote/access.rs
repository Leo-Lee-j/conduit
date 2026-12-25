//! Persisted Tailscale pairing, so a paired browser survives desktop restarts.
//! Only the token digest is stored; CSRF tokens and pairing secrets stay in memory.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const VERSION: u32 = 5;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Access {
    pub version: u32,
    pub origin: String,
    pub devices: Vec<SavedDevice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedDevice {
    pub kind: String,
    pub id: String,
    /// URL-safe base64 SHA-256 of the cookie token.
    pub cookie_hash: String,
    pub name: String,
    pub last_seen: u64,
    pub control: bool,
    pub configure: bool,
    pub workspaces: super::scope::WorkspaceScope,
}

impl Access {
    pub(crate) fn new(origin: &str) -> Self {
        Self {
            version: VERSION,
            origin: origin.to_owned(),
            devices: Vec::new(),
        }
    }
}

pub(crate) fn path() -> PathBuf {
    conduit::diagnostics::data_dir().join("remote-control.json")
}

/// Missing, corrupt, or unsupported files keep Web control off until a new pairing.
pub(crate) fn load(path: &Path) -> Option<Access> {
    let mut value: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if value["version"] == 2 {
        // Version 2 had no permission field and granted control to every device.
        // The current format makes older clients reject these grants on downgrade.
        for device in value["devices"].as_array_mut()? {
            device
                .as_object_mut()?
                .entry("control")
                .or_insert(true.into());
        }
        value["version"] = 3.into();
    }
    if value["version"] == 3 {
        // Old pairings covered every workspace. New versions must not silently widen a grant.
        for device in value["devices"].as_array_mut()? {
            device
                .as_object_mut()?
                .entry("workspaces")
                .or_insert(serde_json::json!({"kind":"all"}));
        }
        value["version"] = 4.into();
    }
    if value["version"] == 4 {
        // Existing devices do not gain permission to change host preferences.
        for device in value["devices"].as_array_mut()? {
            device
                .as_object_mut()?
                .insert("configure".into(), false.into());
        }
        value["version"] = VERSION.into();
    }
    let access: Access = serde_json::from_value(value).ok()?;
    (access.version == VERSION && access.devices.iter().all(|d| d.workspaces.valid()))
        .then_some(access)
}

pub(crate) fn save(path: &Path, access: &Access) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension("json.tmp");
    let mut file = std::fs::File::create(&temp)?;
    file.write_all(&serde_json::to_vec_pretty(access).map_err(std::io::Error::other)?)?;
    file.sync_all()?;
    drop(file);
    crate::store::replace_file(&temp, path).map_err(std::io::Error::other)
}

pub(crate) fn clear(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_scope_migrates_legacy_and_rejects_missing_or_invalid_current_grants() {
        let directory =
            std::env::temp_dir().join(format!("conduit-scope-migration-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("access.json");
        let mut value = serde_json::json!({"version":3,"origin":"https://desk.example.ts.net",
            "devices":[{"kind":"native","id":"legacy","cookie_hash":"hash","name":"desktop","last_seen":1,"control":false}]});
        std::fs::write(&path, value.to_string()).unwrap();
        let migrated = load(&path).unwrap();
        assert_eq!(migrated.version, VERSION);
        assert_eq!(
            migrated.devices[0].workspaces,
            super::super::scope::WorkspaceScope::All {}
        );
        assert!(!migrated.devices[0].control);
        assert!(!migrated.devices[0].configure);
        let mut previous = serde_json::to_value(&migrated).unwrap();
        previous["version"] = 4.into();
        previous["devices"][0]
            .as_object_mut()
            .unwrap()
            .remove("configure");
        std::fs::write(&path, previous.to_string()).unwrap();
        let upgraded = load(&path).unwrap();
        assert!(!upgraded.devices[0].configure);
        save(&path, &migrated).unwrap();
        assert_eq!(load(&path), Some(migrated));
        value["version"] = VERSION.into();
        value["devices"][0]["configure"] = false.into();
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(load(&path).is_none());
        for scope in [
            serde_json::json!(null),
            serde_json::json!({"kind":"selected","ids":["bad"]}),
            serde_json::json!({"kind":"selected","ids":[format!("w-{}","a".repeat(64)),format!("w-{}","a".repeat(64))]}),
            serde_json::json!({"kind":"all","ids":[]}),
        ] {
            value["devices"][0]["workspaces"] = scope;
            std::fs::write(&path, value.to_string()).unwrap();
            assert!(load(&path).is_none());
        }
        value["devices"][0]["workspaces"] =
            serde_json::json!({"kind":"selected","ids":[format!("w-{}","a".repeat(64))]});
        std::fs::write(&path, value.to_string()).unwrap();
        let saved = load(&path).unwrap();
        save(&path, &saved).unwrap();
        assert_eq!(load(&path), Some(saved));
        clear(&path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn round_trip_and_rejects_unknown_versions() {
        let directory =
            std::env::temp_dir().join(format!("conduit-remote-access-{}", std::process::id()));
        let path = directory.join("remote-control.json");
        assert!(load(&path).is_none());
        let mut access = Access::new("https://desk.example.ts.net");
        access.devices.push(SavedDevice {
            kind: "browser".into(),
            id: "id".into(),
            cookie_hash: "hash".into(),
            name: "phone".into(),
            last_seen: 1,
            control: true,
            configure: false,
            workspaces: super::super::scope::WorkspaceScope::All {},
        });
        save(&path, &access).unwrap();
        assert_eq!(load(&path), Some(access.clone()));
        access.version = 9;
        save(&path, &access).unwrap();
        assert!(load(&path).is_none());
        std::fs::write(&path, b"{broken").unwrap();
        assert!(load(&path).is_none());
        clear(&path).unwrap();
        clear(&path).unwrap();
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn legacy_grants_migrate_but_missing_or_invalid_current_permissions_are_rejected() {
        let directory = std::env::temp_dir().join(format!(
            "conduit-permission-migration-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("access.json");
        let mut value = serde_json::json!({"version":2,"origin":"https://desk.example.ts.net",
            "devices":[{"kind":"browser","id":"legacy","cookie_hash":"hash","name":"phone","last_seen":1}]});
        std::fs::write(&path, value.to_string()).unwrap();
        let migrated = load(&path).unwrap();
        assert_eq!(migrated.version, VERSION);
        assert!(migrated.devices[0].control);
        save(&path, &migrated).unwrap();
        assert_eq!(load(&path), Some(migrated));
        value["version"] = VERSION.into();
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(load(&path).is_none());
        value["devices"][0]["control"] = "true".into();
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(load(&path).is_none());
        value["devices"][0]["control"] = false.into();
        value["devices"][0]["configure"] = false.into();
        value["devices"][0]["workspaces"] = serde_json::json!({"kind":"all"});
        std::fs::write(&path, value.to_string()).unwrap();
        assert!(!load(&path).unwrap().devices[0].control);
        clear(&path).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
}
