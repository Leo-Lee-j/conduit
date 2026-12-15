//! Native controller navigation. Local session selection and drafts are untouched.
use super::*;
use crate::remote::{
    client::{Client, HostConfig, Transport, pairing_link},
    host_store::{self, HostStore, SavedHost},
    hosts::{HostId, HostProfile, HostStatus, RemoteSessionId},
};
use std::sync::mpsc;
mod mirror;
mod notifications;
mod reader;
mod workspace;

type StoreJob = mpsc::Receiver<Result<HostStore, String>>;
type DiscoveryJob = mpsc::Receiver<Result<Vec<remote::discovery::DiscoveredHost>, String>>;

#[derive(Default)]
pub(super) struct DesktopRemote {
    store: HostStore,
    loaded: bool,
    load_failed: bool,
    loading_registry: bool,
    job: Option<StoreJob>,
    discovery_job: Option<DiscoveryJob>,
    discovered: Vec<remote::discovery::DiscoveredHost>,
    discovery_error: Option<String>,
    error: Option<String>,
    readers: HashMap<RemoteSessionId, Entity<reader::RemoteReader>>,
    workspaces: HashMap<(HostId, String), Entity<workspace::WorkspaceView>>,
    notices: remote::notices::Tracker,
    /// Sidebar rows default to expanded, like local workspaces.
    collapsed: HashSet<String>,
    expanded_sessions: HashSet<PathBuf>,
    /// Main-area tabs: document ID to remote session, and back.
    documents: HashMap<u64, RemoteSessionId>,
    document_ids: HashMap<RemoteSessionId, u64>,
    next_document: u64,
    /// Remote transcripts copied for the desktop chat rows; never persisted.
    mirrors: HashMap<u64, mirror::Mirror>,
    mirror_ids: HashMap<RemoteSessionId, u64>,
}

fn text(key: &str) -> String {
    conduit::i18n::text(&format!("remote_desktop.{key}"))
}

fn store_job(work: impl FnOnce() -> Result<HostStore, String> + Send + 'static) -> StoreJob {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    rx
}

fn status_text(status: &HostStatus) -> String {
    text(match status {
        HostStatus::Disconnected => "disconnected",
        HostStatus::Syncing => "syncing",
        HostStatus::Ready => "connected",
        HostStatus::Stale => "stale",
        HostStatus::Failed(_) => "failed",
    })
}

pub(in crate::app) struct RemoteHostSummary {
    pub name: String,
    pub online: bool,
    pub status: String,
    /// Last error, or the host address while healthy.
    pub detail: String,
}

pub(in crate::app) struct RemoteSessionSummary {
    pub title: String,
    pub provider: Option<Provider>,
    pub running: bool,
    pub waiting: bool,
    pub pinned: bool,
    pub activity: u64,
}

fn remote_workspace_key(host: &HostId, workspace: &str) -> PathBuf {
    PathBuf::from(format!("remote://{}/{workspace}", host.0))
}

/// States in which the remote session is doing work or waiting on the user.
fn session_running(session: &Value) -> bool {
    matches!(
        session["state"].as_str(),
        Some(
            "running"
                | "waiting_approval"
                | "waiting_input"
                | "cancelling"
                | "pending_save"
                | "external_running"
        )
    )
}

/// Older hosts omit `last_activity_at`; fall back to creation time.
fn session_activity(session: &Value) -> u64 {
    session["last_activity_at"]
        .as_u64()
        .or_else(|| session["created_at"].as_u64())
        .unwrap_or(0)
}

