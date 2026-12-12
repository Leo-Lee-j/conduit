//! Native controller navigation. Local session selection and drafts are untouched.
use super::*;
use crate::remote::{
    client::{Client, HostConfig, Transport, pairing_link},
    host_store::{self, HostStore, SavedHost},
    hosts::{HostId, HostProfile, HostStatus, RemoteSessionId},
};
use std::sync::mpsc;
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
    expanded: HashSet<String>,
    readers: HashMap<RemoteSessionId, Entity<reader::RemoteReader>>,
    workspaces: HashMap<(HostId, String), Entity<workspace::WorkspaceView>>,
    notices: remote::notices::Tracker,
    /// Main-area tabs: document ID to remote session, and back.
    documents: HashMap<u64, RemoteSessionId>,
    document_ids: HashMap<RemoteSessionId, u64>,
    next_document: u64,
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
                        if !self.remote.hosts.hosts.contains_key(&saved.profile.id) {
                            desktop
                                .expanded
                                .insert(format!("host:{}", saved.profile.id.0));
                        }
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

    fn remote_desktop_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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

    pub(in crate::app) fn remote_hosts_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut body = v_flex()
            .id("remote-hosts-sidebar")
            .debug_selector(|| "remote-hosts-sidebar".into())
            .flex_shrink_0()
            .min_w_0()
            .border_t_1()
            .border_color(rgb(palette().border))
            .px_2()
            .py_1()
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_sm().font_semibold().child(text("hosts")))
                    .child(
                        Button::new("remote-hosts-add")
                            .debug_selector(|| "remote-hosts-add".into())
                            .icon(IconName::Plus)
                            .small()
                            .ghost()
                            .tooltip(text("add_host"))
                            .accessibility_label(text("add_host"))
                            .disabled(!self.writable || self.closing)
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.remote_desktop_dialog(window, cx)
                            })),
                    ),
            );
        let mut list = v_flex()
            .id("remote-hosts-list")
            .max_h(px(260.))
            .overflow_y_scroll()
            .gap_1();
        for (id, host) in &self.remote.hosts.hosts {
            let host_key = format!("host:{}", id.0);
            let expanded = self.remote.desktop.expanded.contains(&host_key);
            let toggle_key = host_key.clone();
            let refresh_id = id.clone();
            list = list.child(
                h_flex()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(host_key))
                            .ghost()
                            .small()
                            .label(format!(
                                "{} · {}",
                                host.profile.name,
                                status_text(&host.status)
                            ))
                            .selected(expanded)
                            .flex_1()
                            .min_w_0()
                            .tooltip(
                                host.error
                                    .clone()
                                    .unwrap_or_else(|| host.profile.origin.clone()),
                            )
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if !app.remote.desktop.expanded.remove(&toggle_key) {
                                    app.remote.desktop.expanded.insert(toggle_key.clone());
                                }
                                app.notify_remote_desktop(cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("refresh-{}", id.0)))
                            .small()
                            .ghost()
                            .label(text("refresh"))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(saved) = app
                                    .remote
                                    .desktop
                                    .store
                                    .hosts
                                    .iter()
                                    .find(|h| h.profile.id == refresh_id)
                                {
                                    app.remote.hosts.start_sync(saved);
                                    app.notify_remote_desktop(cx);
                                }
                            })),
                    ),
            );
            if !expanded {
                continue;
            }
            if host.snapshot.workspaces.is_empty() {
                list = list.child(
                    div()
                        .pl_3()
                        .text_xs()
                        .text_color(rgb(palette().muted))
                        .child(text("no_workspaces")),
                );
            }
            for workspace in &host.snapshot.workspaces {
                let Some(wid) = workspace["id"].as_str() else {
                    continue;
                };
                let key = format!("workspace:{}:{wid}", id.0);
                let selector = format!("remote-workspace-{}-{wid}", id.0);
                let open = self.remote.desktop.expanded.contains(&key);
                let toggle_key = key.clone();
                list = list.child(
                    div().pl_2().child(
                        Button::new(SharedString::from(key))
                            .debug_selector(move || selector.clone())
                            .small()
                            .ghost()
                            .w_full()
                            .label(workspace["name"].as_str().unwrap_or(wid).to_owned())
                            .selected(open)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if !app.remote.desktop.expanded.remove(&toggle_key) {
                                    app.remote.desktop.expanded.insert(toggle_key.clone());
                                }
                                app.notify_remote_desktop(cx);
                            })),
                    ),
                );
                if !open {
                    continue;
                }
                let manage_host = id.clone();
                let manage_workspace = wid.to_owned();
                let manage_name = workspace["name"].as_str().unwrap_or(wid).to_owned();
                list = list.child(
                    div().pl_4().child(
                        Button::new(SharedString::from(format!("remote-manage-{}-{wid}", id.0)))
                            .small()
                            .ghost()
                            .label(text("manage_sessions"))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.open_remote_workspace(
                                    &manage_host,
                                    manage_workspace.clone(),
                                    manage_name.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    ),
                );
                let sessions = host
                    .snapshot
                    .sessions
                    .get(wid)
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                if sessions.is_empty() {
                    list = list.child(
                        div()
                            .pl_4()
                            .text_xs()
                            .text_color(rgb(palette().muted))
                            .child(text("no_sessions")),
                    );
                }
                for session in sessions {
                    let Some(sid) = session["id"].as_str() else {
                        continue;
                    };
                    let target = RemoteSessionId {
                        host: id.clone(),
                        session: sid.to_owned(),
                    };
                    let title = session["title"].as_str().unwrap_or(sid).to_owned();
                    let selector = format!("remote-session-{}-{sid}", id.0);
                    let state = reader::session_state(session);
                    list = list.child(
                        div().pl_4().child(
                            Button::new(SharedString::from(format!(
                                "remote-session-{}-{sid}",
                                id.0
                            )))
                            .debug_selector(move || selector.clone())
                            .small()
                            .ghost()
                            .w_full()
                            .label(format!("{title} · {state}"))
                            .tooltip(title)
                            .on_click(cx.listener(
                                move |app, _, window, cx| {
                                    app.open_remote_session(&target, window, cx);
                                },
                            )),
                        ),
                    );
                }
            }
        }
        if let Some(error) = &self.remote.desktop.error {
            list = list.child(
                div()
                    .text_xs()
                    .text_color(rgb(palette().danger_text))
                    .child(error.clone()),
            );
        }
        body = body.child(list);
        body.into_any_element()
    }

    /// Opens a remote session as a main-area tab. Local selection and drafts
    /// are untouched; only the reader for the shown tab keeps polling.
    pub(in crate::app) fn open_remote_session(
        &mut self,
        target: &RemoteSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self
            .remote
            .desktop
            .store
            .hosts
            .iter()
            .find(|h| h.profile.id == target.host)
            .cloned()
        else {
            return;
        };
        for view in self.remote.desktop.workspaces.values() {
            view.update(cx, |view, cx| view.suspend(cx));
        }
        let session = target.session.clone();
        let desktop = &mut self.remote.desktop;
        desktop
            .readers
            .entry(target.clone())
            .or_insert_with(|| cx.new(|cx| reader::RemoteReader::new(saved, session, window, cx)));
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

    fn remote_document_reader(&self, id: u64) -> Option<&Entity<reader::RemoteReader>> {
        let target = self.remote.desktop.documents.get(&id)?;
        self.remote.desktop.readers.get(target)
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
        let title = self
            .remote_document_reader(id)
            .and_then(|reader| reader.read(cx).title())
            .unwrap_or_else(|| target.session.clone());
        (title, host)
    }

    pub(in crate::app) fn close_remote_document(&mut self, id: u64, cx: &mut Context<Self>) {
        let desktop = &mut self.remote.desktop;
        let Some(target) = desktop.documents.remove(&id) else {
            return;
        };
        desktop.document_ids.remove(&target);
        if let Some(reader) = desktop.readers.remove(&target) {
            reader.update(cx, |reader, cx| reader.disconnect(cx));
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
                app.remote
                    .desktop
                    .expanded
                    .insert("host:remote-work".into());
                app.remote
                    .desktop
                    .expanded
                    .insert("workspace:remote-work:w1".into());
                app.notify_remote_desktop(cx);
            })
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            let _ = window.draw(cx);
        });
        assert!(cx.debug_bounds("remote-hosts-sidebar").is_some());
        let toggle = |cx: &mut VisualTestContext| {
            let point = cx
                .debug_bounds("remote-workspace-remote-work-w1")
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
        toggle(cx);
        assert!(cx.debug_bounds("remote-session-remote-work-1").is_none());
        toggle(cx);
        let point = cx
            .debug_bounds("remote-session-remote-work-1")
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
            // Closing the tab releases its reader and returns to the local chat.
            let tab = crate::app::files::DocumentTab::Remote(1);
            app.update(cx, |app, cx| app.close_documents(&[tab], window, cx));
            let app_ref = app.read(cx);
            assert!(!app_ref.remote.desktop.readers.contains_key(&target));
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
        });
    }
}
