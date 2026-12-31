use super::*;
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, Query, Request as HttpRequest, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{
        IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, TcpListener, UdpSocket},
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

const PAIR_LIFETIME: u64 = 300;
/// Idle lifetime; each use renews the browser cookie and the saved authorization.
const DEVICE_LIFETIME: u64 = 30 * 24 * 3600;
/// Avoid rewriting the access file on every request.
const RENEW_INTERVAL: u64 = 24 * 3600;
const REQUEST_LIFETIME: u64 = 600;
const MAX_OPERATIONS: usize = 256;
const MAX_EVENT_STREAMS_PER_DEVICE: usize = 4;
const MAX_EVENT_STREAMS_GLOBAL: usize = 16;
// Test hosts must not compete with running desktop instances for their port.
const LISTEN_PORT: u16 = if cfg!(test) { 0 } else { PORT };

#[derive(Clone)]
pub(crate) struct Host(Arc<Shared>);

mod devices;
pub(crate) use devices::PairedDevice;
mod pairing;
pub(crate) use pairing::PairingLink;
mod permissions;
use super::scope::WorkspaceScope;

struct Shared {
    origin: String,
    authority: String,
    cookie: &'static str,
    secure: bool,
    epoch: String,
    fingerprint_key: String,
    /// Present only for the Tailscale HTTPS origin, whose address is stable across restarts.
    access: Option<PathBuf>,
    identity: Mutex<Identity>,
    requests: async_channel::Sender<Request>,
    revision: watch::Sender<u64>,
    /// Replies being generated, by session. Each entry is a bounded full
    /// replacement, so a reconnecting page never has to stitch deltas.
    live: watch::Sender<HashMap<u64, Live>>,
    live_version: std::sync::atomic::AtomicU64,
    shutdown: watch::Sender<bool>,
    discovery: Option<super::discovery::Responder>,
    api_slots: Arc<Semaphore>,
    event_global_slots: Arc<Semaphore>,
    event_device_slots: Arc<Mutex<HashMap<Arc<str>, usize>>>,
}

/// The assistant reply a running session is currently generating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LiveMessage {
    pub(crate) workspace: String,
    pub(crate) id: String,
    pub(crate) run: String,
    pub(crate) text: String,
    pub(crate) truncated: bool,
}

#[derive(Clone)]
struct Live {
    version: u64,
    message: LiveMessage,
}

struct Identity {
    pair: Option<pairing::Ticket>,
    pairing_control: bool,
    pairing_scope: WorkspaceScope,
    next_pair_attempt: Option<std::time::Instant>,
    devices: Vec<Device>,
    operations: HashMap<String, Operation>,
}

#[derive(Clone)]
struct Device {
    kind: DeviceKind,
    id: Arc<str>,
    cookie_hash: [u8; 32],
    csrf: String,
    name: String,
    expires: u64,
    control: bool,
    configure: bool,
    workspaces: WorkspaceScope,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeviceKind {
    Browser,
    Native,
}

impl DeviceKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::Native => "native",
        }
    }
}

struct Operation {
    device: Arc<str>,
    fingerprint: [u8; 32],
    expires: u64,
    created: u64,
    updated: u64,
    state: &'static str,
    configure: bool,
    result: Option<Value>,
    error: Option<Fault>,
}

impl Host {
    pub(crate) fn start(
        origin: &str,
        access: Option<PathBuf>,
    ) -> std::io::Result<(Self, async_channel::Receiver<Request>)> {
        Self::bind(origin, LISTEN_PORT, access)
    }

    pub(crate) fn start_lan() -> std::io::Result<(Self, async_channel::Receiver<Request>)> {
        let address = lan_ipv4()?;
        Self::bind_lan_with_discovery(address, LISTEN_PORT, true)
    }

    #[cfg(test)]
    fn bind_lan(
        address: Ipv4Addr,
        port: u16,
    ) -> std::io::Result<(Self, async_channel::Receiver<Request>)> {
        Self::bind_lan_with_discovery(address, port, false)
    }

    fn bind_lan_with_discovery(
        address: Ipv4Addr,
        port: u16,
        discovery: bool,
    ) -> std::io::Result<(Self, async_channel::Receiver<Request>)> {
        if !address.is_private() {
            return Err(std::io::Error::other("Choose a private IPv4 address."));
        }
        let listener = TcpListener::bind((address, port))?;
        let origin = format!("http://{address}:{}", listener.local_addr()?.port());
        Self::launch_with_discovery(listener, &origin, false, None, discovery)
    }