impl ConduitApp {
    fn notify_remote_desktop(&self, cx: &mut Context<Self>) {
        // SidebarView caches local navigation separately from app frames. Remote
        // state does not participate in the local workspace cache fingerprint.
        self.sidebar_view.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub(super) fn poll_remote_desktop(&mut self, cx: &mut Context<Self>) {
        if self.closing || self.startup.is_some() {
            return;
        }
        let desktop = &mut self.remote.desktop;
        if !desktop.loaded {
            desktop.loaded = true;
            // Tests explicitly seed their profiles and never load real authorizations.
            if !cfg!(test) {
                desktop.loading_registry = true;
                desktop.job = Some(store_job(|| {
                    HostStore::load(&host_store::path()).map_err(|e| e.to_string())
                }));
            }
        }
        let result = desktop.job.as_ref().and_then(|job| match job.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(text("worker_failed"))),
            Err(mpsc::TryRecvError::Empty) => None,
        });
        let discovery_result =
            desktop
                .discovery_job
                .as_ref()
                .and_then(|job| match job.try_recv() {
                    Ok(result) => Some(result),
                    Err(mpsc::TryRecvError::Disconnected) => Some(Err(text("discovery_failed"))),
                    Err(mpsc::TryRecvError::Empty) => None,
                });
        let mut changed = result.is_some() || discovery_result.is_some();
        let discovered_before = desktop.discovered.len();
        desktop
            .discovered
            .retain(|host| host.expires_at > std::time::Instant::now());
        changed |= discovered_before != desktop.discovered.len();
        if let Some(result) = discovery_result {
            desktop.discovery_job = None;
            match result {
                Ok(hosts) => {
                    desktop.discovered = hosts;
                    desktop.discovery_error = None;
                }
                Err(error) => {
                    desktop.discovered.clear();
                    desktop.discovery_error = Some(error);
                }
            }
        }
        if let Some(result) = result {
            desktop.job = None;
            let was_loading = std::mem::take(&mut desktop.loading_registry);
            match result {
                Ok(store) => {
                    desktop.workspaces.retain(|_, view| {
                        let keep = view.read(cx).matches_hosts(&store.hosts);
                        if !keep {
                            view.update(cx, |view, cx| view.disconnect(cx));
                        }
                        keep
                    });
                    desktop.readers.retain(|_, reader| {
                        let keep = reader.read(cx).matches_hosts(&store.hosts);
                        if !keep {
                            reader.update(cx, |reader, cx| reader.disconnect(cx));
                        }
                        keep
                    });
                    let removed: Vec<_> = self
                        .remote
                        .hosts
                        .hosts
                        .keys()
                        .filter(|id| !store.hosts.iter().any(|h| &h.profile.id == *id))
                        .cloned()
                        .collect();
                    for id in removed {
                        self.remote.hosts.remove(&id);
                    }
                    for saved in &store.hosts {
                        self.remote.hosts.add(saved.profile.clone());
                    }
                    desktop.store = store;
                    desktop.error = None;
                    desktop.load_failed = false;
                }
                Err(error) => {
                    // Do not overwrite an unreadable registry with an empty one.
                    if was_loading {
                        desktop.load_failed = true;
                    }
                    desktop.error = Some(error);
                }
            }
        }
        changed |= self.remote.hosts.poll(&desktop.store.hosts);
        if changed {
            self.poll_remote_notifications(cx);
            self.notify_remote_desktop(cx);
        }
    }

    fn scan_remote_lan(&mut self, cx: &mut Context<Self>) {
        let desktop = &mut self.remote.desktop;
        if desktop.discovery_job.is_some() || self.closing {
            return;
        }
        desktop.discovered.clear();
        desktop.discovery_error = None;
        let (sender, receiver) = mpsc::channel();
        desktop.discovery_job = Some(receiver);
        std::thread::spawn(move || {
            let result = remote::discovery::scan_lan().map_err(|error| error.to_string());
            let _ = sender.send(result);
        });
        self.notify_remote_desktop(cx);
    }

    fn pair_remote_desktop(&mut self, name: String, link: String, cx: &mut Context<Self>) {
        let desktop = &mut self.remote.desktop;
        if desktop.job.is_some() || desktop.load_failed || !self.writable || self.closing {
            return;
        }
        let parsed = pairing_link(&link);
        if name.trim().is_empty() || name.trim().chars().count() > 80 || parsed.is_err() {
            desktop.error = Some(text("invalid_pair"));
            self.notify_remote_desktop(cx);
            return;
        }
        let (origin, secret) = parsed.unwrap();
        let name = name.trim().to_owned();
        let mut store = desktop.store.clone();
        if store.hosts.len() >= 64 && !store.hosts.iter().any(|h| h.profile.origin == origin) {
            desktop.error = Some(text("host_limit"));
            self.notify_remote_desktop(cx);
            return;
        }
        desktop.error = None;
        desktop.job = Some(store_job(move || {
            let id = remote::secret().map_err(|e| e.to_string())?;
            let transport = if origin.starts_with("https://") && origin.contains(".ts.net") {
                Transport::Tailscale
            } else {
                Transport::Manual
            };
            let mut profile = HostProfile {
                id: HostId(id),
                name,
                origin,
                transport,
                credential_id: String::new(),
            };
            let client = Client::new(HostConfig::from(&profile)).map_err(|e| e.to_string())?;
            let (device, token) = client
                .pair(&secret, "Conduit Desktop")
                .map_err(|e| e.to_string())?;
            profile.credential_id = device;
            let protected_token =
                crate::providers::credentials::protect(&token).map_err(|e| e.to_string())?;
            store
                .hosts
                .retain(|host| host.profile.origin != profile.origin);
            store.hosts.push(SavedHost {
                profile,
                protected_token,
            });
            store.save(&host_store::path()).map_err(|e| e.to_string())?;
            Ok(store)
        }));
        self.notify_remote_desktop(cx);
    }

    fn forget_remote_desktop(&mut self, id: &HostId, cx: &mut Context<Self>) {
        let desktop = &mut self.remote.desktop;
        if desktop.job.is_some() || desktop.load_failed || !self.writable || self.closing {
            return;
        }
        let mut store = desktop.store.clone();
        store.hosts.retain(|saved| &saved.profile.id != id);
        desktop.job = Some(store_job(move || {
            store.save(&host_store::path()).map_err(|e| e.to_string())?;
            Ok(store)
        }));
        self.notify_remote_desktop(cx);
    }

    pub(in crate::app) fn remote_desktop_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.poll_remote_desktop(cx);
        self.scan_remote_lan(cx);
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(text("name")));
        let link = cx.new(|cx| InputState::new(window, cx).placeholder(text("pair_link")));
        let view = cx.entity();
        window.open_dialog(cx, move |dialog, _, _| {
            let (view, name, link) = (view.clone(), name.clone(), link.clone());
            dialog
                .w(px(520.))
                .title(text("add_host"))
                .content(move |content, window, cx| {
                    let app = view.read(cx);
                    let busy = app.remote.desktop.job.is_some();
                    let disabled =
                        busy || app.remote.desktop.load_failed || !app.writable || app.closing;
                    let (submit, submit_name, submit_link) =
                        (view.clone(), name.clone(), link.clone());
                    let refresh_discovery = view.clone();
                    let mut body = v_flex()
                        .id("remote-desktop-pair-form")
                        .max_h((window.viewport_size().height - px(160.)).max(px(120.)))
                        .overflow_y_scroll()
                        .gap_3()
                        .text_sm()
                        .child(text("pair_help"))
                        .child(
                            h_flex()
                                .justify_between()
                                .child(text(if app.remote.desktop.discovery_job.is_some() {
                                    "discovery_searching"
                                } else {
                                    "discovery_title"
                                }))
                                .child(
                                    Button::new("remote-hosts-discover-refresh")
                                        .small()
                                        .ghost()
                                        .label(text("discovery_refresh"))
                                        .disabled(app.remote.desktop.discovery_job.is_some())
                                        .on_click(move |_, _, cx| {
                                            refresh_discovery
                                                .update(cx, |app, cx| app.scan_remote_lan(cx));
                                        }),
                                ),
                        )
                        .child(text("discovery_pairing_note"))
                        .children(app.remote.desktop.discovered.iter().enumerate().map(
                            |(index, host)| {
                                let select_name = name.clone();
                                let host_name = host.name.clone();
                                let selector_origin = host.origin.clone();
                                Button::new(("remote-discovered-host", index))
                                    .debug_selector(move || {
                                        format!("remote-discovered-host-{selector_origin}")
                                    })
                                    .small()
                                    .ghost()
                                    .w_full()
                                    .label(format!("{} · {}", host.name, host.origin))
                                    .on_click(move |_, window, cx| {
                                        select_name.update(cx, |input, cx| {
                                            input.set_value(host_name.clone(), window, cx)
                                        });
                                    })
                            },
                        ))
                        .when(
                            app.remote.desktop.discovered.is_empty()
                                && app.remote.desktop.discovery_job.is_none()
                                && app.remote.desktop.discovery_error.is_none(),
                            |body| body.child(text("discovery_empty")),
                        )
                        .when_some(app.remote.desktop.discovery_error.clone(), |body, error| {
                            body.child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(palette().danger_text))
                                    .child(format!("{}: {error}", text("discovery_failed"))),
                            )
                        })
                        .child(Input::new(&name).disabled(busy))
                        .child(Input::new(&link).disabled(busy))
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(palette().muted))
                                .child(text("transport_help")),
                        )
                        .child(
                            Button::new("remote-desktop-pair")
                                .label(text(if busy { "syncing" } else { "pair" }))
                                .primary()
                                .disabled(disabled)
                                .on_click(move |_, window, cx| {
                                    let host_name = submit_name.read(cx).value().to_string();
                                    let pair_link = submit_link.read(cx).value().to_string();
                                    submit.update(cx, |app, cx| {
                                        app.pair_remote_desktop(host_name, pair_link, cx)
                                    });
                                    submit_link
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                }),
                        );
                    if let Some(error) = &app.remote.desktop.error {
                        body = body.child(
                            div()
                                .text_color(rgb(palette().danger_text))
                                .child(error.clone()),
                        );
                    }
                    if app.remote.desktop.load_failed {
                        let retry = view.clone();
                        body = body.child(
                            Button::new("remote-hosts-reload")
                                .label(text("retry_store"))
                                .disabled(busy)
                                .on_click(move |_, _, cx| {
                                    retry.update(cx, |app, cx| {
                                        app.remote.desktop.loaded = false;
                                        app.poll_remote_desktop(cx);
                                    })
                                }),
                        );
                    }
                    for saved in &app.remote.desktop.store.hosts {
                        let forget = view.clone();
                        let id = saved.profile.id.clone();
                        body = body.child(
                            h_flex()
                                .gap_2()
                                .child(div().flex_1().min_w_0().child(saved.profile.name.clone()))
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "remote-forget-{}",
                                        id.0
                                    )))
                                    .small()
                                    .ghost()
                                    .label(text("forget"))
                                    .disabled(disabled)
                                    .on_click(
                                        move |_, _, cx| {
                                            forget.update(cx, |app, cx| {
                                                app.forget_remote_desktop(&id, cx)
                                            });
                                        },
                                    ),
                                ),
                        );
                    }
                    body = body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(palette().muted))
                            .child(text("forget_help")),
                    );
                    content.child(body)
                })
        });
    }

    /// Sidebar projection of every synced remote workspace. Hosts without a
    /// listed workspace keep one placeholder row so their status stays visible.
    pub(in crate::app) fn remote_sidebar_rows(&self) -> Vec<sidebar::RemoteWorkspaceRows> {
        let mut result = Vec::new();
        for (id, host) in &self.remote.hosts.hosts {
            let mut listed = false;
            for workspace in &host.snapshot.workspaces {
                let Some(wid) = workspace["id"].as_str() else {
                    continue;
                };
                listed = true;
                let sessions = host
                    .snapshot
                    .sessions
                    .get(wid)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let visible = sessions
                    .iter()
                    .filter(|session| session["archived"] != true);
                let key = remote_workspace_key(id, wid);
                result.push(sidebar::RemoteWorkspaceRows {
                    expanded: self.remote.desktop.expanded_sessions.contains(&key),
                    key: key.clone(),
                    host: id.0.clone(),
                    workspace: Some(wid.to_owned()),
                    collapsed: self
                        .remote
                        .desktop
                        .collapsed
                        .contains(key.to_string_lossy().as_ref()),
                    running: visible.clone().any(session_running),
                    activity: visible.clone().map(session_activity).max().unwrap_or(0),
                    sessions: visible
                        .filter_map(|session| {
                            let sid = session["id"].as_str()?;
                            Some(sidebar::RemoteSessionRow {
                                id: sid.to_owned(),
                                title: session["title"].as_str().unwrap_or(sid).to_owned(),
                                pinned: session["pinned"] == true,
                            })
                        })
                        .collect(),
                });
            }
            if !listed {
                result.push(sidebar::RemoteWorkspaceRows {
                    key: PathBuf::from(format!("remote://{}", id.0)),
                    host: id.0.clone(),
                    workspace: None,
                    expanded: false,
                    collapsed: false,
                    running: false,
                    activity: 0,
                    sessions: Vec::new(),
                });
            }
        }
        result
    }

    pub(in crate::app) fn open_remote_hosts(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.remote_desktop_dialog(window, cx);
    }

    pub(in crate::app) fn remote_host_summary(&self, host: &str) -> Option<RemoteHostSummary> {
        let state = self.remote.hosts.hosts.get(&HostId(host.to_owned()))?;
        Some(RemoteHostSummary {
            name: state.profile.name.clone(),
            online: state.status == HostStatus::Ready,
            status: status_text(&state.status),
            detail: state
                .error
                .clone()
                .unwrap_or_else(|| state.profile.origin.clone()),
        })
    }

    pub(in crate::app) fn remote_workspace_name(&self, host: &str, workspace: &str) -> String {
        self.remote
            .hosts
            .hosts
            .get(&HostId(host.to_owned()))
            .and_then(|state| {
                state
                    .snapshot
                    .workspaces
                    .iter()
                    .find(|entry| entry["id"] == workspace)
            })
            .and_then(|entry| entry["name"].as_str())
            .unwrap_or(workspace)
            .to_owned()
    }

    pub(in crate::app) fn remote_session_summary(
        &self,
        host: &str,
        session: &str,
    ) -> Option<RemoteSessionSummary> {
        let state = self.remote.hosts.hosts.get(&HostId(host.to_owned()))?;
        let entry = state
            .snapshot
            .sessions
            .values()
            .flatten()
            .find(|entry| entry["id"] == session)?;
        Some(RemoteSessionSummary {
            title: entry["title"].as_str().unwrap_or_default().to_owned(),
            provider: entry["engine"].as_str().and_then(|engine| {
                Provider::ALL
                    .into_iter()
                    .find(|provider| format!("{provider:?}").eq_ignore_ascii_case(engine))
            }),
            running: session_running(entry),
            waiting: matches!(
                entry["state"].as_str(),
                Some("waiting_approval" | "waiting_input")
            ),
            pinned: entry["pinned"] == true,
            activity: session_activity(entry),
        })
    }

    /// True when this remote session is the shown main-area tab.
    pub(in crate::app) fn remote_session_shown(&self, host: &str, session: &str) -> bool {
        self.active_remote
            .and_then(|id| self.remote.desktop.documents.get(&id))
            .is_some_and(|target| target.host.0 == host && target.session == session)
    }

    pub(in crate::app) fn open_remote_session_row(
        &mut self,
        host: &str,
        session: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = RemoteSessionId {
            host: HostId(host.to_owned()),
            session: session.to_owned(),
        };
        self.open_remote_session(&target, window, cx);
    }

    pub(in crate::app) fn open_remote_workspace_manager(
        &mut self,
        host: &str,
        workspace: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = self.remote_workspace_name(host, workspace);
        self.open_remote_workspace(
            &HostId(host.to_owned()),
            workspace.to_owned(),
            name,
            window,
            cx,
        );
    }

    pub(in crate::app) fn refresh_remote_host(&mut self, host: &str, cx: &mut Context<Self>) {
        let id = HostId(host.to_owned());
        if let Some(saved) = self
            .remote
            .desktop
            .store
            .hosts
            .iter()
            .find(|saved| saved.profile.id == id)
        {
            self.remote.hosts.start_sync(saved);
            self.notify_remote_desktop(cx);
        }
    }

    pub(in crate::app) fn toggle_remote_sessions(&mut self, key: &Path, cx: &mut Context<Self>) {
        let expanded = &mut self.remote.desktop.expanded_sessions;
        let compact = expanded.remove(key);
        if !compact {
            expanded.insert(key.to_owned());
        }
        self.refresh_sidebar();
        if compact {
            self.sidebar.reveal_workspace(key);
        }
        self.notify_remote_desktop(cx);
    }

    pub(in crate::app) fn toggle_remote_workspace(&mut self, key: &Path, cx: &mut Context<Self>) {
        let collapsed = &mut self.remote.desktop.collapsed;
        let closing = !collapsed.remove(key.to_string_lossy().as_ref());
        if closing {
            collapsed.insert(key.to_string_lossy().into_owned());
        }
        self.refresh_sidebar();
        if closing {
            self.sidebar.reveal_workspace(key);
        }
        self.notify_remote_desktop(cx);
    }

    /// Opens a remote session as a main-area tab. Local selection and drafts
    /// are untouched; only the reader for the shown tab keeps polling.
    pub(in crate::app) fn open_remote_session(
        &mut self,
        target: &RemoteSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.remote_reader(target, window, cx).is_none() {
            return;
        }
        for view in self.remote.desktop.workspaces.values() {
            view.update(cx, |view, cx| view.suspend(cx));
        }
        let desktop = &mut self.remote.desktop;
        let id = match desktop.document_ids.get(target) {
            Some(id) => *id,
            None => {
                desktop.next_document += 1;
                let id = desktop.next_document;
                desktop.documents.insert(id, target.clone());
                desktop.document_ids.insert(target.clone(), id);
                id
            }
        };
        let tab = files::DocumentTab::Remote(id);
        if !self.open_tabs.contains(&tab) {
            self.open_tabs.push(tab);
        }
        self.select_document(tab, window, cx);
    }

    /// Sidebar edits share the session's command receipts, but don't open a tab
    /// or start polling the transcript. Only activation calls `refresh`.
    fn remote_reader(
        &mut self,
        target: &RemoteSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<reader::RemoteReader>> {
        let saved = self
            .remote
            .desktop
            .store
            .hosts
            .iter()
            .find(|h| h.profile.id == target.host)
            .cloned()?;
        let app = cx.weak_entity();
        Some(
            self.remote
                .desktop
                .readers
                .entry(target.clone())
                .or_insert_with(|| {
                    cx.new(|cx| {
                        reader::RemoteReader::new(saved, target.session.clone(), window, cx)
                            .with_app(app)
                    })
                })
                .clone(),
        )
    }

    fn remote_document_reader(&self, id: u64) -> Option<&Entity<reader::RemoteReader>> {
        let target = self.remote.desktop.documents.get(&id)?;
        self.remote.desktop.readers.get(target)
    }

    pub(in crate::app) fn focus_remote_document(
        &self,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(reader) = self.remote_document_reader(id) {
            reader.update(cx, |reader, cx| reader.focus_composer(window, cx));
        }
    }

    /// Shows one remote tab and pauses every other reader's polling.
    pub(in crate::app) fn activate_remote_document(
        &mut self,
        id: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let shown = id.and_then(|id| self.remote.desktop.documents.get(&id).cloned());
        for (target, reader) in &self.remote.desktop.readers {
            if Some(target) == shown.as_ref() {
                reader.update(cx, |reader, cx| reader.refresh(cx));
            } else {
                reader.update(cx, |reader, cx| reader.suspend(cx));
            }
        }
    }

    pub(in crate::app) fn remote_document_view(&self, id: u64) -> Option<AnyElement> {
        self.remote_document_reader(id)
            .map(|reader| reader.clone().into_any_element())
    }

    /// Tab title and tooltip: session title, then host name.
    pub(in crate::app) fn remote_document_label(&self, id: u64, cx: &App) -> (String, String) {
        let Some(target) = self.remote.desktop.documents.get(&id) else {
            return (text("remote_session"), String::new());
        };
        let host = self
            .remote
            .hosts
            .hosts
            .get(&target.host)
            .map(|host| host.profile.name.clone())
            .unwrap_or_else(|| target.host.0.clone());
        // Paused tabs don't poll. Their titles still follow sidebar renames.
        let reader_title = || {
            self.remote_document_reader(id)
                .and_then(|reader| reader.read(cx).title())
        };
        let row_title = || {
            self.remote_session_summary(&target.host.0, &target.session)
                .map(|summary| summary.title)
                .filter(|title| !title.trim().is_empty())
        };
        let title = if self.active_remote == Some(id) {
            reader_title().or_else(row_title)
        } else {
            row_title().or_else(reader_title)
        }
        .unwrap_or_else(|| target.session.clone());
        (title, host)
    }

    /// Closing a tab only pauses its reader: drafts and unconfirmed request
    /// receipts survive, and reopening the session resumes the same reader.
    pub(in crate::app) fn close_remote_document(&mut self, id: u64, cx: &mut Context<Self>) {
        let desktop = &mut self.remote.desktop;
        let Some(target) = desktop.documents.remove(&id) else {
            return;
        };
        desktop.document_ids.remove(&target);
        if let Some(reader) = desktop.readers.get(&target) {
            reader.update(cx, |reader, cx| reader.suspend(cx));
        }
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{HostId, HostProfile, RemoteSessionId, SavedHost, Transport};
    use crate::app::queue::tests::fixture;
    use gpui_kit::component::WindowExt as _;
    use gpui_kit::{Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};
    use serde_json::json;

    #[gpui_kit::test]
    fn remote_workspaces_interleave_by_activity_and_follow_locals_in_manual_order(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "remote-desktop-order");
        cx.simulate_resize(size(px(1200.), px(800.)));
        let seed = |auto_sort: bool, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.startup = None;
                    app.store.ui.auto_sort_workspaces = auto_sort;
                    let profile = HostProfile {
                        id: HostId("order".into()),
                        name: "Dorm PC".into(),
                        origin: "http://127.0.0.1:1".into(),
                        transport: Transport::Manual,
                        credential_id: "fixture-device".into(),
                    };
                    app.remote.desktop.loaded = true;
                    if app.remote.hosts.hosts.is_empty() {
                        app.remote.desktop.store.hosts.push(SavedHost {
                            profile: profile.clone(),
                            protected_token: "fixture".into(),
                        });
                        app.remote.hosts.add(profile.clone());
                    }
                    let host = app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
                    host.snapshot.workspaces = vec![json!({"id":"w1","name":"Remote workspace"})];
                    // Newer than any local fixture activity.
                    host.snapshot.sessions.insert(
                        "w1".into(),
                        vec![json!({"id":"9","title":"Recent","state":"idle",
                            "created_at": 1, "last_activity_at": u64::MAX / 2})],
                    );
                    app.notify_remote_desktop(cx);
                })
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        let top = |cx: &mut VisualTestContext, selector: &'static str| {
            cx.debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is visible"))
                .origin
                .y
        };
        seed(true, cx);
        let remote = top(cx, "remote-workspace-row-order-w1");
        assert!(remote < top(cx, "workspace-item-0"), "active remote first");
        seed(false, cx);
        let remote = top(cx, "remote-workspace-row-order-w1");
        assert!(
            remote > top(cx, "workspace-item-0"),
            "manual order keeps locals first"
        );
        if cx.debug_bounds("workspace-item-1").is_some() {
            assert!(remote > top(cx, "workspace-item-1"));
        }
    }

    #[gpui_kit::test]
    fn long_remote_list_keeps_host_visible_and_returns_to_header_on_collapse(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = crate::app::queue::tests::fixture(cx, "remote-sticky");
        cx.simulate_resize(size(px(1200.), px(720.)));
        cx.update(|_,cx|app.update(cx,|app,cx| {
            app.startup=None;
            app.remote.desktop.loaded=true;
            app.store.ui.sessions_per_workspace=2;
            let profile = HostProfile {id:HostId("sticky".into()),name:"Remote".into(),origin:"http://127.0.0.1:1".into(),transport:Transport::Manual,credential_id:"fixture".into()};
            app.remote.hosts.add(profile.clone());
            let state=app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
            state.snapshot.workspaces=vec![json!({"id":"w1","name":"Remote workspace"})];
            state.snapshot.sessions.insert("w1".into(),(1..=60).map(|id|json!({"id":id.to_string(),"title":format!("Task {id}"),"state":"idle"})).collect());
            app.notify_remote_desktop(cx);
        }));
        let draw = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        draw(cx);
        let point = cx
            .debug_bounds("remote-workspace-more-sticky-w1")
            .unwrap()
            .center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        draw(cx);
        assert!(cx.debug_bounds("remote-session-row-sticky-3").is_some());
        cx.simulate_keystrokes("up");
        draw(cx);
        let header = cx
            .debug_bounds("sticky-workspace-row")
            .expect("sticky remote header");
        assert!(
            header.contains(
                &cx.debug_bounds("remote-host-badge-sticky-w1")
                    .unwrap()
                    .center()
            )
        );
        assert!(
            cx.debug_bounds("remote-session-row-sticky-60")
                .unwrap()
                .top()
                >= header.bottom()
        );
        cx.simulate_keystrokes("down enter");
        draw(cx);
        assert!(cx.debug_bounds("remote-workspace-row-sticky-w1").is_some());
        assert!(cx.debug_bounds("remote-session-row-sticky-3").is_none());
        cx.update(|_, cx| assert_eq!(app.read(cx).selected_session, Some(1)));
    }

    #[gpui_kit::test]
    fn remote_sidebar_opens_scoped_session_without_touching_local_selection_or_draft(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "remote-desktop-sidebar");
        cx.simulate_resize(size(px(1200.), px(800.)));
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.startup = None;
                app.input.update(cx, |input, cx| {
                    input.set_value("local unsent draft", window, cx)
                });
                app.drafts.insert(1, "saved local draft".into());
                let profile = HostProfile {
                    id: HostId("remote-work".into()),
                    name: "Work PC".into(),
                    origin: "http://127.0.0.1:1".into(),
                    transport: Transport::Manual,
                    credential_id: "fixture-device".into(),
                };
                // Invalid fixture ciphertext fails before networking; this UI test is fully offline.
                app.remote.desktop.loaded = true;
                app.remote.desktop.store.hosts.push(SavedHost {
                    profile: profile.clone(),
                    protected_token: "fixture".into(),
                });
                app.remote.hosts.add(profile.clone());
                let host = app.remote.hosts.hosts.get_mut(&profile.id).unwrap();
                host.snapshot
                    .workspaces
                    .push(json!({"id":"w1","name":"Remote workspace"}));
                host.snapshot.sessions.insert(
                    "w1".into(),
                    vec![json!({"id":"1","title":"Remote task","state":"running"})],
                );
                app.notify_remote_desktop(cx);
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        // Remote workspaces share the local list; the old bottom panel is gone.
        assert!(cx.debug_bounds("remote-hosts-sidebar").is_none());
        assert!(
            cx.debug_bounds("remote-host-badge-remote-work-w1")
                .is_some()
        );
        assert!(cx.debug_bounds("remote-hosts-add").is_some());
        let local = cx
            .debug_bounds("workspace-item-0")
            .expect("local workspace");
        let remote = cx
            .debug_bounds("remote-workspace-row-remote-work-w1")
            .expect("remote workspace row");
        // Same row height and left edge as a local workspace header.
        assert_eq!(remote.size.height, local.size.height);
        assert_eq!(remote.origin.x, local.origin.x);
        let toggle = |cx: &mut VisualTestContext| {
            let point = cx
                .debug_bounds("remote-workspace-row-remote-work-w1")
                .expect("remote workspace is visible")
                .center();
            cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        };
        // A remote-only change must invalidate the cached sidebar on its own.
        assert!(
            cx.debug_bounds("remote-session-row-remote-work-1")
                .is_some()
        );
        toggle(cx);
        assert!(
            cx.debug_bounds("remote-session-row-remote-work-1")
                .is_none()
        );
        // Keyboard navigation starts at the clicked header. Enter opens the
        // selected child without changing the local selection.
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert!(
            cx.debug_bounds("remote-session-row-remote-work-1")
                .is_some()
        );
        cx.simulate_keystrokes("right left left");
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert!(
            cx.debug_bounds("remote-session-row-remote-work-1")
                .is_none()
        );
        cx.simulate_keystrokes("right right enter");
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert!(app.read(cx).remote_session_shown("remote-work", "1"));
            assert_eq!(app.read(cx).selected_session, Some(1));
            app.update(cx, |app, cx| {
                app.select_document(crate::app::files::DocumentTab::Chat(1), window, cx)
            });
            let _ = window.draw(cx);
        });
        let point = cx
            .debug_bounds("remote-session-row-remote-work-1")
            .expect("remote row is visible")
            .center();
        cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
            // Opens in the main area as a tab, not a dialog.
            assert!(!window.has_active_dialog(cx));
            let app = app.read(cx);
            assert_eq!(
                app.active_document(),
                Some(crate::app::files::DocumentTab::Remote(1))
            );
            assert_eq!(app.selected_session, Some(1));
            assert_eq!(app.selected_workspace, Some(0));
            assert_eq!(app.input.read(cx).value().as_str(), "local unsent draft");
            assert_eq!(app.drafts[&1], "saved local draft");
            assert_eq!(app.store.workspaces.len(), 2);
            assert_ne!(app.store.workspaces[0].sessions[0].title, "Remote task");
        });
        assert!(cx.debug_bounds("remote-session-reader").is_some());
        cx.update(|window, cx| {
            let target = RemoteSessionId {
                host: HostId("remote-work".into()),
                session: "1".into(),
            };
            let original = app.read(cx).remote.desktop.readers[&target].clone();
            original.update(cx, |reader, cx| {
                reader.set_test_draft("remote draft", window, cx)
            });
            // Leave for the local chat, then reopen: same tab, reader and draft.
            app.update(cx, |app, cx| {
                app.select_document(crate::app::files::DocumentTab::Chat(1), window, cx);
                assert_eq!(app.active_remote, None);
                app.open_remote_session(&target, window, cx);
            });
            let app_ref = app.read(cx);
            let reopened = app_ref.remote.desktop.readers[&target].clone();
            assert_eq!(original.entity_id(), reopened.entity_id());
            assert_eq!(reopened.read(cx).test_draft(cx), "remote draft");
            assert_eq!(
                app_ref
                    .open_tabs
                    .iter()
                    .filter(|tab| matches!(tab, crate::app::files::DocumentTab::Remote(_)))
                    .count(),
                1
            );
            assert_eq!(
                app_ref.input.read(cx).value().as_str(),
                "local unsent draft"
            );
            assert!(!window.has_active_dialog(cx));
            // Closing the tab returns to the local chat but keeps the paused
            // reader, so its draft survives reopening the session.
            let tab = crate::app::files::DocumentTab::Remote(1);
            app.update(cx, |app, cx| app.close_documents(&[tab], window, cx));
            let app_ref = app.read(cx);
            assert!(!app_ref.open_tabs.contains(&tab));
            assert_eq!(app_ref.active_remote, None);
            assert_eq!(
                app_ref.active_document(),
                Some(crate::app::files::DocumentTab::Chat(1))
            );
            assert_eq!(
                app_ref.input.read(cx).value().as_str(),
                "local unsent draft"
            );
            app.update(cx, |app, cx| app.open_remote_session(&target, window, cx));
            let reopened = app.read(cx).remote.desktop.readers[&target].clone();
            assert_eq!(original.entity_id(), reopened.entity_id());
            assert_eq!(reopened.read(cx).test_draft(cx), "remote draft");
            assert!(matches!(
                app.read(cx).active_document(),
                Some(crate::app::files::DocumentTab::Remote(_))
            ));
        });
    }
}
