use super::*;

/// Public pairing metadata for the host UI. Never includes credentials or CSRF tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PairedDevice {
    pub id: Arc<str>,
    pub name: String,
    pub native: bool,
    pub control: bool,
    pub workspaces: WorkspaceScope,
}

impl Host {
    pub(crate) fn paired_devices(&self) -> Vec<PairedDevice> {
        let identity = self.identity();
        if !self.active() {
            return Vec::new();
        }
        let time = now();
        identity
            .devices
            .iter()
            .filter(|device| device.expires > time)
            .map(|device| PairedDevice {
                id: device.id.clone(),
                name: device.name.clone(),
                native: device.kind == DeviceKind::Native,
                control: device.control,
                workspaces: device.workspaces.clone(),
            })
            .collect()
    }

    /// Revoke exactly one pairing. Queued requests and event streams recheck authorization.
    pub(crate) fn revoke_device(&self, id: &str) -> std::io::Result<bool> {
        let mut identity = self.identity();
        if !self.active() {
            return Ok(false);
        }
        let before = identity.devices.len();
        identity.devices.retain(|device| device.id.as_ref() != id);
        if identity.devices.len() == before {
            return Ok(false);
        }
        if let Err(save) = self.persist(&identity) {
            drop(identity);
            // A failed save must not leave this process accepting the old authorization.
            // Also try to remove the saved grants so a restart cannot restore them.
            let cleanup = self.revoke();
            return Err(std::io::Error::other(match cleanup {
                Ok(()) => {
                    format!("Could not save device revocation: {save}. All pairings were cleared.")
                }
                Err(clear) => format!(
                    "Could not save device revocation: {save}. Could not clear saved pairings: {clear}."
                ),
            }));
        }
        drop(identity);
        self.changed();
        Ok(true)
    }
}
