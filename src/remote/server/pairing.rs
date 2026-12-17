use super::*;

/// Permissions belong to the secret issued by this host, never to client input.
pub(super) struct Ticket {
    pub(super) secret: String,
    pub(super) expires: u64,
    pub(super) control: bool,
    pub(super) workspaces: WorkspaceScope,
}

/// In-memory only. Deliberately has no Debug/Serialize implementation.
pub(crate) struct PairingLink {
    url: String,
    secret: String,
    expires: u64,
}

impl PairingLink {
    pub(crate) fn url(&self) -> &str {
        &self.url
    }
}

impl Host {
    pub(crate) fn pairing_scope(&self) -> WorkspaceScope {
        self.identity().pairing_scope.clone()
    }

    pub(crate) fn set_pairing_scope(
        &self,
        expected: &WorkspaceScope,
        scope: WorkspaceScope,
    ) -> bool {
        let mut identity = self.identity();
        if !self.active()
            || &identity.pairing_scope != expected
            || expected == &scope
            || !scope.valid()
        {
            return false;
        }
        identity.pairing_scope = scope;
        identity.pair = None;
        true
    }

    pub(crate) fn pairing_control(&self) -> bool {
        self.identity().pairing_control
    }

    /// Host UI only. A changed grant invalidates every previously copied ticket.
    pub(crate) fn set_pairing_control(&self, expected: bool, control: bool) -> bool {
        let mut identity = self.identity();
        if !self.active() || identity.pairing_control != expected || expected == control {
            return false;
        }
        identity.pairing_control = control;
        identity.pair = None;
        true
    }

    /// Copy and QR share a single-use ticket; only explicit refresh rotates it.
    pub(crate) fn pairing_link(&self, refresh: bool) -> std::io::Result<PairingLink> {
        let mut identity = self.identity();
        if !self.active() {
            return Err(std::io::Error::other("Remote access is stopped."));
        }
        if identity.pairing_scope.empty() {
            return Err(std::io::Error::other(conduit::i18n::text(
                "remote.scope_choose_workspace",
            )));
        }
        let current_time = now();
        if refresh
            || !identity
                .pair
                .as_ref()
                .is_some_and(|ticket| ticket.expires > current_time)
        {
            identity.pair = Some(Ticket {
                secret: secret()?,
                expires: current_time + PAIR_LIFETIME,
                control: identity.pairing_control,
                workspaces: identity.pairing_scope.clone(),
            });
        }
        let ticket = identity.pair.as_ref().expect("pairing ticket created");
        Ok(PairingLink {
            url: format!("{}/#pair={}", self.origin(), ticket.secret),
            secret: ticket.secret.clone(),
            expires: ticket.expires,
        })
    }

    /// Never creates/renews a ticket. Consumed, replaced, expired and stopped
    /// tickets disappear even if the UI still holds their old matrix.
    pub(crate) fn pairing_remaining(&self, ticket: &PairingLink) -> Option<u64> {
        let identity = self.identity();
        let current_time = now();
        let current = identity.pair.as_ref()?;
        (self.active()
            && current.expires > current_time
            && current.expires == ticket.expires
            && bool::from(current.secret.as_bytes().ct_eq(ticket.secret.as_bytes())))
        .then(|| current.expires - current_time)
    }
}
