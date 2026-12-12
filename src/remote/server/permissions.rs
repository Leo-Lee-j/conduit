use super::*;

pub(super) fn read_only() -> Fault {
    Fault::new(
        403,
        "read_only",
        "This device has read-only access. Ask the host to allow control.",
    )
}

pub(super) fn configure_denied() -> Fault {
    Fault::new(
        403,
        "configure_denied",
        "This device cannot change desktop preferences. Ask the host to allow configuration.",
    )
}

impl Host {
    pub(crate) fn device_scope(&self, id: &str) -> Option<WorkspaceScope> {
        let identity = self.identity();
        self.active()
            .then(|| {
                identity
                    .devices
                    .iter()
                    .find(|d| d.id.as_ref() == id && d.expires > now())
                    .map(|d| d.workspaces.clone())
            })
            .flatten()
    }

    pub(crate) fn device_control(&self, id: &str) -> Option<bool> {
        let identity = self.identity();
        if !self.active() {
            return None;
        }
        identity
            .devices
            .iter()
            .find(|device| device.id.as_ref() == id && device.expires > now())
            .map(|device| device.control)
    }

    pub(crate) fn device_configure(&self, id: &str) -> Option<bool> {
        let identity = self.identity();
        self.active()
            .then(|| {
                identity
                    .devices
                    .iter()
                    .find(|device| device.id.as_ref() == id && device.expires > now())
                    .map(|device| device.configure)
            })
            .flatten()
    }

    /// Host UI only. A stale control must not overwrite a newer permission.
    pub(crate) fn set_device_control(
        &self,
        id: &str,
        expected: bool,
        control: bool,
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
        if device.control != expected || device.control == control {
            return Ok(false);
        }
        device.control = control;
        if !control {
            // A later upgrade must never resurrect commands queued under an old grant.
            for op in identity
                .operations
                .values_mut()
                .filter(|op| op.device.as_ref() == id && !op.configure && op.state == "queued")
            {
                op.state = "failed";
                op.error = Some(read_only());
                op.updated = now();
            }
        }
        if let Err(save) = self.persist(&identity) {
            drop(identity);
            let cleanup = self.revoke();
            return Err(std::io::Error::other(match cleanup {
                Ok(()) => {
                    format!("Could not save device permission: {save}. All pairings were cleared.")
                }
                Err(clear) => format!(
                    "Could not save device permission: {save}. Could not clear saved pairings: {clear}."
                ),
            }));
        }
        drop(identity);
        self.changed();
        Ok(true)
    }

    pub(crate) fn fail_queued(&self, id: &str, error: Fault) {
        let mut identity = self.identity();
        if let Some(op) = identity
            .operations
            .get_mut(id)
            .filter(|op| op.state == "queued")
        {
            op.state = "failed";
            op.error = Some(error);
            op.updated = now();
            drop(identity);
            self.changed();
        }
    }
}
