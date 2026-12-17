//! Client-side connection primitives for controlling another Conduit instance.
//!
//! This module deliberately contains no GPUI state. A connection can therefore be
//! used by the desktop host manager without making the network thread a second
//! owner of sessions or runtime state.

use super::hosts::RemoteHostState;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::HashSet,
    io::Read,
    time::{Duration, Instant},
};
use url::Url;

const API_PATH: &str = "/api/remote/v1";
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

pub(crate) mod commands;
pub(crate) mod events;
pub(crate) mod models;
pub(crate) mod permissions;

struct SyncBudget {
    started: Instant,
    bytes: usize,
    pages: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Transport {
    /// A URL entered by the user. This also covers an SSH local-forward URL.
    Manual,
    Lan,
    Tailscale,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HostConfig {
    pub id: String,
    pub name: String,
    pub origin: String,
    pub transport: Transport,
    /// A reference to an OS credential-store entry, never the token itself.
    pub credential_id: String,
}

#[derive(Debug)]
pub(crate) enum Error {
    InvalidOrigin,
    InvalidResponse,
    ResponseTooLarge,
    Http(u16),
    Network(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidOrigin => f.write_str("The remote host address is invalid."),
            Self::InvalidResponse => f.write_str("The remote host returned an invalid response."),
            Self::ResponseTooLarge => f.write_str("The remote host response is too large."),
            Self::Http(status) => write!(f, "The remote host returned HTTP {status}."),
            Self::Network(message) => write!(f, "Could not connect to the remote host: {message}"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone)]
pub(crate) struct Client {
    config: HostConfig,
    agent: ureq::Agent,
}

impl Client {
    pub(crate) fn new(mut config: HostConfig) -> Result<Self, Error> {
        validate_origin(&config.origin)?;
        config.origin = Url::parse(&config.origin)
            .map_err(|_| Error::InvalidOrigin)?
            .origin()
            .ascii_serialization();
        let agent = agent_config(&config.origin)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(8)))
            .timeout_global(Some(Duration::from_secs(20)))
            .build()
            .into();
        Ok(Self { config, agent })
    }

    #[cfg(test)]
    fn config(&self) -> &HostConfig {
        &self.config
    }

    /// Exchanges a one-use pairing secret. Neither secret nor token is retained.
    pub(crate) fn pair(&self, secret: &str, device_name: &str) -> Result<(String, String), Error> {
        let body = serde_json::json!({
            "secret": secret,
            "device_name": device_name,
            "client": "native",
        });
        let response = self.request("POST", "/auth/pair", "pairing", Some(&body))?;
        let token = response
            .get("token")
            .and_then(Value::as_str)
            .filter(|token| token.len() == 43)
            .ok_or(Error::InvalidResponse)?
            .to_owned();
        let device_id = response
            .get("device_id")
            .and_then(Value::as_str)
            .ok_or(Error::InvalidResponse)?
            .to_owned();
        Ok((device_id, token))
    }

    pub(crate) fn get_json(&self, path: &str, token: &str) -> Result<Value, Error> {
        self.request("GET", path, token, None)
    }

    pub(crate) fn sync_readonly(
        &self,
        token: &str,
        mut state: RemoteHostState,
    ) -> Result<RemoteHostState, Error> {
        let mut budget = SyncBudget {
            started: Instant::now(),
            bytes: 0,
            pages: 0,
        };
        let system = self.get_json("/system", token)?;
        if system["api_version"] != "v1" || system["host_epoch"].as_str().is_none() {
            return Err(Error::InvalidResponse);
        }
        state.apply_system(system);
        state.snapshot.workspaces = self.pages("/workspaces", token, &mut budget)?;
        state.snapshot.sessions.clear();
        let workspaces = state.snapshot.workspaces.clone();
        for workspace in workspaces {
            let id = resource_id(&workspace)?;
            let path = format!("/workspaces/{id}/sessions");
            state
                .snapshot
                .sessions
                .insert(id.to_owned(), self.pages(&path, token, &mut budget)?);
        }
        // Never commit a mixture of two desktop processes after a restart.
        if self.get_json("/system", token)?["host_epoch"].as_str() != state.epoch.as_deref() {
            return Err(Error::InvalidResponse);
        }
        state.status = super::hosts::HostStatus::Ready;
        Ok(state)
    }

    fn pages(&self, path: &str, token: &str, budget: &mut SyncBudget) -> Result<Vec<Value>, Error> {
        let mut items = Vec::new();
        let mut cursor = None;
        let mut seen = HashSet::new();
        let mut ids = HashSet::new();
        for _ in 0..128 {
            if budget.started.elapsed() > Duration::from_secs(30) {
                return Err(Error::Network(
                    "Synchronization timed out. Please retry.".into(),
                ));
            }
            budget.pages += 1;
            if budget.pages > 256 {
                return Err(Error::ResponseTooLarge);
            }
            let url = cursor.map_or_else(
                || path.to_owned(),
                |cursor| {
                    format!(
                        "{path}{}cursor={cursor}",
                        if path.contains('?') { '&' } else { '?' }
                    )
                },
            );
            let page = self.get_json(&url, token)?;
            budget.bytes += page.to_string().len();
            if budget.bytes > MAX_RESPONSE_BYTES {
                return Err(Error::ResponseTooLarge);
            }
            let batch = page["items"].as_array().ok_or(Error::InvalidResponse)?;
            for item in batch {
                // Activity sorting can move a session across pages during a refresh.
                if ids.insert(resource_id(item)?.to_owned()) {
                    items.push(item.clone());
                }
            }
            cursor = page_cursor(&page)?;
            let Some(next) = cursor else { return Ok(items) };
            if batch.is_empty() || !seen.insert(next) {
                return Err(Error::InvalidResponse);
            }
        }
        Err(Error::ResponseTooLarge)
    }

    pub(crate) fn session(&self, id: &str, token: &str) -> Result<Value, Error> {
        validate_id(id)?;
        self.get_json(&format!("/sessions/{id}"), token)
    }

    pub(crate) fn sessions(
        &self,
        workspace: &str,
        archived: bool,
        token: &str,
    ) -> Result<Vec<Value>, Error> {
        validate_id(workspace)?;
        let mut budget = SyncBudget {
            started: Instant::now(),
            bytes: 0,
            pages: 0,
        };
        let items = self.pages(
            &format!("/workspaces/{workspace}/sessions?archived={archived}"),
            token,
            &mut budget,
        )?;
        if items
            .iter()
            .any(|item| item["workspace_id"] != workspace || item["archived"] != archived)
        {
            return Err(Error::InvalidResponse);
        }
        Ok(items)
    }

    pub(crate) fn metadata(&self, id: &str, token: &str) -> Result<Value, Error> {
        validate_id(id)?;
        let value = self.get_json(&format!("/sessions/{id}/metadata"), token)?;
        if value["session_id"] != id
            || value["version"]
                .as_str()
                .is_none_or(|version| !(3..=128).contains(&version.len()))
            || value["title"]
                .as_str()
                .is_none_or(|title| title.len() > 512)
            || !value["pinned"].is_boolean()
            || !value["archived"].is_boolean()
        {
            return Err(Error::InvalidResponse);
        }
        Ok(value)
    }

    pub(crate) fn messages(
        &self,
        id: &str,
        token: &str,
        before: Option<usize>,
        full: bool,
    ) -> Result<Value, Error> {
        validate_id(id)?;
        // Older hosts reject unknown query fields; callers send `full` only
        // after the host declares `transcript.version = 1`.
        let mode = if full {
            "tools=true&full=true"
        } else {
            "tools=true"
        };
        let path = before.map_or_else(
            || format!("/sessions/{id}/messages?{mode}"),
            |before| format!("/sessions/{id}/messages?{mode}&cursor={before}"),
        );
        let page = self.get_json(&path, token)?;
        if !page["items"].is_array()
            || !matches!(
                page["transcript_state"].as_str(),
                Some("ready" | "loading" | "failed")
            )
        {
            return Err(Error::InvalidResponse);
        }
        page_cursor(&page)?;
        Ok(page)
    }

    pub(crate) fn tool_diff(
        &self,
        id: &str,
        token: &str,
        epoch: &str,
        message: &str,
        revision: &str,
    ) -> Result<super::diff::Snapshot, Error> {
        validate_id(id)?;
        if message.is_empty()
            || message.len() > 1024
            || epoch.len() > 128
            || revision.len() != 64
            || !revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(Error::InvalidResponse);
        }
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("message", message)
            .append_pair("revision", revision)
            .append_pair("epoch", epoch)
            .finish();
        let value = self.get_json(&format!("/sessions/{id}/diff?{query}"), token)?;
        let snapshot: super::diff::Snapshot =
            serde_json::from_value(value).map_err(|_| Error::InvalidResponse)?;
        if !snapshot.valid(epoch, id, message, revision) {
            return Err(Error::InvalidResponse);
        }
        Ok(snapshot)
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Option<&Value>,
    ) -> Result<Value, Error> {
        self.request_with_headers(method, path, token, body, &[])
    }

