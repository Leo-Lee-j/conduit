//! Outbound network preferences shared by Conduit's HTTP clients and CLI children.
//!
//! Only internet-facing traffic follows these settings. Loopback helpers (OpenCode)
//! and Web remote-control clients keep their direct LAN/Tailscale paths.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::RwLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// Environment variables, then the Windows system proxy (previous behavior).
    #[default]
    System,
    /// Connect directly and hide inherited proxy variables from CLI children.
    Off,
    Manual,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyKind {
    #[default]
    Http,
    Https,
    /// Remote DNS (`socks5h`) so blocked names still resolve through the proxy.
    Socks5,
}

impl ProxyKind {
    pub const ALL: [Self; 3] = [Self::Http, Self::Https, Self::Socks5];

    pub fn scheme(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks5 => "socks5h",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
            Self::Socks5 => "SOCKS5",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxySettings {
    #[serde(default)]
    pub mode: ProxyMode,
    #[serde(default)]
    pub kind: ProxyKind,
    /// `host:port`; IPv6 hosts use brackets.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub password: String,
    /// Comma or whitespace separated hosts: `example.com`, `.corp`, `*.lan`, `*`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub bypass: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSettings {
    #[serde(default)]
    pub proxy: ProxySettings,
}

/// Loopback is never proxied, matching common CLI defaults.
const ALWAYS_BYPASS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];
const PROXY_VARIABLES: [&str; 3] = ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyError {
    MissingServer,
    InvalidServer,
    InvalidPort,
    InvalidCredentials,
    InvalidBypass,
}

impl ProxyError {
    pub fn key(&self) -> &'static str {
        match self {
            Self::MissingServer => "network.proxy.error_missing_server",
            Self::InvalidServer => "network.proxy.error_invalid_server",
            Self::InvalidPort => "network.proxy.error_invalid_port",
            Self::InvalidCredentials => "network.proxy.error_invalid_credentials",
            Self::InvalidBypass => "network.proxy.error_invalid_bypass",
        }
    }
}

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::i18n::text(self.key()))
    }
}

impl std::error::Error for ProxyError {}

impl ProxySettings {
    /// Trimmed copy that passes [`Self::validate`]; manual fields are kept when
    /// another mode is selected so switching back does not lose them.
    pub fn normalized(&self) -> Result<Self, ProxyError> {
        let mut settings = self.clone();
        settings.server = settings.server.trim().to_owned();
        settings.username = settings.username.trim().to_owned();
        settings.bypass = bypass_entries(&settings.bypass)?.join(", ");
        if settings.mode == ProxyMode::Manual {
            settings.proxy_url()?;
        }
        Ok(settings)
    }

