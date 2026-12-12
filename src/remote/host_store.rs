//! Controller profiles, separate from local workspaces and server authorizations.
use super::{
    client::{Client, HostConfig},
    hosts::HostProfile,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedHost {
    pub profile: HostProfile,
    /// DPAPI ciphertext for the current Windows account. Never a pairing link.
    pub protected_token: String,
}

impl SavedHost {
    pub(crate) fn client(&self) -> Result<Client, super::client::Error> {
        Client::new(HostConfig::from(&self.profile))
    }

    pub(crate) fn token(&self) -> Result<String, String> {
        crate::providers::credentials::unprotect(&self.protected_token).map_err(|e| e.to_string())
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct HostStore {
    version: u32,
    pub hosts: Vec<SavedHost>,
}

impl Default for HostStore {
    fn default() -> Self {
        Self {
            version: 1,
            hosts: Vec::new(),
        }
    }
}

pub(crate) fn path() -> PathBuf {
    conduit::diagnostics::data_dir().join("remote-hosts.json")
}

impl HostStore {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let store: Self = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        store.validate()?;
        Ok(store)
    }

    fn validate(&self) -> io::Result<()> {
        let mut ids = HashSet::new();
        if self.version != 1 || self.hosts.len() > 64 {
            return Err(io::Error::other("Unsupported remote host registry."));
        }
        for host in &self.hosts {
            if host.profile.id.0.is_empty()
                || !ids.insert(&host.profile.id)
                || host.profile.name.trim().is_empty()
                || host.profile.name.chars().count() > 80
                || host.protected_token.is_empty()
                || host.protected_token.len() > 32768
            {
                return Err(io::Error::other("Invalid remote host profile."));
            }
            host.client().map_err(io::Error::other)?;
        }
        Ok(())
    }

    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        use io::Write;
        self.validate()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("json.tmp");
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        file.sync_all()?;
        drop(file);
        crate::store::replace_file(&temp, path).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{client::Transport, hosts::HostId};

    #[test]
    fn profiles_roundtrip_with_protected_credentials_and_corruption_is_preserved() {
        let directory = std::env::temp_dir().join(format!(
            "conduit-remote-hosts-{}-{}",
            std::process::id(),
            crate::remote::secret().unwrap()
        ));
        let path = directory.join("hosts.json");
        let token = "a".repeat(43);
        let saved = SavedHost {
            profile: HostProfile {
                id: HostId("work".into()),
                name: "Work".into(),
                origin: "http://127.0.0.1:47831".into(),
                transport: Transport::Manual,
                credential_id: "device".into(),
            },
            protected_token: crate::providers::credentials::protect(&token).unwrap(),
        };
        let store = HostStore {
            version: 1,
            hosts: vec![saved],
        };
        store.save(&path).unwrap();
        let bytes = std::fs::read_to_string(&path).unwrap();
        assert!(!bytes.contains(&token));
        assert!(!bytes.contains("#pair="));
        let loaded = HostStore::load(&path).unwrap();
        assert_eq!(loaded.hosts[0].profile, store.hosts[0].profile);
        assert_eq!(loaded.hosts[0].token().unwrap(), token);
        for bad in ["{broken", "{\"version\":9,\"hosts\":[]}"] {
            std::fs::write(&path, bad).unwrap();
            assert!(HostStore::load(&path).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&directory).unwrap();
    }
}