    fn bind(
        origin: &str,
        port: u16,
        access: Option<PathBuf>,
    ) -> std::io::Result<(Self, async_channel::Receiver<Request>)> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let local_origin = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let origin = if origin.is_empty() {
            &local_origin
        } else {
            origin
        };
        let url = url::Url::parse(origin)
            .map_err(|_| std::io::Error::other("Enter a Tailscale HTTPS origin."))?;
        let secure = url.scheme() == "https"
            && url
                .domain()
                .is_some_and(|domain| domain.ends_with(".ts.net"));
        let normalized = url.origin().ascii_serialization();
        if (!secure && normalized != local_origin) || origin.trim_end_matches('/') != normalized {
            return Err(std::io::Error::other(
                "Use the exact Tailscale Serve HTTPS address or leave it empty for local preview.",
            ));
        }
        Self::launch(listener, &normalized, secure, access.filter(|_| secure))
    }

    fn launch(
        listener: TcpListener,
        origin: &str,
        secure: bool,
        access: Option<PathBuf>,
    ) -> std::io::Result<(Self, async_channel::Receiver<Request>)> {
        Self::launch_with_discovery(listener, origin, secure, access, false)
    }

    fn launch_with_discovery(
        listener: TcpListener,
        origin: &str,
        secure: bool,
        access: Option<PathBuf>,
        discovery_enabled: bool,
    ) -> std::io::Result<(Self, async_channel::Receiver<Request>)> {
        let discovery = if discovery_enabled {
            let address = listener.local_addr()?;
            let std::net::SocketAddr::V4(address) = address else {
                return Err(std::io::Error::other("LAN discovery requires IPv4."));
            };
            Some(super::discovery::Responder::start(
                *address.ip(),
                address.port(),
            )?)
        } else {
            None
        };
        listener.set_nonblocking(true)?;
        // Restore before serving; a failed save keeps Web control off rather than
        // serving an authorization that the next restart could not revoke.
        let devices = match &access {
            Some(path) => {
                let devices = restore(path, origin)?;
                let mut saved = super::access::Access::new(origin);
                saved.devices = devices.iter().map(saved_device).collect();
                super::access::save(path, &saved).map_err(|error| {
                    std::io::Error::other(format!("Could not save remote access settings: {error}"))
                })?;
                devices
            }
            None => Vec::new(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (requests, receiver) = async_channel::bounded(32);
        let (revision, _) = watch::channel(0);
        let (live, _) = watch::channel(HashMap::new());
        let (shutdown, _) = watch::channel(false);
        let host = Self(Arc::new(Shared {
            authority: origin.split_once("://").unwrap().1.into(),
            origin: origin.to_owned(),
            cookie: if secure {
                "__Host-conduit_remote"
            } else {
                "conduit_remote_preview"
            },
            secure,
            epoch: secret()?,
            fingerprint_key: secret()?,
            access,
            identity: Mutex::new(Identity {
                pair: None,
                pairing_control: true,
                pairing_scope: WorkspaceScope::All {},
                next_pair_attempt: None,
                devices,
                operations: HashMap::new(),
            }),
            requests,
            revision,
            live,
            live_version: std::sync::atomic::AtomicU64::new(0),
            shutdown,
            api_slots: Arc::new(Semaphore::new(32)),
            event_global_slots: Arc::new(Semaphore::new(MAX_EVENT_STREAMS_GLOBAL)),
            event_device_slots: Arc::new(Mutex::new(HashMap::new())),
            discovery,
        }));
        let service = host.clone();
        std::thread::Builder::new()
            .name("conduit-remote".into())
            .spawn(move || {
                runtime.block_on(async {
                    if let Ok(listener) = tokio::net::TcpListener::from_std(listener) {
                        let mut shutdown = service.0.shutdown.subscribe();
                        let server = std::future::IntoFuture::into_future(axum::serve(
                            listener,
                            router(service.clone()),
                        ));
                        // Dropping the runtime also closes idle sockets and any stalled response.
                        let _ = futures_util::future::select(
                            Box::pin(server),
                            Box::pin(shutdown.wait_for(|stop| *stop)),
                        )
                        .await;
                    }
                    service.stop();
                });
            })?;
        Ok((host, receiver))
    }

    fn identity(&self) -> MutexGuard<'_, Identity> {
        self.0
            .identity
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn origin(&self) -> &str {
        &self.0.origin
    }
    pub(crate) fn epoch(&self) -> &str {
        &self.0.epoch
    }
    pub(crate) fn active(&self) -> bool {
        !*self.0.shutdown.borrow()
    }

    fn event_permits(
        &self,
        device: &Arc<str>,
    ) -> Result<(OwnedSemaphorePermit, EventDevicePermit), Fault> {
        let global = self
            .0
            .event_global_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| limit())?;
        let mut slots = self
            .0
            .event_device_slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let active = slots.entry(device.clone()).or_default();
        if *active >= MAX_EVENT_STREAMS_PER_DEVICE {
            return Err(limit());
        }
        *active += 1;
        drop(slots);
        let device_permit = EventDevicePermit {
            slots: self.0.event_device_slots.clone(),
            device: device.clone(),
        };
        Ok((global, device_permit))
    }

    pub(crate) fn stop(&self) {
        self.0.shutdown.send_replace(true);
        self.0.requests.close();
        if let Some(discovery) = &self.0.discovery {
            discovery.stop();
        }
        let mut identity = self.identity();
        identity.devices.clear();
        identity.pair = None;
        drop(identity);
        self.changed();
    }

    /// Stops serving and forgets all paired devices, including saved authorization.
    pub(crate) fn revoke(&self) -> std::io::Result<()> {
        self.stop();
        match &self.0.access {
            Some(path) => super::access::clear(path),
            None => Ok(()),
        }
    }

    fn persist(&self, identity: &Identity) -> std::io::Result<()> {
        let Some(path) = &self.0.access else {
            return Ok(());
        };
        let mut access = super::access::Access::new(&self.0.origin);
        access.devices = identity.devices.iter().map(saved_device).collect();
        super::access::save(path, &access)
    }

    pub(crate) fn link(&self) -> std::io::Result<String> {
        Ok(self.pairing_link(false)?.url().to_owned())
    }

    pub(crate) fn changed(&self) {
        self.0
            .revision
            .send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    /// Replace the set of replies being generated; only changed sessions wake subscribers.
    pub(crate) fn publish_live(&self, current: HashMap<u64, LiveMessage>) {
        let shared = &self.0;
        shared.live.send_if_modified(|live| {
            let before = live.len();
            live.retain(|id, _| current.contains_key(id));
            let mut changed = live.len() != before;
            for (id, message) in current {
                if live.get(&id).is_some_and(|entry| entry.message == message) {
                    continue;
                }
                // A process-wide counter keeps versions unique if a session restarts streaming.
                let version = shared
                    .live_version
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
                    + 1;
                live.insert(id, Live { version, message });
                changed = true;
            }
            changed
        });
    }

    pub(crate) fn authorized(&self, device: &str) -> bool {
        self.active()
            && self
                .identity()
                .devices
                .iter()
                .any(|current| current.id.as_ref() == device && current.expires > now())
    }

    pub(crate) fn can_apply(&self, device: &str, operation: &str) -> bool {
        let identity = self.identity();
        let Some(op) = identity.operations.get(operation) else {
            return false;
        };
        self.active()
            && identity.devices.iter().any(|current| {
                current.id.as_ref() == device
                    && current.expires > now()
                    && if op.configure {
                        current.configure
                    } else {
                        current.control
                    }
            })
            && op.device.as_ref() == device
            && op.expires > now()
            && op.state == "queued"
    }

    pub(crate) fn saving(&self, id: &str, result: Value) {
        self.update(id, "saving", Some(result), None);
    }

    pub(crate) fn complete(&self, id: &str, reply: Reply) {
        match reply {
            Ok(result) => self.update(id, "succeeded", Some(result), None),
            Err(error) => self.update(id, "failed", None, Some(error)),
        }
    }

    fn update(&self, id: &str, state: &'static str, result: Option<Value>, error: Option<Fault>) {
        if let Some(op) = self.identity().operations.get_mut(id) {
            op.state = state;
            op.result = result;
            op.error = error;
            op.updated = now();
        }
        self.changed();
    }
}

struct EventDevicePermit {
    slots: Arc<Mutex<HashMap<Arc<str>, usize>>>,
    device: Arc<str>,
}

impl Drop for EventDevicePermit {
    fn drop(&mut self) {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(active) = slots.get_mut(&self.device) {
            *active -= 1;
            if *active == 0 {
                slots.remove(&self.device);
            }
        }
    }
}

fn lan_ipv4() -> std::io::Result<Ipv4Addr> {
    let route = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    // UDP connect selects the system route without sending a packet.
    route
        .connect((Ipv4Addr::new(192, 0, 2, 1), 9))
        .map_err(|_| {
            std::io::Error::other(
                "Connect this computer to a private Wi-Fi or Ethernet network, then try again.",
            )
        })?;
    match route.local_addr()?.ip() {
        std::net::IpAddr::V4(address) if address.is_private() => Ok(address),
        _ => Err(std::io::Error::other(
            "Connect this computer to a private Wi-Fi or Ethernet network, then try again.",
        )),
    }
}

fn saved_device(device: &Device) -> super::access::SavedDevice {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    super::access::SavedDevice {
        kind: device.kind.as_str().into(),
        id: device.id.to_string(),
        cookie_hash: URL_SAFE_NO_PAD.encode(device.cookie_hash),
        name: device.name.clone(),
        last_seen: device.expires.saturating_sub(DEVICE_LIFETIME),
        control: device.control,
        configure: device.configure,
        workspaces: device.workspaces.clone(),
    }
}

fn restore(path: &std::path::Path, origin: &str) -> std::io::Result<Vec<Device>> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let Some(access) = super::access::load(path).filter(|access| access.origin == origin) else {
        return Ok(Vec::new());
    };
    access
        .devices
        .into_iter()
        .filter_map(|saved| {
            let expires = saved.last_seen.saturating_add(DEVICE_LIFETIME);
            let hash = URL_SAFE_NO_PAD
                .decode(&saved.cookie_hash)
                .ok()
                .and_then(|hash| <[u8; 32]>::try_from(hash).ok());
            let cookie_hash = hash.filter(|_| expires > now())?;
            let kind = match saved.kind.as_str() {
                "native" => DeviceKind::Native,
                "browser" => DeviceKind::Browser,
                _ => return None,
            };
            Some(Ok(Device {
                kind,
                id: Arc::from(saved.id),
                cookie_hash,
                csrf: secret().ok()?,
                name: saved.name,
                expires,
                control: saved.control,
                configure: saved.configure,
                workspaces: saved.workspaces,
            }))
        })
        .collect()
}

