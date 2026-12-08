use super::*;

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
    /// Copy and QR share a single-use ticket; only explicit refresh rotates it.
    pub(crate) fn pairing_link(&self, refresh: bool) -> std::io::Result<PairingLink> {
        let mut identity = self.identity();
        if !self.active() {
            return Err(std::io::Error::other("Web control is stopped."));
        }
        let current_time = now();
        if refresh
            || !identity
                .pair
                .as_ref()
                .is_some_and(|(_, expires)| *expires > current_time)
        {
            identity.pair = Some((secret()?, current_time + PAIR_LIFETIME));
        }
        let (secret, expires) = identity.pair.as_ref().expect("pairing ticket created");
        Ok(PairingLink {
            url: format!("{}/#pair={secret}", self.origin()),
            secret: secret.clone(),
            expires: *expires,
        })
    }

    /// Never creates/renews a ticket. Consumed, replaced, expired and stopped
    /// tickets disappear even if the UI still holds their old matrix.
    pub(crate) fn pairing_remaining(&self, ticket: &PairingLink) -> Option<u64> {
        let identity = self.identity();
        let current_time = now();
        let (secret, expires) = identity.pair.as_ref()?;
        (self.active()
            && *expires > current_time
            && *expires == ticket.expires
            && bool::from(secret.as_bytes().ct_eq(ticket.secret.as_bytes())))
        .then(|| expires - current_time)
    }
}