    fn request_with_headers(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Option<&Value>,
        headers: &[(&str, String)],
    ) -> Result<Value, Error> {
        if !path.starts_with('/')
            || path.split('?').next().unwrap_or_default().contains("..")
            || path.contains('#')
            || token.is_empty()
        {
            return Err(Error::InvalidOrigin);
        }
        let url = format!("{}{}{}", self.config.origin, API_PATH, path);
        let auth = format!("Bearer {token}");
        let response = match (method, body) {
            ("GET", None) => self
                .agent
                .get(&url)
                .header("Authorization", &auth)
                .header("Accept", "application/json")
                .header("User-Agent", concat!("Conduit/", env!("CARGO_PKG_VERSION")))
                .call()
                .map_err(network_error)?,
            ("POST" | "PATCH", Some(body)) => {
                let request = if method == "PATCH" {
                    self.agent.patch(&url)
                } else {
                    self.agent.post(&url)
                };
                let mut request = request
                    .header("Content-Type", "application/json")
                    .header("Authorization", &auth)
                    .header("Accept", "application/json")
                    .header("User-Agent", concat!("Conduit/", env!("CARGO_PKG_VERSION")));
                for (name, value) in headers {
                    request = request.header(*name, value);
                }
                request.send(body.to_string()).map_err(network_error)?
            }
            _ => return Err(Error::InvalidResponse),
        };
        if !response.status().is_success() {
            return Err(Error::Http(response.status().into()));
        }
        let mut bytes = Vec::new();
        response
            .into_body()
            .as_reader()
            .take((MAX_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| Error::Network(error.to_string()))?;
        if bytes.len() > MAX_RESPONSE_BYTES {
            return Err(Error::ResponseTooLarge);
        }
        serde_json::from_slice(&bytes).map_err(|_| Error::InvalidResponse)
    }
}

pub(crate) fn page_cursor(page: &Value) -> Result<Option<usize>, Error> {
    match page.get("next_cursor") {
        Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => value.parse().map(Some).map_err(|_| Error::InvalidResponse),
        _ => Err(Error::InvalidResponse),
    }
}

fn validate_id(id: &str) -> Result<(), Error> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(Error::InvalidResponse);
    }
    Ok(())
}