impl IntoResponse for Fault {
    fn into_response(self) -> Response {
        (StatusCode::from_u16(self.http_status).unwrap(), Json(self)).into_response()
    }
}

fn unauthorized() -> Fault {
    Fault::new(401, "unauthorized", "Pair this browser from the desktop.")
}
fn invalid() -> Fault {
    Fault::new(
        400,
        "invalid_request",
        "Check the request fields and try again.",
    )
}
fn forbidden() -> Fault {
    Fault::new(
        403,
        "forbidden",
        "This request must come from the paired page.",
    )
}
fn limit() -> Fault {
    Fault::new(
        429,
        "rate_limited",
        "Too many requests. Try again in a moment.",
    )
}

fn router(host: Host) -> Router {
    let api = Router::new()
        .route("/auth/pair", post(pair))
        .route("/auth/session", get(auth_session))
        .route("/auth/logout", post(logout))
        .route("/system", get(system))
        .route("/catalog", get(catalog))
        .route("/settings", get(settings).patch(patch_settings))
        .route(
            "/settings/defaults/{engine}",
            get(session_defaults).patch(patch_session_defaults),
        )
        .route("/providers", get(providers).post(create_provider))
        .route(
            "/providers/{provider_id}",
            get(provider).patch(patch_provider).delete(delete_provider),
        )
        .route("/workspaces", get(workspaces))
        .route("/workspaces/{workspace}/sessions", get(sessions))
        .route("/sessions", post(create))
        .route("/sessions/{session}", get(session))
        .route(
            "/sessions/{session}/models",
            get(models).patch(select_model),
        )
        .route(
            "/sessions/{session}/permission",
            get(permission).patch(select_permission),
        )
        .route(
            "/sessions/{session}/metadata",
            get(metadata).patch(patch_metadata),
        )
        .route("/sessions/{session}/messages", get(messages))
        .route("/sessions/{session}/diff", get(tool_diff))
        .route("/sessions/{session}/approvals", get(approvals))
        .route("/sessions/{session}/runs", post(send))
        .route("/sessions/{session}/runs/{run}/cancel", post(cancel))
        .route(
            "/sessions/{session}/runs/{run}/approvals/{ticket}",
            post(approval),
        )
        .route("/operations/{id}", get(operation))
        .route("/events", get(events))
        .layer(DefaultBodyLimit::max(MAX_TEXT * 6 + 1024))
        .layer(middleware::from_fn_with_state(host.clone(), bounded_api));
    Router::new()
        .route(
            "/",
            get(|| async { axum::response::Html(include_str!("../../web/remote/index.html")) }),
        )
        .route(
            "/app.js",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../../web/remote/app.js"),
                )
            }),
        )
        .route(
            "/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../../web/remote/app.css"),
                )
            }),
        )
        .route(
            "/manifest.webmanifest",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/manifest+json")],
                    include_str!("../../web/remote/manifest.webmanifest"),
                )
            }),
        )
        .route("/service-worker.js", get(service_worker))
        .route(
            "/icon.png",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "image/png")],
                    &include_bytes!("../../assets/app-icons/Square150x150Logo.png")[..],
                )
            }),
        )
        .nest("/api/remote/v1", api)
        .fallback(|| async { Fault::missing() })
        .layer(middleware::from_fn_with_state(host.clone(), same_origin))
        .with_state(host)
}