    fn server_parts(&self) -> Result<(String, u16), ProxyError> {
        let server = self.server.trim();
        if server.is_empty() {
            return Err(ProxyError::MissingServer);
        }
        let server = server
            .split_once("://")
            .map_or(server, |(_, rest)| rest)
            .trim_end_matches('/');
        if server.contains(['/', '@', '?', '#', ' ']) {
            return Err(ProxyError::InvalidServer);
        }
        let (host, port) = if let Some(rest) = server.strip_prefix('[') {
            let (host, tail) = rest.split_once(']').ok_or(ProxyError::InvalidServer)?;
            host.parse::<std::net::Ipv6Addr>()
                .map_err(|_| ProxyError::InvalidServer)?;
            (format!("[{host}]"), tail.strip_prefix(':'))
        } else {
            match server.rsplit_once(':') {
                Some((host, port)) if !host.contains(':') => (host.to_owned(), Some(port)),
                Some(_) => return Err(ProxyError::InvalidServer),
                None => (server.to_owned(), None),
            }
        };
        if host.is_empty()
            || !host.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '[' | ']' | ':')
            })
        {
            return Err(ProxyError::InvalidServer);
        }
        let port = match port {
            Some(port) => port
                .parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .ok_or(ProxyError::InvalidPort)?,
            None => match self.kind {
                ProxyKind::Http => 80,
                ProxyKind::Https => 443,
                ProxyKind::Socks5 => 1080,
            },
        };
        Ok((host, port))
    }

    /// Full proxy URL including percent-encoded credentials.
    pub fn proxy_url(&self) -> Result<String, ProxyError> {
        let (host, port) = self.server_parts()?;
        let username = self.username.trim();
        if username.is_empty() && !self.password.is_empty() {
            return Err(ProxyError::InvalidCredentials);
        }
        let credentials = if username.is_empty() {
            String::new()
        } else {
            let encode =
                |value: &str| percent_encoding::utf8_percent_encode(value, USERINFO).to_string();
            if self.password.is_empty() {
                format!("{}@", encode(username))
            } else {
                format!("{}:{}@", encode(username), encode(&self.password))
            }
        };
        Ok(format!(
            "{}://{credentials}{host}:{port}",
            self.kind.scheme()
        ))
    }

    /// Display form without credentials.
    pub fn summary(&self) -> Option<String> {
        let (host, port) = self.server_parts().ok()?;
        Some(format!("{} · {host}:{port}", self.kind.label()))
    }

    fn bypass_hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = ALWAYS_BYPASS.iter().map(|h| (*h).to_owned()).collect();
        for entry in bypass_entries(&self.bypass).unwrap_or_default() {
            if !hosts.contains(&entry) {
                hosts.push(entry);
            }
        }
        hosts
    }

    fn ureq_proxy(&self) -> Option<ureq::Proxy> {
        // Shares validation with the CLI environment URL.
        self.proxy_url().ok()?;
        let (host, port) = self.server_parts().ok()?;
        let protocol = match self.kind {
            ProxyKind::Http => ureq::ProxyProtocol::Http,
            ProxyKind::Https => ureq::ProxyProtocol::Https,
            ProxyKind::Socks5 => ureq::ProxyProtocol::Socks5h,
        };
        // The builder percent-encodes credentials itself.
        let mut builder = ureq::Proxy::builder(protocol).host(&host).port(port);
        let username = self.username.trim();
        if !username.is_empty() {
            builder = builder.username(username);
            if !self.password.is_empty() {
                builder = builder.password(&self.password);
            }
        }
        for host in self.bypass_hosts() {
            builder = builder.no_proxy(&host);
        }
        builder.build().ok()
    }
}

/// RFC 3986 userinfo: encode everything outside unreserved characters.
const USERINFO: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

fn bypass_entries(text: &str) -> Result<Vec<String>, ProxyError> {
    let mut entries = Vec::new();
    for entry in text.split([',', ';', ' ', '\n', '\r', '\t']) {
        let entry = entry.trim().to_ascii_lowercase();
        if entry.is_empty() {
            continue;
        }
        let host = entry.trim_start_matches("*.").trim_start_matches('.');
        let valid = entry == "*"
            || (!host.is_empty()
                && host.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '[' | ']')
                }));
        if !valid {
            return Err(ProxyError::InvalidBypass);
        }
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

static ACTIVE: RwLock<Option<ProxySettings>> = RwLock::new(None);

/// Apply settings to later HTTP clients and CLI launches. Invalid manual
/// settings fall back to a direct connection instead of leaking to the system proxy.
pub fn install(settings: &NetworkSettings) {
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = Some(settings.proxy.clone());
}

pub fn active() -> ProxySettings {
    ACTIVE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// `ureq` builder honoring the active proxy preference; use instead of
/// `ureq::Agent::config_builder()` for internet-facing requests.
pub fn agent_config() -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    apply_proxy(ureq::Agent::config_builder(), &active())
}

pub fn apply_proxy(
    builder: ureq::config::ConfigBuilder<ureq::typestate::AgentScope>,
    settings: &ProxySettings,
) -> ureq::config::ConfigBuilder<ureq::typestate::AgentScope> {
    match settings.mode {
        ProxyMode::System => builder,
        ProxyMode::Off => builder.proxy(None),
        ProxyMode::Manual => builder.proxy(settings.ureq_proxy()),
    }
}

