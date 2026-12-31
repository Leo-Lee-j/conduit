use super::*;

/// Public pairing metadata for the host UI. Never includes credentials or CSRF tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PairedDevice {
    pub id: Arc<str>,
    pub name: String,
    pub native: bool,
    pub control: bool,
    pub configure: bool,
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
                configure: device.configure,
                workspaces: device.workspaces.clone(),
            })
            .collect()
    }

    pub(crate) fn set_device_configure(
        &self,
        id: &str,
        expected: bool,
        configure: bool,
    ) -> std::io::Result<bool> {
        let mut identity = self.identity();
        if !self.active() {
            return Ok(false);
        }
        let Some(device) = identity
            .devices
            .iter_mut()
            .find(|device| device.id.as_ref() == id && device.expires > now())
        else {
            return Ok(false);
        };
        if device.configure != expected || device.configure == configure {
            return Ok(false);
        }
        device.configure = configure;
        if !configure {
            for op in identity
                .operations
                .values_mut()
                .filter(|op| op.device.as_ref() == id && op.configure && op.state == "queued")
            {
                op.state = "failed";
                op.error = Some(super::permissions::configure_denied());
                op.updated = now();
            }
        }
        if let Err(save) = self.persist(&identity) {
            drop(identity);
            let cleanup = self.revoke();
            return Err(std::io::Error::other(match cleanup {
                Ok(()) => format!(
                    "Could not save device configuration permission: {save}. All pairings were cleared."
                ),
                Err(clear) => format!(
                    "Could not save device configuration permission: {save}. Could not clear saved pairings: {clear}."
                ),
            }));
        }
        drop(identity);
        self.changed();
        Ok(true)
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

    /// Replace exactly one workspace grant when the host UI still shows the expected grant.
    pub(crate) fn set_device_scope(
        &self,
        id: &str,
        expected: &WorkspaceScope,
        scope: WorkspaceScope,
    ) -> std::io::Result<bool> {
        let mut identity = self.identity();
        if !self.active() {
            return Ok(false);
        }
        let Some(device) = identity
            .devices
            .iter_mut()
            .find(|device| device.id.as_ref() == id && device.expires > now())
        else {
            return Ok(false);
        };
        if &device.workspaces != expected
            || device.workspaces == scope
            || !scope.valid()
            || scope.empty()
        {
            return Ok(false);
        }
        device.workspaces = scope;
        if let Err(save) = self.persist(&identity) {
            drop(identity);
            let cleanup = self.revoke();
            return Err(std::io::Error::other(match cleanup {
                Ok(()) => {
                    format!(
                        "Could not save device workspace scope: {save}. All pairings were cleared."
                    )
                }
                Err(clear) => format!(
                    "Could not save device workspace scope: {save}. Could not clear saved pairings: {clear}."
                ),
            }));
        }
        drop(identity);
        self.changed();
        Ok(true)
    }
}