async fn service_worker() -> impl IntoResponse {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::CACHE_CONTROL, "no-store"),
            (
                header::HeaderName::from_static("service-worker-allowed"),
                "/",
            ),
        ],
        include_str!("../../web/remote/service-worker.js"),
    )
}

fn header_text<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    headers.get(key)?.to_str().ok()
}

async fn same_origin(State(host): State<Host>, request: HttpRequest, next: Next) -> Response {
    let headers = request.headers();
    let authority = header_text(headers, "host");
    let is_funnel = headers.contains_key("tailscale-funnel-request");
    let identity_verified = !host.0.secure
        || header_text(headers, "tailscale-user-login").is_some_and(|login| !login.is_empty());
    let same_authority = authority == Some(host.0.authority.as_str());
    let local_authority = host.0.secure
        && authority == Some(format!("127.0.0.1:{PORT}").as_str())
        && header_text(headers, "x-forwarded-host") == Some(host.0.authority.as_str())
        && header_text(headers, "x-forwarded-proto") == Some("https");
    let native_request = header_text(headers, "authorization").is_some()
        && !headers.contains_key(header::COOKIE)
        && header_text(headers, "origin").is_none();
    let safe = matches!(*request.method(), Method::GET | Method::HEAD);
    let origin = header_text(headers, "origin");
    if !host.active()
        || is_funnel
        || !identity_verified
        || (!same_authority && !local_authority)
        || (origin.is_some() && origin != Some(host.origin()))
        || (!safe
            && origin != Some(host.origin())
            && !native_request
            && request.uri().path() != "/api/remote/v1/auth/pair")
        || (request.uri().path().starts_with("/api/")
            && header_text(headers, "sec-fetch-site")
                .is_some_and(|site| site != "same-origin" && site != "none"))
    {
        return forbidden().into_response();
    }
    let mut response = next.run(request).await;
    for (key, value) in [
        ("cache-control", "no-store"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; manifest-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
        ),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-resource-policy", "same-origin"),
    ] {
        response
            .headers_mut()
            .insert(key, HeaderValue::from_static(value));
    }
    response
}

async fn bounded_api(State(host): State<Host>, mut request: HttpRequest, next: Next) -> Response {
    let Ok(_permit) = host.0.api_slots.clone().try_acquire_owned() else {
        return limit().into_response();
    };
    // Bind body reads as well as dispatch so slow clients cannot occupy slots indefinitely.
    let result = tokio::time::timeout(Duration::from_secs(8), async {
        if !matches!(*request.method(), Method::GET | Method::HEAD) {
            let body = std::mem::replace(request.body_mut(), Body::empty());
            match axum::body::to_bytes(body, MAX_TEXT * 6 + 1024).await {
                Ok(bytes) => *request.body_mut() = Body::from(bytes),
                Err(_) => {
                    return Fault::new(413, "body_too_large", "Request exceeds the allowed size.")
                        .into_response();
                }
            }
        }
        next.run(request).await
    })
    .await;
    result.unwrap_or_else(|_| Fault::unavailable().into_response())
}

fn token<'a>(host: &Host, headers: &'a HeaderMap) -> Result<(&'a str, DeviceKind), Fault> {
    // Do not fall back to a cookie when an invalid or duplicate bearer is present.
    if headers.get_all(header::AUTHORIZATION).iter().count() > 1
        || (headers.contains_key(header::AUTHORIZATION) && headers.contains_key(header::COOKIE))
    {
        return Err(unauthorized());
    }
    let bearer = header_text(headers, "authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| value.len() == 43);
    let mut cookies = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|cookie| cookie.trim().split_once('='))
        .filter(|(name, _)| *name == host.0.cookie)
        .map(|(_, value)| value);
    let cookie = cookies.next().filter(|value| value.len() == 43);
    if cookies.next().is_some() || (bearer.is_some() && cookie.is_some()) {
        return Err(unauthorized());
    }
    match (bearer, cookie) {
        (Some(token), None) => Ok((token, DeviceKind::Native)),
        (None, Some(token)) => Ok((token, DeviceKind::Browser)),
        _ => Err(unauthorized()),
    }
}

fn auth(host: &Host, headers: &HeaderMap) -> Result<Device, Fault> {
    let (token, kind) = token(host, headers)?;
    let hash: [u8; 32] = Sha256::digest(token.as_bytes()).into();
    let mut identity = host.identity();
    let device = identity
        .devices
        .iter_mut()
        .find(|device| {
            device.kind == kind
                && device.expires > now()
                && bool::from(hash.ct_eq(&device.cookie_hash))
        })
        .ok_or_else(unauthorized)?;
    // Sliding expiry, renewed at most daily so idle browsers still lapse after the lifetime.
    if device.expires >= now() + DEVICE_LIFETIME - RENEW_INTERVAL {
        return Ok(device.clone());
    }
    device.expires = now() + DEVICE_LIFETIME;
    let device = device.clone();
    // A failed renewal only shortens the restored lifetime; the current page keeps working.
    let _ = host.persist(&identity);
    Ok(device)
}