fn resource_id(item: &Value) -> Result<&str, Error> {
    let id = item["id"].as_str().ok_or(Error::InvalidResponse)?;
    validate_id(id)?;
    Ok(id)
}

/// The secret stays in memory; only the normalized origin can enter a profile.
pub(crate) fn pairing_link(link: &str) -> Result<(String, String), Error> {
    let mut url = Url::parse(link.trim()).map_err(|_| Error::InvalidOrigin)?;
    let secret = url
        .fragment()
        .and_then(|fragment| fragment.strip_prefix("pair="))
        .filter(|value| {
            value.len() == 43
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        .ok_or(Error::InvalidOrigin)?
        .to_owned();
    url.set_fragment(None);
    validate_origin(url.as_str())?;
    Ok((url.origin().ascii_serialization(), secret))
}

/// A stream cut right after connecting is almost always a proxy or VPN
/// (for example Clash TUN mode) that cannot reach the remote host.
pub(crate) fn network_error(error: ureq::Error) -> Error {
    let interrupted = matches!(
        &error,
        ureq::Error::Io(io) if matches!(
            io.kind(),
            std::io::ErrorKind::UnexpectedEof
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
        )
    );
    let mut message = error.to_string();
    if interrupted {
        message.push(' ');
        message.push_str(&conduit::i18n::text(
            "remote_desktop.connection_interrupted_hint",
        ));
    }
    Error::Network(message)
}

/// Tailnet, LAN and loopback hosts are never sent through a proxy: a system
/// proxy (Clash, corporate PAC, ...) cannot reach them and closes the stream,
/// surfacing as `io: unexpected end of file`. Other origins (for example a
/// public reverse tunnel) follow the network proxy preference.
pub(crate) fn agent_config(
    origin: &str,
) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    if direct_origin(origin) {
        ureq::Agent::config_builder().proxy(None)
    } else {
        conduit::network::agent_config()
    }
}

fn direct_origin(origin: &str) -> bool {
    let Some(host) = Url::parse(origin)
        .ok()
        .and_then(|url| url.host().map(|h| h.to_owned()))
    else {
        return false;
    };
    match host {
        url::Host::Domain(domain) => {
            let domain = domain.trim_end_matches('.').to_ascii_lowercase();
            domain == "localhost"
                || domain.ends_with(".ts.net")
                || domain.ends_with(".local")
                || domain.ends_with(".lan")
                || !domain.contains('.')
        }
        url::Host::Ipv4(ip) => {
            let [a, b, ..] = ip.octets();
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                // Tailscale CGNAT range 100.64.0.0/10.
                || (a == 100 && (64..128).contains(&b))
        }
        url::Host::Ipv6(ip) => {
            let first = ip.segments()[0];
            ip.is_loopback()
                // Unique local (incl. Tailscale fd7a:115c:a1e0::/48) and link-local.
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
        }
    }
}

fn validate_origin(origin: &str) -> Result<(), Error> {
    let url = Url::parse(origin).map_err(|_| Error::InvalidOrigin)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
    {
        return Err(Error::InvalidOrigin);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_connections_mention_proxy_rules() {
        let _locale = crate::test_support::chinese();
        let eof = std::io::Error::from(std::io::ErrorKind::UnexpectedEof);
        let message = network_error(ureq::Error::Io(eof)).to_string();
        assert!(message.contains("unexpected end of file"), "{message}");
        assert!(message.contains("ts.net"), "{message}");
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        assert!(
            !network_error(ureq::Error::Io(refused))
                .to_string()
                .contains("ts.net")
        );
    }

    #[test]
    fn tailnet_and_lan_origins_bypass_proxies() {
        for origin in [
            "https://gztd-03-02767.tail5fcafb.ts.net/",
            "http://100.101.102.103:47831/",
            "http://192.168.10.12:47831/",
            "http://10.0.0.2:47831/",
            "http://127.0.0.1:47831/",
            "http://[fd7a:115c:a1e0::1]:47831/",
            "http://desktop:47831/",
        ] {
            assert!(direct_origin(origin), "{origin}");
        }
        for origin in [
            "https://remote.example.com/",
            "http://8.8.8.8/",
            "http://100.128.0.1/",
        ] {
            assert!(!direct_origin(origin), "{origin}");
        }
    }

    fn config(origin: &str) -> HostConfig {
        HostConfig {
            id: "host-1".into(),
            name: "Work PC".into(),
            origin: origin.into(),
            transport: Transport::Manual,
            credential_id: "conduit.remote.host-1".into(),
        }
    }

    #[test]
    fn accepts_manual_lan_tailscale_and_forwarded_origins() {
        for origin in [
            "http://192.168.1.10:47831",
            "https://work.example.ts.net",
            "http://127.0.0.1:47831",
        ] {
            assert!(Client::new(config(origin)).is_ok());
        }
    }

    #[test]
    fn rejects_credentials_and_non_origin_paths() {
        for origin in [
            "https://user:password@work.example.ts.net",
            "https://work.example.ts.net/api",
            "https://work.example.ts.net/?token=secret",
            "file:///tmp/conduit",
        ] {
            assert!(matches!(
                Client::new(config(origin)),
                Err(Error::InvalidOrigin)
            ));
        }
    }

    #[test]
    fn pairing_links_strip_secrets_and_reject_ambiguous_addresses() {
        let secret = "a".repeat(43);
        let (origin, parsed) =
            pairing_link(&format!(" https://desk.example.ts.net/#pair={secret} ")).unwrap();
        assert_eq!(origin, "https://desk.example.ts.net");
        assert_eq!(parsed, secret);
        for link in [
            format!("https://desk.test/api#pair={secret}"),
            format!("https://u:p@desk.test/#pair={secret}"),
            format!("https://desk.test/?q=1#pair={secret}"),
            "https://desk.test/#pair=short".into(),
        ] {
            assert!(pairing_link(&link).is_err());
        }
        assert_eq!(
            Client::new(config("http://127.0.0.1:47831/"))
                .unwrap()
                .config()
                .origin,
            "http://127.0.0.1:47831"
        );
    }
}