/// Adjust a CLI child's environment (keys upper-cased, Windows semantics).
/// Provider overrides are applied afterwards and still win.
pub fn apply_child_environment(environment: &mut BTreeMap<String, (String, String)>) {
    apply_child_environment_with(environment, &active());
}

pub fn apply_child_environment_with(
    environment: &mut BTreeMap<String, (String, String)>,
    settings: &ProxySettings,
) {
    fn set(environment: &mut BTreeMap<String, (String, String)>, key: &str, value: String) {
        environment.insert(key.to_owned(), (key.to_owned(), value));
    }
    match settings.mode {
        ProxyMode::System => {}
        ProxyMode::Off => {
            for key in PROXY_VARIABLES {
                environment.remove(key);
            }
            set(environment, "NO_PROXY", "*".into());
        }
        ProxyMode::Manual => {
            let Ok(url) = settings.proxy_url() else {
                return;
            };
            for key in PROXY_VARIABLES {
                set(environment, key, url.clone());
            }
            set(environment, "NO_PROXY", settings.bypass_hosts().join(","));
        }
    }
}

/// Probe the proxy by issuing a HEAD request through it.
pub fn test(settings: &ProxySettings, target: &str) -> Result<u16, String> {
    let settings = settings.normalized().map_err(|e| e.to_string())?;
    let agent: ureq::Agent = apply_proxy(ureq::Agent::config_builder(), &settings)
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .http_status_as_error(false)
        .build()
        .into();
    agent
        .head(target)
        .call()
        .map(|response| response.status().as_u16())
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manual(kind: ProxyKind, server: &str) -> ProxySettings {
        ProxySettings {
            mode: ProxyMode::Manual,
            kind,
            server: server.into(),
            ..Default::default()
        }
    }

    #[test]
    fn proxy_urls_use_scheme_defaults_and_encode_credentials() {
        assert_eq!(
            manual(ProxyKind::Socks5, "127.0.0.1").proxy_url().unwrap(),
            "socks5h://127.0.0.1:1080"
        );
        assert_eq!(
            manual(ProxyKind::Http, "http://proxy.lan:8080/")
                .proxy_url()
                .unwrap(),
            "http://proxy.lan:8080"
        );
        assert_eq!(
            manual(ProxyKind::Https, "[::1]:8443").proxy_url().unwrap(),
            "https://[::1]:8443"
        );
        let mut auth = manual(ProxyKind::Http, "p:3128");
        auth.username = "a b".into();
        auth.password = "p@ss:w/rd".into();
        assert_eq!(
            auth.proxy_url().unwrap(),
            "http://a%20b:p%40ss%3Aw%2Frd@p:3128"
        );
        assert!(ureq::Proxy::new(&auth.proxy_url().unwrap()).is_ok());
        assert_eq!(auth.summary().unwrap(), "HTTP · p:3128");
    }

    #[test]
    fn invalid_manual_settings_are_rejected() {
        assert_eq!(
            manual(ProxyKind::Http, " ").normalized(),
            Err(ProxyError::MissingServer)
        );
        assert_eq!(
            manual(ProxyKind::Http, "h:0").proxy_url(),
            Err(ProxyError::InvalidPort)
        );
        assert_eq!(
            manual(ProxyKind::Http, "h:x").proxy_url(),
            Err(ProxyError::InvalidPort)
        );
        assert_eq!(
            manual(ProxyKind::Http, "u@h:1").proxy_url(),
            Err(ProxyError::InvalidServer)
        );
        assert_eq!(
            manual(ProxyKind::Http, "::1:80").proxy_url(),
            Err(ProxyError::InvalidServer)
        );
        let mut password_only = manual(ProxyKind::Http, "h:1");
        password_only.password = "x".into();
        assert_eq!(
            password_only.proxy_url(),
            Err(ProxyError::InvalidCredentials)
        );
        let mut bypass = manual(ProxyKind::Http, "h:1");
        bypass.bypass = "ok.com, bad/host".into();
        assert_eq!(bypass.normalized(), Err(ProxyError::InvalidBypass));
        // Manual fields survive while another mode is selected.
        let mut off = manual(ProxyKind::Http, " h:1 ");
        off.mode = ProxyMode::Off;
        off.bypass = "A.com;*.corp  a.com".into();
        let off = off.normalized().unwrap();
        assert_eq!(off.server, "h:1");
        assert_eq!(off.bypass, "a.com, *.corp");
    }

    #[test]
    fn manual_proxy_skips_loopback_and_bypass_hosts() {
        let mut settings = manual(ProxyKind::Socks5, "127.0.0.1:7890");
        settings.bypass = "*.corp".into();
        let proxy = settings.ureq_proxy().unwrap();
        assert_eq!(proxy.protocol(), ureq::ProxyProtocol::Socks5h);
        let uri = |s: &str| s.parse::<ureq::http::Uri>().unwrap();
        assert!(proxy.is_no_proxy(&uri("http://localhost:1/")));
        assert!(proxy.is_no_proxy(&uri("https://git.corp/")));
        assert!(!proxy.is_no_proxy(&uri("https://api.anthropic.com/")));
    }

    #[test]
    fn child_environment_follows_mode() {
        let mut env = BTreeMap::new();
        env.insert(
            "HTTPS_PROXY".into(),
            ("https_proxy".into(), "http://old".into()),
        );
        env.insert("PATH".into(), ("Path".into(), "x".into()));

        let mut system = env.clone();
        apply_child_environment_with(&mut system, &ProxySettings::default());
        assert_eq!(system, env);

        let mut off = env.clone();
        apply_child_environment_with(
            &mut off,
            &ProxySettings {
                mode: ProxyMode::Off,
                ..Default::default()
            },
        );
        assert!(!off.contains_key("HTTPS_PROXY"));
        assert_eq!(off["NO_PROXY"].1, "*");
        assert_eq!(off["PATH"].1, "x");

        let mut on = env.clone();
        let mut settings = manual(ProxyKind::Http, "proxy:3128");
        settings.bypass = "intra.net".into();
        apply_child_environment_with(&mut on, &settings);
        for key in PROXY_VARIABLES {
            assert_eq!(on[key].1, "http://proxy:3128");
        }
        assert_eq!(on["NO_PROXY"].1, "localhost,127.0.0.1,::1,intra.net");

        // An invalid manual configuration never injects a half-built URL.
        let mut broken = env.clone();
        apply_child_environment_with(&mut broken, &manual(ProxyKind::Http, ""));
        assert_eq!(broken, env);
    }

    #[test]
    fn legacy_settings_default_to_system_proxy() {
        let settings: NetworkSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.proxy.mode, ProxyMode::System);
        let json = serde_json::to_string(&NetworkSettings::default()).unwrap();
        assert_eq!(json, r#"{"proxy":{"mode":"system","kind":"http"}}"#);
    }

    #[test]
    fn manual_http_proxy_carries_requests_and_credentials() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let proxy = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut head = Vec::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                head.push(line.trim_end().to_owned());
            }
            (&stream)
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            head
        });
        let mut settings = manual(ProxyKind::Http, &format!("127.0.0.1:{port}"));
        settings.username = "user".into();
        settings.password = "p@ss".into();
        // The fake proxy refuses the tunnel, so the probe fails after CONNECT.
        assert!(test(&settings, "https://example.invalid/").is_err());
        let head = proxy.join().unwrap();
        assert_eq!(head[0], "CONNECT example.invalid:443 HTTP/1.1");
        // base64("user:p@ss")
        assert!(
            head.iter()
                .any(|line| line == "Proxy-Authorization: Basic dXNlcjpwQHNz"),
            "{head:?}"
        );
    }
}