fn check_csrf(device: &Device, headers: &HeaderMap) -> Result<(), Fault> {
    if device.kind == DeviceKind::Native {
        return Ok(());
    }
    if header_text(headers, "x-csrf-token")
        .is_some_and(|token| bool::from(token.as_bytes().ct_eq(device.csrf.as_bytes())))
    {
        Ok(())
    } else {
        Err(forbidden())
    }
}

fn session_json(device: &Device) -> Value {
    json!({"device_id": device.id.as_ref(), "device_name": device.name, "device_kind": device.kind.as_str(), "csrf_token": device.csrf,
        "server_time": now(), "expires_at": device.expires, "workspace_scope": device.workspaces, "device_permissions":{"read":true,"control":device.control,"configure":device.configure}})
}

fn cookie(host: &Host, value: &str, max_age: u64) -> String {
    let secure = if host.0.secure { "; Secure" } else { "" };
    format!(
        "{}={value}; Path=/; HttpOnly; SameSite=Strict; Max-Age={max_age}{secure}",
        host.0.cookie
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pair {
    secret: String,
    device_name: String,
    #[serde(default)]
    client: PairClient,
}

#[derive(Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum PairClient {
    #[default]
    Browser,
    Native,
}

async fn pair(State(host): State<Host>, Json(pair): Json<Pair>) -> Result<Response, Fault> {
    let name = pair.device_name.trim();
    if name.is_empty() || name.chars().count() > 80 || pair.secret.len() != 43 {
        return Err(invalid());
    }
    let mut identity = host.identity();
    let instant = std::time::Instant::now();
    if identity
        .next_pair_attempt
        .is_some_and(|next| next > instant)
    {
        return Err(limit());
    }
    identity.next_pair_attempt = Some(instant + Duration::from_millis(400));
    if !host.active()
        || !identity.pair.as_ref().is_some_and(|ticket| {
            ticket.expires > now()
                && bool::from(ticket.secret.as_bytes().ct_eq(pair.secret.as_bytes()))
        })
    {
        return Err(unauthorized());
    }
    let kind = if pair.client == PairClient::Native {
        DeviceKind::Native
    } else {
        DeviceKind::Browser
    };
    let token = secret().map_err(|_| Fault::unavailable())?;
    let device = Device {
        kind,
        id: Arc::from(secret().map_err(|_| Fault::unavailable())?),
        cookie_hash: Sha256::digest(token.as_bytes()).into(),
        csrf: secret().map_err(|_| Fault::unavailable())?,
        name: name.into(),
        expires: now() + DEVICE_LIFETIME,
        workspaces: identity
            .pair
            .as_ref()
            .expect("validated pairing ticket")
            .workspaces
            .clone(),
        control: identity
            .pair
            .as_ref()
            .expect("validated pairing ticket")
            .control,
        configure: false,
    };
    let previous = identity.devices.len();
    identity.devices.push(device.clone());
    if host.persist(&identity).is_err() {
        identity.devices.truncate(previous);
        return Err(Fault::save_failed());
    }
    identity.pair = None;
    drop(identity);
    host.changed();
    if kind == DeviceKind::Native {
        Ok(Json(
            json!({"token": token, "device_id": device.id, "device_name": device.name,
            "server_time": now(), "expires_at": device.expires, "workspace_scope": device.workspaces, "device_permissions":{"read":true,"control":device.control,"configure":device.configure}}),
        )
        .into_response())
    } else {
        Ok((
            [(header::SET_COOKIE, cookie(&host, &token, DEVICE_LIFETIME))],
            Json(session_json(&device)),
        )
            .into_response())
    }
}

async fn auth_session(State(host): State<Host>, headers: HeaderMap) -> Result<Response, Fault> {
    let device = auth(&host, &headers)?;
    if device.kind == DeviceKind::Browser {
        // Renew the browser cookie so an installed page stays paired while it is used.
        let (token, _) = token(&host, &headers)?;
        let renewed = cookie(&host, token, DEVICE_LIFETIME);
        Ok(([(header::SET_COOKIE, renewed)], Json(session_json(&device))).into_response())
    } else {
        Ok(Json(session_json(&device)).into_response())
    }
}

async fn logout(State(host): State<Host>, headers: HeaderMap) -> Result<Response, Fault> {
    let device = auth(&host, &headers)?;
    if device.kind == DeviceKind::Browser {
        check_csrf(&device, &headers)?;
    }
    // The same fail-closed persistence rule applies to local and remote revocation.
    let _ = host.revoke_device(&device.id);
    if device.kind == DeviceKind::Native {
        Ok(StatusCode::NO_CONTENT.into_response())
    } else {
        Ok((
            StatusCode::NO_CONTENT,
            [(header::SET_COOKIE, cookie(&host, "", 0))],
        )
            .into_response())
    }
}

async fn read(host: Host, headers: HeaderMap, query: Read) -> Result<Response, Fault> {
    let device = auth(&host, &headers)?;
    let settings = matches!(
        &query,
        Read::Catalog { full: true }
            | Read::Settings
            | Read::SessionDefaults(_)
            | Read::Providers { .. }
            | Read::Provider(_)
    );
    if settings && host.device_configure(&device.id) != Some(true) {
        return Err(permissions::configure_denied());
    }
    let system = matches!(&query, Read::System);
    let (reply, receive) = oneshot::channel();
    host.0
        .requests
        .try_send(Request::Read {
            device: device.id.clone(),
            query,
            reply,
        })
        .map_err(|_| Fault::unavailable())?;
    let mut value = tokio::time::timeout(Duration::from_secs(4), receive)
        .await
        .map_err(|_| Fault::unavailable())?
        .map_err(|_| Fault::unavailable())??;
    if settings && host.device_configure(&device.id) != Some(true) {
        return Err(permissions::configure_denied());
    }
    let control = host.device_control(&device.id).ok_or_else(unauthorized)?;
    if system {
        let configure = host.device_configure(&device.id).ok_or_else(unauthorized)?;
        value["writable"] = json!(control && value["writable"] == true);
        value["scope"] = json!(device.workspaces.label());
        value["workspace_scope"] = json!(device.workspaces);
        value["device_permissions"] =
            json!({"read": true, "control": control, "configure": configure});
    }
    let etag = value
        .get("version")
        .and_then(Value::as_str)
        .and_then(|version| HeaderValue::from_str(version).ok());
    let mut response = Json(value).into_response();
    if let Some(etag) = etag {
        response.headers_mut().insert(header::ETAG, etag);
    }
    Ok(response)
}

#[derive(Default, Deserialize)]
struct Page {
    cursor: Option<usize>,
    limit: Option<usize>,
    archived: Option<bool>,
    tools: Option<bool>,
    full: Option<bool>,
}

async fn system(State(host): State<Host>, headers: HeaderMap) -> Result<Response, Fault> {
    read(host, headers, Read::System).await
}
async fn catalog(State(host): State<Host>, headers: HeaderMap) -> Result<Response, Fault> {
    let device = auth(&host, &headers)?;
    let full = host.device_configure(&device.id).ok_or_else(unauthorized)?;
    read(host, headers, Read::Catalog { full }).await
}
async fn workspaces(
    State(host): State<Host>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> Result<Response, Fault> {
    read(
        host,
        headers,
        Read::Workspaces {
            offset: page.cursor.unwrap_or(0),
        },
    )
    .await
}

async fn settings(State(host): State<Host>, headers: HeaderMap) -> Result<Response, Fault> {
    read(host, headers, Read::Settings).await
}

async fn providers(
    State(host): State<Host>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> Result<Response, Fault> {
    read(
        host,
        headers,
        Read::Providers {
            offset: page.cursor.unwrap_or(0),
            limit: page.limit.unwrap_or(50).clamp(1, 100),
        },
    )
    .await
}

async fn provider(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(provider_id): Path<String>,
) -> Result<Response, Fault> {
    read(host, headers, Read::Provider(provider_id)).await
}

fn provider_from_id(id: &str) -> Option<crate::domain::Provider> {
    crate::domain::Provider::ALL
        .into_iter()
        .find(|engine| format!("{engine:?}").to_ascii_lowercase() == id)
}

async fn session_defaults(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(engine): Path<String>,
) -> Result<Response, Fault> {
    let engine = provider_from_id(&engine).ok_or_else(Fault::missing)?;
    read(host, headers, Read::SessionDefaults(engine)).await
}

async fn patch_session_defaults(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(engine): Path<String>,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let engine = provider_from_id(&engine).ok_or_else(Fault::missing)?;
    let patch: super::settings::DefaultsPatch = decode(&headers, &body)?;
    patch.validate()?;
    let version = version(&headers)?;
    submit(
        host,
        headers,
        "session_defaults",
        &body,
        Write::SessionDefaults {
            engine,
            version,
            patch,
        },
    )
}

async fn patch_settings(
    State(host): State<Host>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let patch: super::settings::SettingsPatch = decode(&headers, &body)?;
    patch.validate()?;
    let version = version(&headers)?;
    submit(
        host,
        headers,
        "settings",
        &body,
        Write::Settings { version, patch },
    )
}

async fn create_provider(
    State(host): State<Host>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let patch: super::settings::CreateProvider = decode(&headers, &body)?;
    patch.validate()?;
    submit(
        host,
        headers,
        "providers:create",
        &body,
        Write::CreateProvider(patch),
    )
}

async fn patch_provider(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(provider_id): Path<String>,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    if provider_id.is_empty() || provider_id.len() > 128 {
        return Err(invalid());
    }
    let patch: super::settings::ProviderPatch = decode(&headers, &body)?;
    patch.validate()?;
    let version = version(&headers)?;
    submit(
        host,
        headers,
        &format!("providers:{provider_id}"),
        &body,
        Write::PatchProvider {
            id: provider_id,
            version,
            patch,
        },
    )
}

async fn delete_provider(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(provider_id): Path<String>,
) -> Result<impl IntoResponse, Fault> {
    if provider_id.is_empty() || provider_id.len() > 128 {
        return Err(invalid());
    }
    let version = version(&headers)?;
    submit(
        host,
        headers,
        &format!("providers:{provider_id}"),
        &[],
        Write::DeleteProvider {
            id: provider_id,
            version,
        },
    )
}
async fn sessions(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(workspace): Path<String>,
    Query(page): Query<Page>,
) -> Result<Response, Fault> {
    read(
        host,
        headers,
        Read::Sessions {
            workspace,
            archived: page.archived.unwrap_or(false),
            offset: page.cursor.unwrap_or(0),
        },
    )
    .await
}
async fn session(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
) -> Result<Response, Fault> {
    read(host, headers, Read::Session(session)).await
}
async fn metadata(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
) -> Result<Response, Fault> {
    read(host, headers, Read::Metadata(session)).await
}
async fn models(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
) -> Result<Response, Fault> {
    read(host, headers, Read::Models(session)).await
}
async fn permission(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
) -> Result<Response, Fault> {
    read(host, headers, Read::Permission(session)).await
}
async fn messages(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
    Query(page): Query<Page>,
) -> Result<Response, Fault> {
    read(
        host,
        headers,
        Read::Messages {
            session,
            before: page.cursor,
            tools: page.tools.unwrap_or(false),
            full: page.full.unwrap_or(false),
        },
    )
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DiffQuery {
    message: String,
    revision: String,
    epoch: String,
}

async fn tool_diff(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
    Query(query): Query<DiffQuery>,
) -> Result<Response, Fault> {
    auth(&host, &headers)?;
    if query.message.is_empty()
        || query.message.len() > 1024
        || query.revision.len() != 64
        || !query.revision.bytes().all(|byte| byte.is_ascii_hexdigit())
        || query.epoch.len() > 128
    {
        return Err(invalid());
    }
    if query.epoch != host.epoch() {
        return Err(Fault::conflict(
            "The desktop restarted. Refresh the conversation.",
        ));
    }
    read(
        host,
        headers,
        Read::ToolDiff(super::diff::Target {
            session,
            message: query.message,
            revision: query.revision,
            epoch: query.epoch,
        }),
    )
    .await
}

async fn approvals(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
) -> Result<Response, Fault> {
    read(host, headers, Read::Approvals(session)).await
}

fn submit(
    host: Host,
    headers: HeaderMap,
    route: &str,
    body: &[u8],
    command: Write,
) -> Result<(StatusCode, Json<Value>), Fault> {
    let device = auth(&host, &headers)?;
    check_csrf(&device, &headers)?;
    if header_text(&headers, "x-conduit-epoch") != Some(host.epoch()) {
        return Err(Fault::conflict(
            "The desktop restarted. Refresh before sending a new request.",
        ));
    }
    let key = header_text(&headers, "idempotency-key")
        .filter(|key| {
            (16..=128).contains(&key.len())
                && key
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
        .ok_or_else(invalid)?;
    let expires = header_text(&headers, "x-conduit-request-expires")
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(invalid)?;
    let current = now();
    let mut digest = Hmac::<Sha256>::new_from_slice(host.0.fingerprint_key.as_bytes())
        .expect("HMAC accepts arbitrary key sizes");
    digest.update(route.as_bytes());
    digest.update(&[0]);
    digest.update(header_text(&headers, "if-match").unwrap_or("").as_bytes());
    digest.update(&[0]);
    digest.update(&expires.to_be_bytes());
    digest.update(body);
    let fingerprint = digest.finalize().into_bytes().into();
    let mut identity = host.identity();
    if !host.active()
        || !identity.devices.iter().any(|device_session| {
            device_session.id == device.id && device_session.expires > current
        })
    {
        return Err(unauthorized());
    }
    let capability = command.capability();
    let permitted = identity.devices.iter().any(|current| {
        current.id == device.id
            && match capability {
                Capability::Control => current.control,
                Capability::Configure => current.configure,
            }
    });
    if !permitted {
        return Err(match capability {
            Capability::Control => permissions::read_only(),
            Capability::Configure => permissions::configure_denied(),
        });
    }
    identity.operations.retain(|_, op| {
        op.expires.saturating_add(REQUEST_LIFETIME) >= current
            || !matches!(op.state, "succeeded" | "failed")
    });
    let scoped = operation_key(&device, key);
    if let Some(existing) = identity.operations.get(&scoped) {
        if existing.fingerprint != fingerprint {
            return Err(Fault::conflict(
                "This request identifier has already been used for a different operation.",
            ));
        }
    } else {
        if expires <= current || expires > current + REQUEST_LIFETIME {
            return Err(Fault::new(
                410,
                "request_expired",
                "The request expired. Check the conversation before sending again.",
            ));
        }
        if identity.operations.len() >= MAX_OPERATIONS {
            return Err(limit());
        }
        identity.operations.insert(
            scoped.clone(),
            Operation {
                device: device.id.clone(),
                fingerprint,
                expires,
                created: current,
                updated: current,
                state: "queued",
                configure: capability == Capability::Configure,
                result: None,
                error: None,
            },
        );
        if host
            .0
            .requests
            .try_send(Request::Write {
                device: device.id,
                operation: scoped.clone(),
                command,
            })
            .is_err()
        {
            identity.operations.remove(&scoped);
            return Err(Fault::unavailable());
        }
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"operation_id": key, "host_epoch": host.epoch()})),
    ))
}

use axum::body::Bytes;

fn decode<T: serde::de::DeserializeOwned>(headers: &HeaderMap, body: &[u8]) -> Result<T, Fault> {
    if header_text(headers, "content-type").and_then(|value| value.split(';').next())
        != Some("application/json")
    {
        return Err(invalid());
    }
    serde_json::from_slice(body).map_err(|_| invalid())
}

fn version(headers: &HeaderMap) -> Result<String, Fault> {
    header_text(headers, "if-match")
        .filter(|value| (3..=128).contains(&value.len()))
        .map(str::to_owned)
        .ok_or_else(|| {
            Fault::new(
                428,
                "version_required",
                "Refresh the conversation before changing it.",
            )
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    workspace_id: String,
    engine: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Send {
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelSelection {
    channel: crate::providers::ModelChannel,
    model: Option<String>,
    reasoning_effort: Option<crate::providers::ReasoningEffort>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PermissionSelection {
    permission: crate::domain::PermissionLevel,
}

async fn select_permission(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let data: PermissionSelection = decode(&headers, &body)?;
    let version = version(&headers)?;
    submit(
        host,
        headers,
        &format!("permission/{session}"),
        &body,
        Write::Permission {
            session,
            version,
            permission: data.permission,
        },
    )
}

async fn select_model(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let data: ModelSelection = decode(&headers, &body)?;
    if data
        .model
        .as_ref()
        .is_some_and(|model| model.is_empty() || model.len() > 512)
    {
        return Err(invalid());
    }
    let version = version(&headers)?;
    submit(
        host,
        headers,
        &format!("model/{session}"),
        &body,
        Write::Model {
            session,
            version,
            channel: data.channel,
            model: data.model,
            reasoning_effort: data.reasoning_effort,
        },
    )
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ApprovalBody {
    Decision {
        allow: bool,
    },
    Answer {
        answers: std::collections::BTreeMap<String, Vec<String>>,
    },
}

async fn create(
    State(host): State<Host>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let data: Create = decode(&headers, &body)?;
    submit(
        host,
        headers,
        "create",
        &body,
        Write::Create {
            workspace: data.workspace_id,
            engine: data.engine,
        },
    )
}
async fn send(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let data: Send = decode(&headers, &body)?;
    if data.text.trim().is_empty() || data.text.len() > MAX_TEXT {
        return Err(invalid());
    }
    let version = version(&headers)?;
    submit(
        host,
        headers,
        &format!("send/{session}"),
        &body,
        Write::Send {
            session,
            version,
            text: data.text,
        },
    )
}
async fn cancel(
    State(host): State<Host>,
    headers: HeaderMap,
    Path((session, run)): Path<(u64, String)>,
) -> Result<impl IntoResponse, Fault> {
    submit(
        host,
        headers,
        &format!("cancel/{session}/{run}"),
        &[],
        Write::Cancel { session, run },
    )
}
async fn approval(
    State(host): State<Host>,
    headers: HeaderMap,
    Path((session, run, ticket)): Path<(u64, String, String)>,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let action = match decode::<ApprovalBody>(&headers, &body)? {
        ApprovalBody::Decision { allow } => ApprovalAction::Decide { allow },
        ApprovalBody::Answer { answers } => ApprovalAction::Answer { answers },
    };
    submit(
        host,
        headers,
        &format!("approval/{session}/{run}/{ticket}"),
        &body,
        Write::Approval {
            session,
            run,
            ticket,
            action,
        },
    )
}
async fn patch_metadata(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(session): Path<u64>,
    body: Bytes,
) -> Result<impl IntoResponse, Fault> {
    let patch: MetadataPatch = decode(&headers, &body)?;
    let version = version(&headers)?;
    submit(
        host,
        headers,
        &format!("metadata/{session}"),
        &body,
        Write::Metadata {
            session,
            version,
            patch,
        },
    )
}

fn operation_key(device: &Device, key: &str) -> String {
    format!("{}:{key}", device.id)
}

async fn operation(
    State(host): State<Host>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, Fault> {
    let device = auth(&host, &headers)?;
    let identity = host.identity();
    let op = identity
        .operations
        .get(&operation_key(&device, &id))
        .ok_or_else(Fault::missing)?;
    Ok(Json(
        json!({"id": id, "host_epoch": host.epoch(), "state": op.state, "created_at": op.created,
        "updated_at": op.updated, "result": op.result, "error": op.error}),
    ))
}

#[derive(Deserialize)]
struct EventFilter {
    /// The open chat; only its generated reply is pushed as `live` events.
    session: Option<String>,
}

struct EventState {
    host: Host,
    device: Arc<str>,
    workspaces: WorkspaceScope,
    changes: watch::Receiver<u64>,
    live: watch::Receiver<HashMap<u64, Live>>,
    session: Option<u64>,
    sent_revision: Option<u64>,
    sent_live: u64,
    _permits: (OwnedSemaphorePermit, EventDevicePermit),
}

impl EventState {
    async fn next(mut self) -> Option<(Result<Event, std::convert::Infallible>, Self)> {
        loop {
            if self.host.device_scope(&self.device).as_ref() != Some(&self.workspaces) {
                return None;
            }
            let revision = *self.changes.borrow_and_update();
            if self.sent_revision != Some(revision) {
                self.sent_revision = Some(revision);
                let event = Event::default()
                    .event("refresh")
                    .id(revision.to_string())
                    .data(self.host.epoch());
                return Some((Ok(event), self));
            }
            let entry = self
                .session
                .and_then(|id| self.live.borrow_and_update().get(&id).cloned());
            if let Some(entry) = entry.filter(|entry| {
                entry.version != self.sent_live && self.workspaces.allows(&entry.message.workspace)
            }) {
                self.sent_live = entry.version;
                let data = json!({
                    "host_epoch": self.host.epoch(),
                    "run_id": entry.message.run,
                    "session_id": self.session.unwrap_or_default().to_string(),
                    "id": entry.message.id,
                    "kind": "assistant",
                    "text_preview": entry.message.text,
                    "content_truncated": entry.message.truncated,
                });
                let event = Event::default().event("live").data(data.to_string());
                return Some((Ok(event), self));
            }
            let wait = futures_util::future::select(
                Box::pin(self.changes.changed()),
                Box::pin(self.live.changed()),
            );
            // A quiet stream still sends a periodic refresh so the page notices a stalled desktop.
            if tokio::time::timeout(Duration::from_secs(12), wait)
                .await
                .is_err()
            {
                self.sent_revision = None;
            }
        }
    }
}

async fn events(
    State(host): State<Host>,
    headers: HeaderMap,
    Query(filter): Query<EventFilter>,
) -> Result<impl IntoResponse, Fault> {
    let device = auth(&host, &headers)?;
    let session = filter
        .session
        .as_deref()
        .filter(|id| !id.is_empty())
        .map(|id| id.parse::<u64>().map_err(|_| invalid()))
        .transpose()?;
    let (global_permit, device_permit) = host.event_permits(&device.id)?;
    // Reserve a bounded stream slot before waiting for the desktop-owned scope check.
    if !matches!(device.workspaces, WorkspaceScope::All {})
        && let Some(id) = session
    {
        read(host.clone(), headers.clone(), Read::Session(id)).await?;
    }
    let state = EventState {
        changes: host.0.revision.subscribe(),
        live: host.0.live.subscribe(),
        session,
        sent_revision: None,
        sent_live: 0,
        device: device.id,
        workspaces: device.workspaces,
        host,
        _permits: (global_permit, device_permit),
    };
    let stream = futures_util::stream::unfold(state, EventState::next);
    Ok(Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(10))))
}

#[cfg(test)]
mod tests;
