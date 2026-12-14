//! Desktop-side command bridge. HTTP handlers cannot access the Store or start a CLI.

use super::*;
use crate::{
    persistence::SaveReceipt,
    remote::{self, ApprovalAction, Fault, Host, Read, Reply, Request, Write},
};
use gpui_kit::component::{
    setting::{SettingField, SettingGroup, SettingItem},
    tooltip::Tooltip,
};
use serde_json::{Value, json};
mod activity;
mod desktop;
mod devices;
mod diffs;
mod messages;
mod pairing;
mod permissions;
mod scope;
use remote::scope::WorkspaceScope;
mod tailscale;

#[derive(Default)]
pub(super) struct RemoteUi {
    hosts: remote::hosts::RemoteHostManager,
    desktop: desktop::DesktopRemote,
    pub(super) completions: remote::notices::CompletionLog,
    server: Option<Serving>,
    paired_devices: Vec<remote::PairedDevice>,
    device_scope_edit: Option<DeviceScopeEdit>,
    pairing_qr: Option<pairing::PairingQr>,
    pairing_read_only: bool,
    pairing_scope: WorkspaceScope,
    pending: Vec<PendingSave>,
    diff_jobs: usize,
    error: Option<String>,
    activity: HashMap<String, remote::activity::Observation>,
    activity_interests: HashMap<String, Instant>,
    activity_reader: Option<remote::activity::Reader>,
    activity_pending: bool,
    activity_checked: Option<Instant>,
    tailscale_task: Option<remote::tailscale::Task>,
    tailscale_probe: Option<remote::tailscale::Probe>,
    tailscale_status: Option<String>,
    tailscale_authorization: Option<String>,
    advanced: bool,
    restore_checked: bool,
}

struct Serving {
    host: Host,
    revision: u64,
    last_publish: Instant,
    last_live: Instant,
}

#[derive(Clone)]
struct DeviceScopeEdit {
    epoch: String,
    device: String,
    original: WorkspaceScope,
    draft: WorkspaceScope,
}

impl RemoteUi {
    /// Stops serving but keeps a saved Tailscale pairing for the next launch.
    pub(super) fn stop(&mut self) {
        self.tailscale_task = None;
        self.paired_devices.clear();
        self.device_scope_edit = None;
        self.pairing_qr = None;
        if let Some(server) = self.server.take() {
            server.host.stop();
        }
    }

    /// Stops serving and forgets all paired devices, including saved authorization.
    pub(super) fn revoke(&mut self) {
        self.tailscale_task = None;
        self.paired_devices.clear();
        self.device_scope_edit = None;
        self.pairing_qr = None;
        self.error = None;
        if let Some(server) = self.server.take()
            && let Err(error) = server.host.revoke()
        {
            self.error = Some(error.to_string());
        }
    }

    pub(super) fn workspaces_changed(&self) {
        if let Some(server) = &self.server {
            server.host.changed();
        }
    }
}

impl Drop for RemoteUi {
    fn drop(&mut self) {
        self.stop();
    }
}

pub(in crate::app) struct RemoteSend {
    host: Host,
    operation: String,
    run: String,
}

impl RemoteSend {
    pub(in crate::app) fn complete(self, id: u64) {
        self.host.complete(
            &self.operation,
            Ok(json!({"session_id": id.to_string(), "run_id": self.run, "saved": true})),
        );
    }
    pub(in crate::app) fn fail(self, withdrawn: bool) {
        let fault = if withdrawn {
            Fault::conflict("The message was stopped before it was sent.")
        } else {
            Fault::save_failed()
        };
        self.host.complete(&self.operation, Err(fault));
    }
}

struct PendingSave {
    host: Host,
    operation: String,
    receipt: SaveReceipt,
    change: SavedChange,
}

struct MetadataBefore {
    title: String,
    pinned: bool,
    archived: bool,
    restored_at: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SettingsBefore(remote::settings::Settings);

struct RemoteModelChoices {
    channel: ModelChannel,
    label: String,
    models: Vec<models::ModelOption>,
}

impl MetadataBefore {
    fn new(session: &SessionRecord, restored_at: Option<u64>) -> Self {
        Self {
            title: session.title.clone(),
            pinned: session.pinned,
            archived: session.archived,
            restored_at,
        }
    }
}

enum SavedChange {
    Settings {
        before: SettingsBefore,
        applied: SettingsBefore,
    },
    SessionDefaults {
        engine: Provider,
        before: Option<crate::store::SessionDefaults>,
        applied: crate::store::SessionDefaults,
    },
    ModelService {
        id: String,
        index: usize,
        before: Option<Box<crate::providers::ModelProvider>>,
        applied: Option<Box<crate::providers::ModelProvider>>,
    },
    Created {
        id: u64,
        revision: u64,
        workspace: String,
        engine: String,
    },
    Metadata {
        id: u64,
        revision: u64,
        before: MetadataBefore,
        applied: MetadataBefore,
    },
    Model {
        id: u64,
        before: ComposerSelection,
        applied: String,
    },
    Permission {
        id: u64,
        before: PermissionLevel,
        applied: PermissionLevel,
        superseded: bool,
    },
}

impl SavedChange {
    fn id(&self) -> Option<u64> {
        match self {
            Self::Settings { .. } | Self::SessionDefaults { .. } | Self::ModelService { .. } => {
                None
            }
            Self::Created { id, .. }
            | Self::Metadata { id, .. }
            | Self::Model { id, .. }
            | Self::Permission { id, .. } => Some(*id),
        }
    }
}

fn engine_id(engine: Provider) -> String {
    format!("{engine:?}").to_ascii_lowercase()
}

fn version(host: &Host, id: u64, revision: u64) -> String {
    format!("\"{}-{id}-{revision}\"", host.epoch())
}

fn settings_version(host: &Host, settings: &remote::settings::Settings) -> String {
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    serde_json::to_string(settings)
        .expect("remote settings are serializable")
        .hash(&mut hash);
    format!("\"{}-settings-{:x}\"", host.epoch(), hash.finish())
}

fn session_defaults_version(
    host: &Host,
    engine: Provider,
    channel: &remote::settings::DefaultChannelId,
    model: Option<&str>,
    choices: &[remote::settings::DefaultChannel],
) -> String {
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    serde_json::to_string(&(engine_id(engine), channel, model, choices))
        .expect("remote session defaults are serializable")
        .hash(&mut hash);
    format!("\"{}-defaults-{:x}\"", host.epoch(), hash.finish())
}

fn model_service_version(host: &Host, provider: &crate::providers::ModelProvider) -> String {
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    serde_json::to_string(provider)
        .expect("model service is serializable")
        .hash(&mut hash);
    format!("\"{}-provider-{:x}\"", host.epoch(), hash.finish())
}

fn same_model_service(
    left: Option<&crate::providers::ModelProvider>,
    right: Option<&crate::providers::ModelProvider>,
) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => {
            serde_json::to_vec(left).ok() == serde_json::to_vec(right).ok()
        }
        (None, None) => true,
        _ => false,
    }
}

fn apply_remote_credential(
    provider: &mut crate::providers::ModelProvider,
    credential: remote::settings::CredentialWrite,
    creating: bool,
) -> Result<(), Fault> {
    use remote::settings::CredentialWrite;
    match credential {
        CredentialWrite::Keep {} if !creating => {}
        CredentialWrite::Keep {} => return Err(invalid_model_service()),
        CredentialWrite::Set { value } => {
            provider.protected_api_key = Some(
                crate::providers::credentials::protect(&value)
                    .map_err(|_| invalid_model_service())?,
            );
            provider.api_key_env.clear();
        }
        CredentialWrite::UseEnv { name } => {
            provider.protected_api_key = None;
            provider.api_key_env = name;
        }
        CredentialWrite::Clear {} => {
            provider.protected_api_key = None;
            provider.api_key_env.clear();
        }
    }
    Ok(())
}

fn invalid_model_service() -> Fault {
    Fault::new(
        422,
        "validation_failed",
        "Check the model service fields and credential settings.",
    )
}

fn metadata_version(host: &Host, session: &SessionRecord) -> String {
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    (session.title.as_str(), session.pinned, session.archived).hash(&mut hash);
    version(host, session.id, hash.finish())
}

fn workspace_id(_host: &Host, path: &Path) -> String {
    workspace_key(path)
}

fn workspace_key(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    // Stable across listener/application restarts and independent of list order.
    // The epoch still guards mutations; this ID is only a workspace address.
    let mut hash = Sha256::new();
    hash.update(b"conduit-remote-workspace-v1\0");
    hash.update(Store::path().to_string_lossy().as_bytes());
    hash.update(b"\0");
    hash.update(path.to_string_lossy().as_bytes());
    format!("w-{:x}", hash.finalize())
}

fn model_fingerprint(session: &SessionRecord) -> String {
    serde_json::to_string(&(
        session.provider,
        &session.channel,
        &session.model,
        session.reasoning_effort,
        &session.opencode,
    ))
    .expect("model selection is serializable")
}

fn model_version(host: &Host, session: &SessionRecord) -> String {
    use std::hash::{Hash, Hasher};
    let mut hash = std::hash::DefaultHasher::new();
    model_fingerprint(session).hash(&mut hash);
    version(host, session.id, hash.finish())
}

fn shortened(text: &str, length: usize) -> (&str, bool) {
    if text.len() <= length {
        return (text, false);
    }
    (&text[..text.floor_char_boundary(length)], true)
}

/// The same failure card the desktop shows: classified title, one-line cause,
/// guidance, and bounded raw details. Engine diagnostics are engine output,
/// like assistant replies; Conduit-held credentials never enter them.
fn remote_error(messages: &[ChatItem], index: usize) -> Value {
    let item = &messages[index];
    let raw = if item.detail.trim().is_empty() {
        item.text.as_str()
    } else {
        item.detail.as_str()
    };
    let recovered = crate::failure::recovered(messages, index);
    let (title, guidance) = if recovered {
        (
            conduit::i18n::text_static("chat.the_engine_encountered_a_problem_then_resumed"),
            conduit::i18n::text_static("failure.recovered_guidance"),
        )
    } else {
        (
            crate::failure::failure_title(raw),
            crate::failure::failure_guidance(raw),
        )
    };
    let summary = crate::failure::failure_summary(raw);
    let (detail, detail_truncated) = shortened(raw.trim(), 8 * 1024);
    let detail = (!detail.is_empty() && detail != summary.trim()).then_some(detail);
    json!({"title": title, "summary": summary, "guidance": guidance, "recovered": recovered,
        "detail": detail, "detail_truncated": detail.is_some() && detail_truncated})
}

fn remote_dialog_title() -> Div {
    h_flex()
        .gap_2()
        .child(conduit::i18n::text("remote.title"))
        .child(
            div()
                .id("remote-help")
                .debug_selector(|| "remote-help".into())
                .tab_index(0)
                .role(Role::Group)
                .aria_label(conduit::i18n::text("remote.help"))
                .size(px(22.))
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_default()
                .focus_visible(|hint| hint.bg(rgb(palette().surface_hover)))
                .tooltip(|window, cx| {
                    Tooltip::element(|window, _| {
                        v_flex()
                            .id("remote-help-content")
                            .debug_selector(|| "remote-help-content".into())
                            .w(px(400.).min((window.viewport_size().width - px(80.)).max(px(0.))))
                            .max_h((window.viewport_size().height - px(80.)).max(px(0.)))
                            .overflow_y_scroll()
                            .py_1()
                            .gap_2()
                            .text_size(ui_text_size(12.))
                            .font_normal()
                            .line_height(relative(1.5))
                            .whitespace_normal()
                            .child(conduit::i18n::text("remote.help_lan"))
                            .child(conduit::i18n::text("remote.help_tailscale"))
                            .child(conduit::i18n::text("remote.help_origin"))
                            .child(conduit::i18n::text("remote.help_pair"))
                            .child(conduit::i18n::text("remote.scope"))
                    })
                    .build(window, cx)
                })
                .child(
                    Icon::new(FullIconName::CircleAlert)
                        .size(px(16.))
                        .text_color(rgb(palette().muted)),
                ),
        )
}

impl ConduitApp {
    fn remote_writable(&self) -> bool {
        self.writable
            && !self.closing
            && self.startup.is_none()
            && !self.updater.exiting
            && !self.updater.preparing()
    }

    pub(super) fn remote_start(
        &mut self,
        origin: &str,
        cx: &mut Context<Self>,
    ) -> std::io::Result<()> {
        // Tests must never read or write the real data directory.
        let access = (!cfg!(test)).then(remote::access::path);
        self.remote_start_with(|| Host::start(origin, access), cx)
    }

    pub(super) fn remote_start_lan(&mut self, cx: &mut Context<Self>) -> std::io::Result<()> {
        self.remote_start_with(Host::start_lan, cx)
    }

    fn remote_start_with(
        &mut self,
        start: impl FnOnce() -> std::io::Result<(Host, async_channel::Receiver<Request>)>,
        cx: &mut Context<Self>,
    ) -> std::io::Result<()> {
        if !self.remote_writable() {
            return Err(std::io::Error::other(
                "Wait for the desktop to finish loading.",
            ));
        }
        if self
            .remote
            .server
            .as_ref()
            .is_some_and(|server| server.host.active())
        {
            return Err(std::io::Error::other(
                "Stop the current Web control session first.",
            ));
        }
        let (host, requests) = start()?;
        if self.remote.pairing_read_only {
            host.set_pairing_control(true, false);
        }
        host.set_pairing_scope(&WorkspaceScope::All {}, self.remote.pairing_scope.clone());
        self.remote.pairing_qr = None;
        self.remote.server = Some(Serving {
            host: host.clone(),
            revision: self.session_control.global_revision,
            last_publish: Instant::now(),
            last_live: Instant::now(),
        });
        cx.spawn(async move |this, cx| {
            while let Ok(request) = requests.recv().await {
                if this
                    .update_in(cx, |app, window, cx| {
                        app.remote_request(&host, request, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Ok(())
    }

    fn remote_request(
        &mut self,
        host: &Host,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let active = self
            .remote
            .server
            .as_ref()
            .is_some_and(|server| server.host.epoch() == host.epoch() && server.host.active());
        match request {
            Request::Read {
                device,
                query,
                reply,
            } => {
                if reply.is_closed() {
                    return;
                }
                if !active || !host.authorized(&device) {
                    let _ = reply.send(Err(Fault::unavailable()));
                } else if let Some(scope) = host.device_scope(&device) {
                    let is_settings = matches!(
                        &query,
                        Read::Catalog { full: true }
                            | Read::Settings
                            | Read::SessionDefaults(_)
                            | Read::Providers { .. }
                            | Read::Provider(_)
                    );
                    if is_settings && host.device_configure(&device) != Some(true) {
                        let _ = reply.send(Err(Fault::new(
                            403,
                            "configure_denied",
                            "This device cannot change desktop preferences.",
                        )));
                    } else if let Err(error) = self.remote_scope_read(host, &scope, &query) {
                        let _ = reply.send(Err(error));
                    } else if let Read::ToolDiff(target) = query {
                        self.remote_tool_diff(host, device, target, reply, cx);
                    } else {
                        let result = self.remote_scoped_read(host, &scope, query, cx);
                        let result = if host.device_configure(&device).is_none() {
                            Err(Fault::unavailable())
                        } else if is_settings && host.device_configure(&device) != Some(true) {
                            Err(Fault::new(
                                403,
                                "configure_denied",
                                "This device cannot change desktop preferences.",
                            ))
                        } else {
                            result
                        };
                        let _ = reply.send(result);
                    }
                } else {
                    let _ = reply.send(Err(Fault::unavailable()));
                }
            }
            Request::Write {
                device,
                operation,
                command,
            } => {
                if !active || !self.remote_writable() || !host.can_apply(&device, &operation) {
                    host.fail_queued(&operation, Fault::unavailable());
                    return;
                }
                let permitted = host
                    .device_scope(&device)
                    .ok_or_else(Fault::unavailable)
                    .and_then(|scope| self.remote_scope_write(host, &scope, &command));
                if let Err(error) = permitted {
                    host.fail_queued(&operation, error);
                    return;
                }
                let result = match command {
                    Write::Settings { version, patch } => {
                        self.remote_set_settings(host, &operation, &version, patch, window, cx)
                    }
                    Write::SessionDefaults {
                        engine,
                        version,
                        patch,
                    } => self
                        .remote_set_session_defaults(host, &operation, engine, &version, patch, cx),
                    Write::CreateProvider(patch) => {
                        self.remote_create_model_service(host, &operation, patch, cx)
                    }
                    Write::PatchProvider { id, version, patch } => {
                        self.remote_patch_model_service(host, &operation, &id, &version, patch, cx)
                    }
                    Write::DeleteProvider { id, version } => {
                        self.remote_delete_model_service(host, &operation, &id, &version, cx)
                    }
                    command => self.remote_write(host, &operation, command, cx),
                };
                match result {
                    Ok(Some(result)) => host.complete(&operation, Ok(result)),
                    Ok(None) => {}
                    Err(error) => host.complete(&operation, Err(error)),
                }
            }
        }
    }

    #[cfg(test)]
    fn remote_read(&mut self, host: &Host, query: Read, cx: &mut Context<Self>) -> Reply {
        self.remote_scoped_read(host, &WorkspaceScope::All {}, query, cx)
    }

    fn remote_scoped_read(
        &mut self,
        host: &Host,
        scope: &WorkspaceScope,
        query: Read,
        cx: &mut Context<Self>,
    ) -> Reply {
        self.remote_scope_read(host, scope, &query)?;
        self.watch_remote_activity(host, &query, cx);
        match query {
            Read::System => Ok(
                json!({"api_version": "v1", "host_epoch": host.epoch(), "server_time": remote::now(),
                "writable": self.remote_writable(), "scope": scope.label(), "workspace_scope": scope, "desktop_pid": std::process::id(),
                "desktop_version": env!("CARGO_PKG_VERSION"), "desktop_profile": if cfg!(debug_assertions) {"development"} else {"installed"},
                "notifications": self.remote_scope_notifications(host, scope),
                "session_management": {"version": 1},
                "transcript": {"version": 1},
                "session_permissions": {"version": 1},
                "engines": Provider::ALL.map(|engine| json!({"id": engine_id(engine), "name": engine.label(),
                    "model_services": engine.descriptor().capabilities.model_services}))}),
            ),
            Read::Catalog { full } => self.remote_catalog(host, scope, full),
            Read::Settings => {
                let settings = remote::settings::Settings {
                    language: self.store.ui.language.as_str().to_owned(),
                    auto_rename: self.store.ui.auto_rename,
                    default_session_permission: self.store.ui.default_session_permission,
                };
                let version = settings_version(host, &settings);
                let languages: Vec<_> = conduit::i18n::languages()
                    .iter()
                    .map(|language| json!({"id": language.id, "name": language.name}))
                    .collect();
                Ok(json!({"version": version, "language": settings.language,
                    "auto_rename": settings.auto_rename,
                    "default_session_permission": settings.default_session_permission,
                    "languages": languages}))
            }
            Read::SessionDefaults(engine) => {
                let defaults = self.remote_session_defaults(host, engine)?;
                serde_json::to_value(defaults).map_err(|_| Fault::unavailable())
            }
            Read::Providers { offset, limit } => {
                let total = self.store.providers.len();
                let start = offset.min(total);
                let end = start.saturating_add(limit.min(100)).min(total);
                let mut model_count = 0usize;
                let items = self.store.providers[start..end]
                    .iter()
                    .map(|provider| {
                        model_count = model_count.saturating_add(provider.models.len());
                        if model_count > 4096 || provider.models.len() > 1000 {
                            return Err(Fault::unavailable());
                        }
                        self.remote_model_service(host, provider)
                    })
                    .collect::<Result<Vec<_>, Fault>>()?;
                Ok(serde_json::to_value(remote::settings::ProviderPage {
                    items,
                    next_cursor: (end < total).then(|| end.to_string()),
                })
                .map_err(|_| Fault::unavailable())?)
            }
            Read::Provider(id) => {
                let provider = self
                    .store
                    .providers
                    .iter()
                    .find(|provider| provider.id == id)
                    .ok_or_else(Fault::missing)?;
                serde_json::to_value(self.remote_model_service(host, provider)?)
                    .map_err(|_| Fault::unavailable())
            }
            Read::Workspaces { offset } => {
                let workspaces: Vec<_> = self
                    .store
                    .workspaces
                    .iter()
                    .filter(|workspace| scope.allows(&workspace_id(host, &workspace.path)))
                    .collect();
                let items: Vec<_> = workspaces.iter().skip(offset).take(remote::PAGE_SIZE)
                    .map(|workspace| json!({"id": workspace_id(host, &workspace.path), "name": workspace.name(),
                        "session_count": workspace.visible_sessions().count(),
                        "running_count": workspace.visible_sessions().filter(|session| self.session_busy(session.id) || self.remote_external_state(session) == Some("external_running")).count()}))
                    .collect();
                let next = offset.saturating_add(items.len());
                Ok(
                    json!({"items": items, "next_cursor": (next < workspaces.len()).then(|| next.to_string())}),
                )
            }
            Read::Sessions {
                workspace: id,
                archived,
                offset,
            } => {
                let index = self.remote_workspace(host, &id)?;
                let workspace = &self.store.workspaces[index];
                let mut sessions: Vec<_> = workspace
                    .visible_sessions()
                    .filter(|session| session.archived == archived)
                    .collect();
                sessions.sort_unstable_by_key(|session| {
                    std::cmp::Reverse((session.pinned, session.last_activity_at(), session.id))
                });
                let items: Vec<_> = sessions
                    .iter()
                    .skip(offset)
                    .take(remote::PAGE_SIZE)
                    .map(|session| self.remote_session(host, session))
                    .collect();
                let next = offset.saturating_add(items.len());
                Ok(
                    json!({"items": items, "next_cursor": (next < sessions.len()).then(|| next.to_string())}),
                )
            }
            Read::Session(id) => Ok(self.remote_session(host, self.remote_target(id)?)),
            Read::Models(id) => self.remote_models(host, id),
            Read::Permission(id) => self.remote_permission(host, id),
            Read::Metadata(id) => {
                let session = self.remote_target(id)?;
                let version = metadata_version(host, session);
                Ok(
                    json!({"session_id": id.to_string(), "version": version, "title": shortened(&session.title, 512).0,
                    "pinned": session.pinned, "archived": session.archived}),
                )
            }
            Read::Approvals(id) => {
                self.remote_target(id)?;
                let approvals = self
                    .session_control
                    .runs
                    .get(&id)
                    .filter(|run| !run.runtime.is_cancelled())
                    .map(|run| {
                        run.approvals
                            .front()
                            .map(|approval| {
                                let questions = approval.questions();
                                let supported = !approval.is_user_input()
                                    || remote_question_supported(approval);
                                let ticket = approval.id.clone();
                                json!({
                                    "id": ticket,
                                    "title": shortened(&approval.title, 512).0,
                                    "detail": shortened(&approval.detail, 8192).0,
                                    "kind": if approval.is_user_input() { "question" } else { "decision" },
                                    "allow_once": approval.allow_once,
                                    "submitted": run.approvals.is_submitted(&approval.id),
                                    "supported": supported,
                                    "questions": questions.iter().take(50).map(|question| json!({
                                        "id": shortened(&question.id, 128).0,
                                        "header": shortened(&question.header, 256).0,
                                        "question": shortened(&question.question, 2048).0,
                                        "options": question.options.iter().take(100).map(|(label, description)| json!({
                                            "label": shortened(label, 512).0,
                                            "description": shortened(description, 1024).0
                                        })).collect::<Vec<_>>(),
                                        "multiple": question.multiple,
                                        "custom": question.custom,
                                        "secret": question.secret
                                    })).collect::<Vec<_>>()
                                })
                            })
                            .into_iter()
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default();
                Ok(json!({"session_id": id.to_string(), "items": approvals}))
            }
            Read::Messages {
                session: id,
                before,
                tools,
                full,
            } => {
                let session = self.remote_target(id)?;
                if !session.transcript.loaded {
                    if self.transcripts.errors.contains_key(&id) {
                        return Ok(
                            json!({"items": [], "next_cursor": null, "transcript_state": "failed"}),
                        );
                    }
                    self.request_transcript(id, cx);
                    return Ok(
                        json!({"items": [], "next_cursor": null, "transcript_state": "loading"}),
                    );
                }
                Ok(messages::page(&session.messages, before, tools, full))
            }
            // Diff parsing is dispatched separately to the bounded background worker.
            Read::ToolDiff(_) => Err(Fault::unavailable()),
        }
    }

    fn remote_workspace(&self, host: &Host, id: &str) -> Result<usize, Fault> {
        self.store
            .workspaces
            .iter()
            .position(|workspace| workspace_id(host, &workspace.path) == id)
            .ok_or_else(Fault::missing)
    }

    fn remote_model_choices(&self, id: u64) -> Result<Vec<RemoteModelChoices>, Fault> {
        let session = self.remote_target(id)?;
        let engine = session.provider;
        let binding = self
            .composer_binding_for_session(id, self.input.clone())
            .ok_or_else(Fault::missing)?;
        let mut channels = vec![ModelChannel::Cli];
        if engine.descriptor().capabilities.model_services {
            channels.extend(
                self.store
                    .providers
                    .iter()
                    .filter(|provider| provider.engine == engine)
                    .map(|provider| ModelChannel::Provider(provider.id.clone())),
            );
        }
        if !channels.contains(&session.channel) {
            channels.push(session.channel.clone());
        }
        Ok(channels
            .into_iter()
            .map(|channel| {
                let (_, mut models) = self.composer_channel_models(&binding, engine, &channel);
                if channel == ModelChannel::Cli
                    && models.is_empty()
                    && matches!(
                        engine,
                        Provider::OpenCode | Provider::Qoder | Provider::Gemini
                    )
                {
                    models = self
                        .native_model_preferences(engine)
                        .merge(&session.opencode.models(), false);
                }
                if channel == session.channel
                    && let Some(id) = &session.model
                {
                    models::push_model(
                        &mut models,
                        id,
                        id,
                        conduit::i18n::text_static("model_picker.current_session_model"),
                    );
                }
                RemoteModelChoices {
                    label: self.channel_label(engine, &channel),
                    channel,
                    models,
                }
            })
            .collect())
    }

    fn remote_session_defaults(
        &self,
        host: &Host,
        engine: Provider,
    ) -> Result<remote::settings::Defaults, Fault> {
        let defaults = self
            .store
            .session_defaults
            .get(&engine)
            .cloned()
            .unwrap_or_default();
        let mut channels = vec![ModelChannel::Cli];
        if engine.descriptor().capabilities.model_services {
            channels.extend(
                self.store
                    .providers
                    .iter()
                    .filter(|provider| provider.engine == engine)
                    .map(|provider| ModelChannel::Provider(provider.id.clone())),
            );
        }
        let selected_wire =
            remote::settings::DefaultChannelId::from_model(&defaults.channel, engine);
        if !channels.iter().any(|channel| {
            remote::settings::DefaultChannelId::from_model(channel, engine) == selected_wire
        }) {
            channels.push(defaults.channel.clone());
        }
        let mut unique = Vec::new();
        for channel in channels {
            let wire = remote::settings::DefaultChannelId::from_model(&channel, engine);
            if !unique.iter().any(|item: &ModelChannel| {
                remote::settings::DefaultChannelId::from_model(item, engine) == wire
            }) {
                unique.push(channel);
            }
        }
        let channels = unique;
        if channels.len() > 128 {
            return Err(Fault::unavailable());
        }
        let mut total_models = 0usize;
        let channels = channels
            .into_iter()
            .map(|channel| {
                let (_, mut models) = self.channel_models(engine, &channel);
                let is_selected = remote::settings::DefaultChannelId::from_model(&channel, engine)
                    == selected_wire;
                if is_selected
                    && let Some(id) = defaults.model.as_deref()
                    && !models.iter().any(|model| model.id == id)
                {
                    models.push(models::ModelOption {
                        id: id.to_owned(),
                        label: id.to_owned(),
                        note: String::new(),
                        context_window: None,
                    });
                }
                total_models = total_models.saturating_add(models.len());
                if total_models > 4096
                    || models.iter().any(|model| {
                        model.id.is_empty()
                            || model.id.len() > 512
                            || model.id.chars().any(char::is_whitespace)
                            || model.id.chars().any(char::is_control)
                            || model.label.len() > 1024
                            || model.label.chars().any(char::is_control)
                    })
                {
                    return Err(Fault::unavailable());
                }
                let name = self.channel_label(engine, &channel);
                if name.is_empty() || name.len() > 1024 || name.chars().any(char::is_control) {
                    return Err(Fault::unavailable());
                }
                Ok(remote::settings::DefaultChannel {
                    id: remote::settings::DefaultChannelId::from_model(&channel, engine),
                    name,
                    models: models
                        .into_iter()
                        .map(|model| remote::settings::DefaultModel {
                            id: model.id,
                            name: model.label,
                        })
                        .collect(),
                })
            })
            .collect::<Result<Vec<_>, Fault>>()?;
        let response_channel =
            remote::settings::DefaultChannelId::from_model(&defaults.channel, engine);
        let version = session_defaults_version(
            host,
            engine,
            &response_channel,
            defaults.model.as_deref(),
            &channels,
        );
        Ok(remote::settings::Defaults {
            version,
            engine: engine_id(engine),
            channel: response_channel,
            model: defaults.model,
            channels,
        })
    }

    fn remote_model_service(
        &self,
        host: &Host,
        provider: &crate::providers::ModelProvider,
    ) -> Result<remote::settings::Provider, Fault> {
        use crate::providers::ProviderSource;
        if provider.id.is_empty()
            || provider.id.len() > 128
            || provider.name.is_empty()
            || provider.name.len() > 256
            || provider.name.chars().any(char::is_control)
            || provider.base_url.len() > 2048
            || provider.base_url.chars().any(char::is_control)
            || provider.models.len() > 1000
            || provider.models.iter().any(|model| {
                model.is_empty() || model.len() > 128 || model.chars().any(char::is_control)
            })
            || provider.api_key_env.len() > 256
        {
            return Err(Fault::unavailable());
        }
        if crate::providers::discovery::endpoint(&provider.base_url).is_err() {
            return Err(Fault::unavailable());
        }
        let source = match &provider.source {
            ProviderSource::Local => "local",
            ProviderSource::LocalImport { .. } => "local_import",
            ProviderSource::Ccs { .. } => "ccs",
        };
        let mode = if provider.protected_api_key.is_some() {
            remote::settings::CredentialMode::Stored
        } else if !provider.api_key_env.is_empty() {
            remote::settings::CredentialMode::Environment
        } else {
            remote::settings::CredentialMode::None
        };
        let configured = match mode {
            remote::settings::CredentialMode::None => false,
            remote::settings::CredentialMode::Stored => true,
            remote::settings::CredentialMode::Environment => std::env::var(&provider.api_key_env)
                .ok()
                .is_some_and(|value| !value.trim().is_empty()),
        };
        Ok(remote::settings::Provider {
            id: provider.id.clone(),
            version: model_service_version(host, provider),
            engine: engine_id(provider.engine),
            name: provider.name.clone(),
            source: source.into(),
            read_only: !provider.source.is_local(),
            read_only_reason: (!provider.source.is_local())
                .then(|| "This service is managed by its original source.".into()),
            base_url: provider.base_url.clone(),
            models: provider.models.clone(),
            credential: remote::settings::CredentialState {
                mode,
                configured,
                environment_name: (mode == remote::settings::CredentialMode::Environment)
                    .then(|| provider.api_key_env.clone()),
            },
        })
    }

    fn remote_catalog(&self, host: &Host, scope: &WorkspaceScope, full: bool) -> Reply {
        use std::collections::{HashMap, HashSet};
        use std::hash::{Hash, Hasher};
        let scoped_engines = self
            .store
            .workspaces
            .iter()
            .filter(|workspace| scope.allows(&workspace_id(host, &workspace.path)))
            .flat_map(Workspace::visible_sessions)
            .map(|session| session.provider)
            .collect::<HashSet<_>>();
        let engines = Provider::ALL
            .into_iter()
            .filter(|engine| full || scoped_engines.contains(engine))
            .map(|engine| {
                let descriptor = engine.descriptor();
                let mut models: Vec<Value> = Vec::new();
                let mut model_indexes: HashMap<String, usize> = HashMap::new();
                let mut append_model =
                    |channel: ModelChannel, model: crate::models::ModelOption| {
                        let mut selection = ComposerSelection::new(engine);
                        selection.channel = channel;
                        selection.set_model(Some(model.id.clone()));
                        let capabilities = self.reasoning_capabilities(&selection);
                        let supported = capabilities
                            .levels
                            .into_iter()
                            .filter_map(ReasoningEffort::wire)
                            .map(str::to_owned)
                            .collect::<Vec<_>>();
                        if let Some(index) = model_indexes.get(&model.id).copied() {
                            let efforts = models[index]["efforts"].as_array_mut().unwrap();
                            for effort in supported {
                                if !efforts.iter().any(|current| current == &effort) {
                                    efforts.push(json!(effort));
                                }
                            }
                        } else {
                            model_indexes.insert(model.id.clone(), models.len());
                            models.push(
                                json!({"id":model.id, "label":model.label, "efforts":supported}),
                            );
                        }
                    };
                for model in self.managed_native_models(engine, false) {
                    append_model(ModelChannel::Cli, model);
                }
                let provider_ids = self
                    .store
                    .providers
                    .iter()
                    .filter(|provider| {
                        descriptor.capabilities.model_services && provider.engine == engine
                    })
                    .map(|provider| provider.id.clone())
                    .collect::<Vec<_>>();
                if descriptor.capabilities.model_services {
                    for provider in self
                        .store
                        .providers
                        .iter()
                        .filter(|provider| provider.engine == engine)
                    {
                        for model in provider.catalog() {
                            append_model(ModelChannel::Provider(provider.id.clone()), model);
                        }
                    }
                }
                json!({"id": descriptor.id, "label": descriptor.label, "enabled": true,
                    "model_services": descriptor.capabilities.model_services,
                    "permissions": ["read_only", "workspace_write", "full_access"],
                    "models": models, "provider_ids": provider_ids,
                    "question_kinds": descriptor.capabilities.question_kinds})
            })
            .collect::<Vec<_>>();
        let mut hash = std::hash::DefaultHasher::new();
        serde_json::to_string(&engines)
            .map_err(|_| Fault::unavailable())?
            .hash(&mut hash);
        Ok(
            json!({"version": format!("\"{}-catalog-{:x}\"", host.epoch(), hash.finish()), "engines": engines}),
        )
    }

    fn remote_set_session_defaults(
        &mut self,
        host: &Host,
        operation: &str,
        engine: Provider,
        expected: &str,
        patch: remote::settings::DefaultsPatch,
        cx: &mut Context<Self>,
    ) -> Result<Option<Value>, Fault> {
        patch.validate()?;
        let current = self.remote_session_defaults(host, engine)?;
        if expected != current.version {
            return Err(stale());
        }
        if !self.remote_writable() {
            return Err(Fault::unavailable());
        }
        let selected_channel = patch.channel.clone().into_model();
        let Some(channel) = current
            .channels
            .iter()
            .find(|choice| choice.id == patch.channel)
        else {
            return Err(Fault::new(
                422,
                "unknown_service",
                "Select a service configured on the desktop.",
            ));
        };
        match &selected_channel {
            ModelChannel::Cli => {}
            ModelChannel::Provider(id)
                if engine.descriptor().capabilities.model_services
                    && self
                        .store
                        .providers
                        .iter()
                        .any(|provider| provider.engine == engine && provider.id == *id) => {}
            ModelChannel::Provider(_) | ModelChannel::Ccs(_) => {
                return Err(Fault::new(
                    422,
                    "unknown_service",
                    "Select a service configured on the desktop.",
                ));
            }
        }
        if patch
            .model
            .as_ref()
            .is_some_and(|id| !channel.models.iter().any(|model| &model.id == id))
        {
            return Err(Fault::new(
                422,
                "unknown_model",
                "Select a model configured on the desktop.",
            ));
        }
        if current.channel == patch.channel && current.model == patch.model {
            return Err(Fault::conflict(
                "These new-session defaults already have those values.",
            ));
        }
        let before = self.store.session_defaults.get(&engine).cloned();
        let applied = crate::store::SessionDefaults {
            channel: selected_channel,
            model: patch.model,
        };
        self.store.session_defaults.insert(engine, applied.clone());
        let change = SavedChange::SessionDefaults {
            engine,
            before,
            applied,
        };
        let receipt = match self.persist_confirmed() {
            Ok(receipt) => receipt,
            Err(_) => {
                self.rollback_remote_change(change, None, cx);
                return Err(Fault::save_failed());
            }
        };
        host.saving(
            operation,
            json!({"defaults": true, "engine": engine_id(engine)}),
        );
        self.remote.pending.push(PendingSave {
            host: host.clone(),
            operation: operation.into(),
            receipt,
            change,
        });
        cx.notify();
        Ok(None)
    }

    fn remote_reasoning(
        &self,
        session: &SessionRecord,
        channel: &ModelChannel,
        model: Option<&str>,
    ) -> models::reasoning::Capabilities {
        // Match the desktop effort selector. Native variants for other engines
        // are a different protocol and must not be presented as effort levels.
        if !matches!(session.provider, Provider::Claude | Provider::Codex) {
            return Default::default();
        }
        let mut selection = ComposerSelection::from_session(session);
        selection.channel = channel.clone();
        selection.set_model(model.map(str::to_owned));
        self.reasoning_capabilities(&selection)
    }

    fn remote_models(&self, host: &Host, id: u64) -> Reply {
        let choices = self.remote_model_choices(id)?;
        let session = self.remote_target(id)?;
        let reasoning = self.remote_reasoning(session, &session.channel, session.model.as_deref());
        Ok(
            json!({"session_id": id.to_string(), "version": model_version(host, session),
            "engine": engine_id(session.provider), "channel": session.channel, "model": session.model,
            "reasoning_effort": reasoning.constrain(session.reasoning_effort),
            "can_change": self.remote_writable() && !self.session_busy(id) && !self.remote_external_blocked(id)
                && !self.queued_messages.contains_key(&id) && !self.session_control.queue_saves.contains_key(&id)
                && !self.remote.pending.iter().any(|pending| pending.change.id() == Some(id)),
            "channels": choices.into_iter().map(|choice| json!({"id": choice.channel, "name": choice.label,
                "reasoning": self.remote_reasoning(session, &choice.channel, None),
                "models": choice.models.iter().map(|model| json!({"id": model.id, "name": model.label,
                    "reasoning": self.remote_reasoning(session, &choice.channel, Some(&model.id))})).collect::<Vec<_>>()})).collect::<Vec<_>>() }),
        )
    }

    /// The trailing assistant reply of each running session, bounded like history previews.
    fn remote_live_messages(&self) -> std::collections::HashMap<u64, remote::LiveMessage> {
        self.session_control
            .runs
            .keys()
            .filter_map(|&id| {
                let session = self.remote_target(id).ok()?;
                let item = session
                    .messages
                    .last()
                    .filter(|item| item.kind == ItemKind::Assistant)?;
                let (text, truncated) = shortened(&item.text, 32 * 1024);
                Some((
                    id,
                    remote::LiveMessage {
                        workspace: workspace_key(
                            &self.store.workspaces
                                [self.session_control.locate(&self.store.workspaces, id)?.0]
                                .path,
                        ),
                        id: item.key.clone(),
                        run: self.session_control.runs[&id].usage_key.clone(),
                        text: text.to_owned(),
                        truncated,
                    },
                ))
            })
            .collect()
    }

    fn remote_target(&self, id: u64) -> Result<&SessionRecord, Fault> {
        self.session_control
            .locate(&self.store.workspaces, id)
            .map(|(index, row)| &self.store.workspaces[index].sessions[row])
            .filter(|session| !session.is_subagent)
            .ok_or_else(Fault::missing)
    }

    fn remote_session(&self, host: &Host, session: &SessionRecord) -> Value {
        let id = session.id;
        let active = self.session_control.runs.get(&id);
        let state = if let Some(run) = active {
            if run.cleanup_error.is_some() {
                "cleanup_blocked"
            } else if run.runtime.is_cancelled() {
                "cancelling"
            } else if run.pending_save.is_some() {
                "pending_save"
            } else if let Some(approval) = run.approvals.front() {
                if approval.is_user_input() {
                    "waiting_input"
                } else {
                    "waiting_approval"
                }
            } else {
                "running"
            }
        } else if self.remote_permission_save_pending(id) {
            "pending_save"
        } else if self.session_busy(id) {
            "busy"
        } else {
            self.remote_external_state(session).unwrap_or("idle")
        };
        let workspace = self
            .session_control
            .locate(&self.store.workspaces, id)
            .map(|(index, _)| workspace_id(host, &self.store.workspaces[index].path));
        let pending_request = active
            .and_then(|run| {
                run.approvals
                    .front()
                    .filter(|request| !run.approvals.is_submitted(&request.id))
                    .filter(|_| matches!(state, "waiting_input" | "waiting_approval"))
            })
            .map(|request| json!({"ticket": request.id}));
        json!({"id": id.to_string(), "workspace_id": workspace, "title": shortened(&session.title, 512).0,
            "created_at": session.created_at, "last_activity_at": session.last_activity_at(), "pending_request": pending_request,
            "version": version(host, id, self.session_control.revision(id)), "engine": engine_id(session.provider),
            "archived": session.archived, "pinned": session.pinned, "state": state,
            "runtime_source": if active.is_none() && state != "busy" && self.remote_external_state(session).is_some() {"native_history"} else {"desktop"},
            "native_id": session.native_id,
            "model": session.model, "channel": self.channel_label(session.provider, &session.channel),
            "activity": active.map(|run| shortened(&run.activity_label(), 512).0.to_owned()),
            "elapsed_seconds": active.map(|run| run.turn_started.elapsed().as_secs()).or_else(||
                (state == "external_running").then(|| session.native_id.as_ref().and_then(|id| self.remote.activity.get(id))
                    .and_then(|observation| observation.started_at).map(|start| remote::now().saturating_sub(start))).flatten()), "observed_at": remote::now(),
            "run_id": active.map(|run| &run.usage_key), "queued": self.queued_messages.contains_key(&id) || self.session_control.queue_saves.contains_key(&id)})
    }

    fn remote_create_model_service(
        &mut self,
        host: &Host,
        operation: &str,
        patch: remote::settings::CreateProvider,
        cx: &mut Context<Self>,
    ) -> Result<Option<Value>, Fault> {
        patch.validate()?;
        if !self.remote_writable() || self.store.providers.len() >= 256 {
            return Err(Fault::unavailable());
        }
        let engine = Provider::ALL
            .into_iter()
            .find(|engine| engine_id(*engine) == patch.engine)
            .filter(|engine| engine.descriptor().capabilities.model_services)
            .ok_or_else(invalid_model_service)?;
        let id = format!(
            "remote-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let mut provider = crate::providers::ModelProvider {
            id: id.clone(),
            name: patch.name,
            engine,
            base_url: patch.base_url,
            api_key_env: String::new(),
            protected_api_key: None,
            models: patch.models,
            source: crate::providers::ProviderSource::Local,
            model_metadata: Vec::new(),
            claude_models: None,
        };
        apply_remote_credential(&mut provider, patch.credential, true)?;
        provider.validate().map_err(|_| invalid_model_service())?;
        if self.store.providers.iter().any(|item| item.id == id) {
            return Err(Fault::conflict(
                "A service with this identifier already exists.",
            ));
        }
        let index = self.store.providers.len();
        self.store.providers.push(provider.clone());
        cx.emit(crate::providers::ProviderCatalogChanged);
        host.changed();
        self.remote_save(
            host,
            operation,
            SavedChange::ModelService {
                id,
                index,
                before: None,
                applied: Some(Box::new(provider)),
            },
            cx,
        )?;
        cx.notify();
        Ok(None)
    }

    fn remote_patch_model_service(
        &mut self,
        host: &Host,
        operation: &str,
        id: &str,
        expected: &str,
        patch: remote::settings::ProviderPatch,
        cx: &mut Context<Self>,
    ) -> Result<Option<Value>, Fault> {
        patch.validate()?;
        if !self.remote_writable() {
            return Err(Fault::unavailable());
        }
        let index = self
            .store
            .providers
            .iter()
            .position(|provider| provider.id == id)
            .ok_or_else(Fault::missing)?;
        let before = self.store.providers[index].clone();
        if !before.source.is_local() {
            return Err(Fault::new(
                403,
                "source_read_only",
                "This service is managed by its original source.",
            ));
        }
        if expected != model_service_version(host, &before) {
            return Err(stale());
        }
        let mut applied = before.clone();
        if let Some(name) = patch.name {
            applied.name = name;
        }
        if let Some(base_url) = patch.base_url {
            applied.base_url = base_url;
        }
        if let Some(models) = patch.models {
            applied.models = models;
            applied
                .model_metadata
                .retain(|metadata| applied.models.iter().any(|id| id == &metadata.id));
        }
        if let Some(credential) = patch.credential {
            apply_remote_credential(&mut applied, credential, false)?;
        }
        applied.validate().map_err(|_| invalid_model_service())?;
        if same_model_service(Some(&before), Some(&applied)) {
            return Err(Fault::conflict("This service already has those values."));
        }
        self.store.providers[index] = applied.clone();
        cx.emit(crate::providers::ProviderCatalogChanged);
        host.changed();
        self.remote_save(
            host,
            operation,
            SavedChange::ModelService {
                id: id.to_owned(),
                index,
                before: Some(Box::new(before)),
                applied: Some(Box::new(applied)),
            },
            cx,
        )?;
        cx.notify();
        Ok(None)
    }

    fn remote_delete_model_service(
        &mut self,
        host: &Host,
        operation: &str,
        id: &str,
        expected: &str,
        cx: &mut Context<Self>,
    ) -> Result<Option<Value>, Fault> {
        if !self.remote_writable() {
            return Err(Fault::unavailable());
        }
        let index = self
            .store
            .providers
            .iter()
            .position(|provider| provider.id == id)
            .ok_or_else(Fault::missing)?;
        let before = self.store.providers[index].clone();
        if !before.source.is_local() {
            return Err(Fault::new(
                403,
                "source_read_only",
                "This service is managed by its original source.",
            ));
        }
        if expected != model_service_version(host, &before) {
            return Err(stale());
        }
        if !self.provider_references(id).is_empty() {
            return Err(Fault::conflict(
                "This service is still used by a default or existing session.",
            ));
        }
        self.store.providers.remove(index);
        cx.emit(crate::providers::ProviderCatalogChanged);
        host.changed();
        self.remote_save(
            host,
            operation,
            SavedChange::ModelService {
                id: id.to_owned(),
                index,
                before: Some(Box::new(before)),
                applied: None,
            },
            cx,
        )?;
        cx.notify();
        Ok(None)
    }

    fn remote_set_settings(
        &mut self,
        host: &Host,
        operation: &str,
        expected: &str,
        patch: remote::settings::SettingsPatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Option<Value>, Fault> {
        patch.validate()?;
        let before = SettingsBefore(remote::settings::Settings {
            language: self.store.ui.language.as_str().to_owned(),
            auto_rename: self.store.ui.auto_rename,
            default_session_permission: self.store.ui.default_session_permission,
        });
        if expected != settings_version(host, &before.0) {
            return Err(stale());
        }
        if !self.remote_writable() {
            return Err(Fault::unavailable());
        }
        if let Some(language) = patch.language {
            let language = conduit::i18n::Locale::from(language);
            self.apply_remote_language(language, window, cx);
        }
        if let Some(auto_rename) = patch.auto_rename {
            self.store.ui.auto_rename = auto_rename;
        }
        if let Some(permission) = patch.default_session_permission {
            self.store.ui.default_session_permission = permission;
            self.pending_permission = permission;
        }
        let applied = SettingsBefore(remote::settings::Settings {
            language: self.store.ui.language.as_str().to_owned(),
            auto_rename: self.store.ui.auto_rename,
            default_session_permission: self.store.ui.default_session_permission,
        });
        if before == applied {
            return Err(Fault::conflict(
                "These preferences already have those values.",
            ));
        }
        self.dirty = true;
        let receipt = match self.persist_confirmed() {
            Ok(receipt) => receipt,
            Err(_) => {
                self.rollback_remote_change(
                    SavedChange::Settings { before, applied },
                    Some(window),
                    cx,
                );
                return Err(Fault::save_failed());
            }
        };
        host.saving(operation, json!({"settings": true}));
        self.remote.pending.push(PendingSave {
            host: host.clone(),
            operation: operation.into(),
            receipt,
            change: SavedChange::Settings { before, applied },
        });
        cx.notify();
        Ok(None)
    }

    fn remote_write(
        &mut self,
        host: &Host,
        operation: &str,
        command: Write,
        cx: &mut Context<Self>,
    ) -> Result<Option<Value>, Fault> {
        match command {
            Write::Settings { .. }
            | Write::SessionDefaults { .. }
            | Write::CreateProvider(_)
            | Write::PatchProvider { .. }
            | Write::DeleteProvider { .. } => {
                return Err(Fault::unavailable());
            }
            Write::Permission {
                session,
                version,
                permission,
            } => {
                self.remote_set_permission(host, operation, session, &version, permission, cx)?;
            }
            Write::Model {
                session: id,
                version: expected,
                channel,
                model,
                reasoning_effort,
            } => {
                let session = self.remote_target(id)?;
                if expected != model_version(host, session) {
                    return Err(stale());
                }
                if self.session_busy(id)
                    || self.remote_external_blocked(id)
                    || self.queued_messages.contains_key(&id)
                    || self.session_control.queue_saves.contains_key(&id)
                    || self
                        .remote
                        .pending
                        .iter()
                        .any(|pending| pending.change.id() == Some(id))
                {
                    return Err(Fault::conflict(
                        "Wait for the current turn and pending messages to finish before changing the model.",
                    ));
                }
                let choices = self.remote_model_choices(id)?;
                if self.channel_route(session.provider, &channel).is_err()
                    || !choices.iter().any(|choice| {
                        choice.channel == channel
                            && model.as_ref().is_none_or(|id| {
                                choice.models.iter().any(|option| &option.id == id)
                            })
                    })
                {
                    return Err(Fault::new(
                        422,
                        "unknown_model",
                        "Select a model and service configured on the desktop.",
                    ));
                }
                let before = ComposerSelection::from_session(session);
                let mut selection = before.clone();
                if selection.channel != channel {
                    selection.opencode = Default::default();
                }
                selection.channel = channel;
                selection.set_model(model);
                let capabilities =
                    self.remote_reasoning(session, &selection.channel, selection.model.as_deref());
                if let Some(effort) = reasoning_effort {
                    if capabilities.constrain(effort) != effort {
                        return Err(Fault::new(
                            422,
                            "unsupported_reasoning",
                            "Select a reasoning level supported by this model on the desktop.",
                        ));
                    }
                    selection.effort = effort;
                } else {
                    // Older clients omit effort and retain the existing behavior.
                    selection.effort = capabilities.constrain(selection.effort);
                }
                selection.apply(self.session_mut(id).ok_or_else(Fault::missing)?);
                let applied = model_fingerprint(self.session(id).expect("model target checked"));
                self.session_control.changed(id);
                self.remote_save(
                    host,
                    operation,
                    SavedChange::Model {
                        id,
                        before,
                        applied,
                    },
                    cx,
                )?;
                cx.notify();
            }
            Write::Create { workspace, engine } => {
                let index = self.remote_workspace(host, &workspace)?;
                let provider = Provider::ALL
                    .into_iter()
                    .find(|provider| engine_id(*provider) == engine)
                    .ok_or_else(|| {
                        Fault::new(422, "unknown_engine", "Select an available engine.")
                    })?;
                let session = self.prepare_workspace_session(index, provider, false);
                let id = session.id;
                self.next_id = self.next_id.max(id + 1);
                self.store.workspaces[index].sessions.insert(0, session);
                self.sidebar
                    .invalidate_workspace(&self.store.workspaces[index].path);
                self.session_control.changed(id);
                self.remote_save(
                    host,
                    operation,
                    SavedChange::Created {
                        id,
                        revision: self.session_control.revision(id),
                        workspace,
                        engine,
                    },
                    cx,
                )?;
                cx.notify();
            }
            Write::Send {
                session: id,
                version: expected,
                text,
            } => {
                let session = self.remote_target(id)?;
                let provider = session.provider;
                if expected != version(host, id, self.session_control.revision(id)) {
                    return Err(stale());
                }
                if session.archived {
                    return Err(Fault::conflict(
                        "Restore this archived session before sending.",
                    ));
                }
                if self
                    .remote
                    .pending
                    .iter()
                    .any(|pending| pending.change.id() == Some(id))
                {
                    return Err(Fault::conflict("The desktop is still saving this session."));
                }
                if self.session_busy(id)
                    || self.remote_external_blocked(id)
                    || self.queued_messages.contains_key(&id)
                    || self.session_control.queue_saves.contains_key(&id)
                {
                    return Err(Fault::conflict(
                        "The session is running or has a queued desktop message.",
                    ));
                }
                let (index, _) = self
                    .session_control
                    .locate(&self.store.workspaces, id)
                    .ok_or_else(Fault::missing)?;
                if let Err(error) = self.start_turn(index, Some(id), provider, text, true, cx) {
                    self.notify_feedback(
                        NoticeSource::Session,
                        NoticeLevel::Error,
                        error,
                        self.session_notice_target(id),
                        cx,
                    );
                    cx.notify();
                    return Err(Fault::conflict(
                        "The desktop could not start the turn. Check the engine and session status on the desktop.",
                    ));
                }
                let run = self
                    .session_control
                    .runs
                    .get_mut(&id)
                    .expect("start_turn creates a run");
                let run_id = run.usage_key.clone();
                run.pending_save
                    .as_mut()
                    .expect("new run waits for save")
                    .remote = Some(RemoteSend {
                    host: host.clone(),
                    operation: operation.into(),
                    run: run_id.clone(),
                });
                host.saving(
                    operation,
                    json!({"session_id": id.to_string(), "run_id": run_id}),
                );
                cx.notify();
            }
            Write::Cancel { session: id, run } => {
                self.remote_target(id)?;
                let current = self
                    .session_control
                    .runs
                    .get(&id)
                    .filter(|current| current.usage_key == run)
                    .ok_or_else(|| {
                        Fault::conflict(
                            "That turn has already ended. Refresh before stopping another turn.",
                        )
                    })?;
                if !current.runtime.is_cancelled() {
                    self.stop_session_run(id);
                }
                cx.notify();
                return Ok(Some(
                    json!({"session_id": id.to_string(), "run_id": run, "cancel_requested": true}),
                ));
            }
            Write::Approval {
                session: id,
                run: run_id,
                ticket,
                action,
            } => {
                self.remote_target(id)?;
                let Some(run) = self
                    .session_control
                    .runs
                    .get(&id)
                    .filter(|run| run.usage_key == run_id && !run.runtime.is_cancelled())
                else {
                    return Err(Fault::conflict(
                        "That turn has ended. Refresh before answering another request.",
                    ));
                };
                let Some(request) = run.approvals.get(&ticket) else {
                    return Err(Fault::conflict(
                        "That request is no longer waiting. Refresh the conversation.",
                    ));
                };
                if run.approvals.front().is_none_or(|front| front.id != ticket)
                    || run.approvals.is_submitted(&ticket)
                {
                    return Err(Fault::conflict(
                        "Handle the first pending request on this turn.",
                    ));
                }
                match action {
                    ApprovalAction::Decide { allow } => {
                        if allow && (request.is_user_input() || !request.allow_once) {
                            return Err(Fault::new(
                                422,
                                "invalid_approval_action",
                                "This request requires a complete answer.",
                            ));
                        }
                        if !self.submit_approval(id, &ticket, allow, cx) {
                            return Err(Fault::conflict(
                                "The request could not be submitted. Refresh its status.",
                            ));
                        }
                        return Ok(Some(
                            json!({"session_id": id.to_string(), "run_id": run_id, "ticket": ticket, "submitted": true}),
                        ));
                    }
                    ApprovalAction::Answer { answers } => {
                        if !remote_question_supported(request)
                            || !valid_remote_answers(request, &answers)
                        {
                            return Err(Fault::new(
                                422,
                                "invalid_answers",
                                "Provide a valid answer for every question.",
                            ));
                        }
                        let run = self.session_control.runs.get_mut(&id).unwrap();
                        if !run.approvals.begin(&ticket) {
                            return Err(Fault::conflict(
                                "The request was already submitted. Refresh its status.",
                            ));
                        }
                        run.runtime.answer(ticket.clone(), answers);
                        run.status =
                            conduit::i18n::text_static("user_input.submitting_answer").into();
                        cx.notify();
                        return Ok(Some(
                            json!({"session_id": id.to_string(), "run_id": run_id, "ticket": ticket, "submitted": true}),
                        ));
                    }
                }
            }
            Write::Metadata {
                session: id,
                version: expected,
                patch,
            } => {
                let session = self.remote_target(id)?;
                if expected != metadata_version(host, session) {
                    return Err(stale());
                }
                if self
                    .session_control
                    .runs
                    .get(&id)
                    .is_some_and(|run| run.pending_save.is_some())
                    || self
                        .remote
                        .pending
                        .iter()
                        .any(|pending| pending.change.id() == Some(id))
                {
                    return Err(Fault::conflict("The desktop is still saving this session."));
                }
                let title = patch.title.as_deref().map(str::trim);
                if title.is_some_and(|title| {
                    title.is_empty() || title.contains(['\n', '\r']) || title.chars().count() > 80
                }) || (title.is_none() && patch.archived.is_none() && patch.pinned.is_none())
                {
                    return Err(Fault::new(
                        422,
                        "invalid_metadata",
                        "Enter a single-line title of up to 80 characters or change a session option.",
                    ));
                }
                let before = MetadataBefore::new(
                    session,
                    self.store.ui.auto_archive.restored_at.get(&id).copied(),
                );
                if let Some(title) = title {
                    self.set_session_title(id, title);
                }
                if let Some(session) = self.session_mut(id) {
                    if let Some(pinned) = patch.pinned {
                        session.pinned = pinned;
                    }
                    if let Some(archived) = patch.archived {
                        session.archived = archived;
                    }
                }
                if let Some(archived) = patch
                    .archived
                    .filter(|archived| *archived != before.archived)
                {
                    if archived {
                        self.store.ui.auto_archive.restored_at.remove(&id);
                    } else {
                        self.store
                            .ui
                            .auto_archive
                            .restored_at
                            .insert(id, unix_now());
                    }
                }
                let applied = MetadataBefore::new(
                    self.session(id).expect("checked metadata target"),
                    self.store.ui.auto_archive.restored_at.get(&id).copied(),
                );
                self.remote_save(
                    host,
                    operation,
                    SavedChange::Metadata {
                        id,
                        revision: self.session_control.revision(id),
                        before,
                        applied,
                    },
                    cx,
                )?;
                cx.notify();
            }
        }
        Ok(None)
    }

    fn remote_save(
        &mut self,
        host: &Host,
        operation: &str,
        change: SavedChange,
        cx: &mut Context<Self>,
    ) -> Result<(), Fault> {
        let receipt = match self.persist_confirmed() {
            Ok(receipt) => receipt,
            Err(_) => {
                self.rollback_remote_change(change, None, cx);
                return Err(Fault::save_failed());
            }
        };
        let result = match &change {
            SavedChange::Settings { .. } => json!({"settings": true}),
            SavedChange::SessionDefaults { engine, .. } => {
                json!({"defaults": true, "engine": engine_id(*engine)})
            }
            SavedChange::ModelService { id, applied, .. } => json!({
                "provider_id": id,
                "deleted": applied.is_none()
            }),
            _ => json!({"session_id": change.id().expect("session change").to_string()}),
        };
        host.saving(operation, result);
        self.remote.pending.push(PendingSave {
            host: host.clone(),
            operation: operation.into(),
            receipt,
            change,
        });
        Ok(())
    }

    fn rollback_remote_change(
        &mut self,
        change: SavedChange,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match change {
            SavedChange::Settings { before, applied } => {
                if before.0.language != applied.0.language
                    && self.store.ui.language.as_str() == applied.0.language
                {
                    self.store.ui.language = before.0.language.clone().into();
                    conduit::i18n::set_locale(&self.store.ui.language);
                    if let Some(window) = window {
                        self.refresh_remote_language(window, cx);
                    } else {
                        cx.refresh_windows();
                    }
                }
                if self.store.ui.auto_rename == applied.0.auto_rename {
                    self.store.ui.auto_rename = before.0.auto_rename;
                }
                if self.store.ui.default_session_permission == applied.0.default_session_permission
                {
                    self.store.ui.default_session_permission = before.0.default_session_permission;
                    self.pending_permission = before.0.default_session_permission;
                }
            }
            SavedChange::SessionDefaults {
                engine,
                before,
                applied,
            } => {
                if self.store.session_defaults.get(&engine) == Some(&applied) {
                    if let Some(before) = before {
                        self.store.session_defaults.insert(engine, before);
                    } else {
                        self.store.session_defaults.remove(&engine);
                    }
                }
            }
            SavedChange::ModelService {
                id,
                index,
                before,
                applied,
            } => {
                let current_index = self
                    .store
                    .providers
                    .iter()
                    .position(|provider| provider.id == id);
                let current = current_index.map(|index| &self.store.providers[index]);
                if same_model_service(current, applied.as_deref()) {
                    if let Some(current_index) = current_index {
                        self.store.providers.remove(current_index);
                    }
                    if let Some(before) = before {
                        self.store
                            .providers
                            .insert(index.min(self.store.providers.len()), *before);
                    }
                    cx.emit(crate::providers::ProviderCatalogChanged);
                }
            }
            SavedChange::Permission {
                id,
                before,
                applied,
                superseded,
            } => {
                // Turns cannot start until this save completes. Preserve any newer
                // desktop selection rather than reverting the user's later choice.
                if !superseded
                    && let Some(session) = self.session_mut(id)
                    && session.permission == applied
                {
                    session.permission = before;
                    self.session_control.changed(id);
                }
            }
            SavedChange::Model {
                id,
                before,
                applied,
            } => {
                if !self.session_busy(id)
                    && let Some(session) = self.session_mut(id)
                    && model_fingerprint(session) == applied
                {
                    before.apply(session);
                    self.session_control.changed(id);
                }
            }
            SavedChange::Created { id, revision, .. } => {
                if let Some((index, row)) = self.session_control.locate(&self.store.workspaces, id)
                    && self.session_control.revision(id) == revision
                    && self.selected_session != Some(id)
                    && !self.open_tabs.contains(&DocumentTab::Chat(id))
                    && !self.session_busy(id)
                {
                    let workspace = &mut self.store.workspaces[index];
                    workspace.sessions.remove(row);
                    self.sidebar.invalidate_workspace(&workspace.path);
                    self.session_control.changed(id);
                }
            }
            SavedChange::Metadata {
                id,
                revision,
                before,
                applied,
            } => {
                // Revisions also catch archive/restore toggles within the same second.
                let restore_archive = self.session_control.revision(id) == revision
                    && self.session(id).is_some_and(|session| {
                        session.archived == applied.archived
                            && self.store.ui.auto_archive.restored_at.get(&id).copied()
                                == applied.restored_at
                    });
                if let Some(session) = self.session_mut(id) {
                    if session.title == applied.title {
                        session.title = before.title;
                    }
                    if session.pinned == applied.pinned {
                        session.pinned = before.pinned;
                    }
                    if restore_archive {
                        session.archived = before.archived;
                    }
                }
                if restore_archive {
                    if let Some(restored_at) = before.restored_at {
                        self.store
                            .ui
                            .auto_archive
                            .restored_at
                            .insert(id, restored_at);
                    } else {
                        self.store.ui.auto_archive.restored_at.remove(&id);
                    }
                }
            }
        }
        self.dirty = true;
        cx.notify();
    }

    /// Resumes a saved Tailscale pairing once the desktop has finished loading.
    fn restore_remote(&mut self, cx: &mut Context<Self>) {
        if self.remote.restore_checked || !self.remote_writable() {
            return;
        }
        self.remote.restore_checked = true;
        if cfg!(test) || self.remote.server.is_some() {
            return;
        }
        let Some(access) = remote::access::load(&remote::access::path()) else {
            return;
        };
        if let Err(error) = self.remote_start(&access.origin, cx) {
            self.remote.error = Some(error.to_string());
        }
        cx.notify();
    }

    pub(super) fn poll_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.poll_remote_desktop(cx);
        self.restore_remote(cx);
        self.poll_remote_tailscale(cx);
        self.poll_remote_devices(cx);
        self.poll_remote_pairing(cx);
        self.poll_remote_activity(cx);
        let mut index = 0;
        while index < self.remote.pending.len() {
            let Some(result) = self.remote.pending[index].receipt.poll() else {
                index += 1;
                continue;
            };
            let pending = self.remote.pending.remove(index);
            let reply = match result {
                Ok(()) => {
                    let mut value = match &pending.change {
                        SavedChange::Settings { .. } => json!({"settings": true, "saved": true}),
                        SavedChange::SessionDefaults { engine, .. } => {
                            json!({"defaults": true, "engine": engine_id(*engine), "saved": true})
                        }
                        SavedChange::ModelService { id, applied, .. } => json!({
                            "provider_id": id,
                            "deleted": applied.is_none(),
                            "saved": true
                        }),
                        _ => json!({
                            "session_id": pending.change.id().expect("session change").to_string(),
                            "saved": true
                        }),
                    };
                    if let SavedChange::Created {
                        workspace, engine, ..
                    } = &pending.change
                    {
                        value["workspace_id"] = json!(workspace);
                        value["engine"] = json!(engine);
                    }
                    Ok(value)
                }
                Err(_) => {
                    self.rollback_remote_change(pending.change, Some(window), cx);
                    Err(Fault::save_failed())
                }
            };
            pending.host.complete(&pending.operation, reply);
        }
        // Push the replies being generated about ten times a second; the open chat
        // updates its last message in place instead of refetching history.
        if self
            .remote
            .server
            .as_ref()
            .is_some_and(|server| server.last_live.elapsed() >= Duration::from_millis(100))
        {
            let live = self.remote_live_messages();
            if let Some(server) = &mut self.remote.server {
                server.last_live = Instant::now();
                server.host.publish_live(live);
            }
        }
        if let Some(server) = &mut self.remote.server {
            let revision = self.session_control.global_revision;
            // Coalesce token updates and publish after the desktop merges runtime events.
            if (revision != server.revision
                && server.last_publish.elapsed() >= Duration::from_millis(250))
                || server.last_publish.elapsed() >= Duration::from_secs(2)
            {
                server.revision = revision;
                server.last_publish = Instant::now();
                server.host.changed();
            }
        }
    }

    fn remote_settings_text(&self, label: &str) -> String {
        conduit::i18n::text(&format!("remote.{label}"))
    }

    pub(super) fn remote_navigation_button(&self, cx: &mut Context<Self>) -> Button {
        let active = self
            .remote
            .server
            .as_ref()
            .is_some_and(|server| server.host.active());
        Button::new("navigation-remote")
            .debug_selector(|| "navigation-remote".into())
            .ghost()
            .small()
            .compact()
            .focus_ring(true)
            .w(px(32.))
            .h(px(32.))
            .flex_shrink_0()
            .icon(FullIconName::Smartphone)
            .selected(active)
            .tooltip(self.remote_settings_text("title"))
            .accessibility_label(self.remote_settings_text("title"))
            .disabled(!active && !self.remote_writable())
            .cursor_pointer()
            .on_click(cx.listener(|app, _, window, cx| app.remote_setup_dialog(window, cx)))
    }

    pub(super) fn remote_settings_section(
        &self,
        view: Entity<Self>,
        disabled: bool,
    ) -> SettingGroup {
        let server = self
            .remote
            .server
            .as_ref()
            .filter(|server| server.host.active());
        let active = server.is_some();
        let status = self.remote.error.clone().unwrap_or_else(|| {
            if let Some(server) = server {
                let mut status = format!(
                    "{} · {}",
                    server.host.origin(),
                    self.remote_settings_text("device_scope")
                );
                status.push_str(&format!(
                    " · {}",
                    devices::count_text(server.host.paired_devices().len())
                ));
                status
            } else {
                self.remote_settings_text("off")
            }
        });
        let setup = self.remote_settings_text("tailscale_setup");
        let stop = self.remote_settings_text("stop");
        let copy = self.remote_settings_text("copy_pair");
        let manage = self.remote_settings_text("manage_devices");
        let ready = !disabled && self.remote_writable();
        settings::settings_section(self.remote_settings_text("title")).items(vec![
            SettingItem::new(
                self.remote_settings_text("status"),
                settings::value_field(status),
            ),
            SettingItem::new(
                self.remote_settings_text("access"),
                SettingField::render(move |_, _, _| {
                    let view = view.clone();
                    let second = view.clone();
                    let manage_view = view.clone();
                    if active {
                        h_flex()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                Button::new("remote-pair")
                                    .small()
                                    .label(copy.clone())
                                    .on_click(move |_, _, cx| {
                                        view.update(cx, |app, cx| app.copy_remote_pair(cx));
                                    }),
                            )
                            .child(
                                Button::new("remote-manage-devices")
                                    .small()
                                    .label(manage.clone())
                                    .on_click(move |_, window, cx| {
                                        manage_view.update(cx, |app, cx| {
                                            app.remote_setup_dialog(window, cx)
                                        });
                                    }),
                            )
                            .child(
                                Button::new("remote-stop")
                                    .small()
                                    .label(stop.clone())
                                    .on_click(move |_, _, cx| {
                                        second.update(cx, |app, cx| {
                                            app.remote.revoke();
                                            cx.notify();
                                        });
                                    }),
                            )
                            .into_any_element()
                    } else {
                        Button::new("remote-start")
                            .small()
                            .label(setup.clone())
                            .disabled(!ready)
                            .on_click(move |_, window, cx| {
                                view.update(cx, |app, cx| app.remote_setup_dialog(window, cx));
                            })
                            .into_any_element()
                    }
                }),
            ),
        ])
    }

    fn copy_remote_pair(&mut self, cx: &mut Context<Self>) {
        let Some(server) = &self.remote.server else {
            return;
        };
        self.remote.error = Some(match server.host.link() {
            Ok(link) => {
                cx.write_to_clipboard(ClipboardItem::new_string(link));
                self.remote_settings_text("copied")
            }
            Err(error) => error.to_string(),
        });
        self.poll_remote_pairing(cx);
        cx.notify();
    }
}

fn remote_question_supported(approval: &crate::protocol::Approval) -> bool {
    let questions = approval.questions();
    if questions.is_empty()
        || questions.len() > 50
        || questions.iter().any(|question| {
            question.options.len() > 100
                || (!question.custom && question.options.is_empty())
                || question.id.len() > 128
                || question.options.iter().any(|(label, _)| label.len() > 512)
        })
    {
        return false;
    }
    if approval.kind == crate::protocol::ApprovalKind::QoderUserInput {
        let Some(properties) = approval.input["schema"]["properties"].as_object() else {
            return false;
        };
        if questions.len() != properties.len()
            || questions
                .iter()
                .any(|question| !properties.contains_key(&question.id))
        {
            return false;
        }
    }
    true
}

fn valid_remote_answers(
    approval: &crate::protocol::Approval,
    answers: &std::collections::BTreeMap<String, Vec<String>>,
) -> bool {
    let questions = approval.questions();
    !questions.is_empty()
        && questions.len() <= 50
        && questions.len() == answers.len()
        && answers.values().flatten().map(String::len).sum::<usize>() <= remote::MAX_TEXT
        && questions.iter().all(|question| {
            answers.get(&question.id).is_some_and(|values| {
                !values.is_empty()
                    && values.len() <= 100
                    && (question.multiple || values.len() == 1)
                    && values.iter().map(String::len).sum::<usize>() <= 8192
                    && values
                        .iter()
                        .collect::<std::collections::HashSet<_>>()
                        .len()
                        == values.len()
                    && values.iter().all(|value| {
                        !value.trim().is_empty()
                            && (question.custom
                                || question.options.iter().any(|(label, _)| label == value))
                    })
                    && (approval.kind != crate::protocol::ApprovalKind::QoderUserInput
                        || valid_qoder_answer(approval, question, values))
            })
        })
}

fn valid_qoder_answer(
    approval: &crate::protocol::Approval,
    question: &crate::protocol::UserQuestion,
    values: &[String],
) -> bool {
    let Some(property) = approval.input["schema"]["properties"].get(&question.id) else {
        return false;
    };
    let field = if property["type"] == "array" {
        &property["items"]
    } else {
        property
    };
    let choices = values
        .iter()
        .map(|answer| {
            if question.custom {
                let value = match field["type"].as_str().unwrap_or("string") {
                    "integer" => serde_json::json!(answer.parse::<i64>().ok()?),
                    "number" => serde_json::Value::Number(serde_json::Number::from_f64(
                        answer.parse::<f64>().ok()?,
                    )?),
                    "string" => serde_json::json!(answer),
                    _ => return None,
                };
                Some(value)
            } else {
                qoder_choice_value(field, answer)
            }
        })
        .collect::<Option<Vec<_>>>();
    let Some(choices) = choices else {
        return false;
    };
    if choices.iter().any(|value| {
        if let Some(number) = value.as_f64() {
            field["minimum"].as_f64().is_some_and(|min| number < min)
                || field["maximum"].as_f64().is_some_and(|max| number > max)
        } else if let Some(text) = value.as_str() {
            let length = text.chars().count() as u64;
            field["minLength"].as_u64().is_some_and(|min| length < min)
                || field["maxLength"].as_u64().is_some_and(|max| length > max)
        } else {
            false
        }
    }) {
        return false;
    }
    if property["type"] == "array" {
        let count = values.len() as u64;
        if property["minItems"].as_u64().is_some_and(|min| count < min)
            || property["maxItems"].as_u64().is_some_and(|max| count > max)
            || choices
                .iter()
                .map(serde_json::Value::to_string)
                .collect::<std::collections::HashSet<_>>()
                .len()
                != choices.len()
        {
            return false;
        }
    }
    true
}

fn qoder_choice_value(field: &serde_json::Value, label: &str) -> Option<serde_json::Value> {
    if field["type"] == "boolean" {
        return match label {
            "true" => Some(serde_json::json!(true)),
            "false" => Some(serde_json::json!(false)),
            _ => None,
        };
    }
    if let Some(values) = field["enum"].as_array() {
        return values.iter().enumerate().find_map(|(index, value)| {
            let raw = value.as_str()?;
            let name = field["enumNames"][index].as_str().unwrap_or(raw);
            (name == label).then(|| value.clone())
        });
    }
    field["oneOf"]
        .as_array()
        .or_else(|| field["anyOf"].as_array())?
        .iter()
        .find_map(|choice| {
            let raw = choice["const"].as_str()?;
            (choice["title"].as_str().unwrap_or(raw) == label).then(|| serde_json::json!(raw))
        })
}

fn stale() -> Fault {
    Fault::new(
        412,
        "stale_version",
        "The conversation changed on the desktop. Refresh and try again.",
    )
}
#[cfg(all(test, feature = "ui-tests"))]
#[path = "remote/coverage.rs"]
mod coverage;

#[cfg(all(test, feature = "ui-tests"))]
mod reasoning_tests;

#[cfg(all(test, feature = "ui-tests"))]
#[path = "remote/settings_tests.rs"]
mod settings_tests;

#[cfg(test)]
mod error_payload_tests {
    use super::remote_error;
    use crate::app::apply_event;
    use crate::{domain::ItemKind, protocol::Event};

    #[test]
    fn remote_errors_carry_the_desktop_failure_card_with_bounded_details() {
        let _locale = crate::test_support::chinese();
        let mut session = crate::app::tests::session();
        let raw = format!(
            "API Error: 429 rate limit exceeded\n{}",
            "x".repeat(20 * 1024)
        );
        apply_event(&mut session, "turn-0", Event::Failure(raw.into()));
        let index = session
            .messages
            .iter()
            .position(|item| item.kind == ItemKind::Error)
            .unwrap();
        let item = &session.messages[index];
        let source = if item.detail.trim().is_empty() {
            &item.text
        } else {
            &item.detail
        };
        let error = remote_error(&session.messages, index);
        assert_eq!(error["recovered"], false);
        assert_eq!(error["title"], crate::failure::failure_title(source));
        assert_eq!(error["summary"], crate::failure::failure_summary(source));
        assert_eq!(error["guidance"], crate::failure::failure_guidance(source));
        let detail = error["detail"].as_str().unwrap();
        assert!(detail.starts_with("API Error: 429"));
        assert!(detail.len() <= 8 * 1024);
        assert_eq!(error["detail_truncated"], true);
    }
}

#[cfg(all(test, feature = "ui-tests"))]
mod tests {
    use super::{
        Host, Read, Write, metadata_version, remote_question_supported, valid_remote_answers,
    };
    use crate::app::queue::tests::{fixture, running};
    use crate::app::{ActiveRun, ChatRuntime};
    use crate::protocol::{Approval, ApprovalKind};
    use crate::remote;
    use gpui_kit::TestAppContext;

    #[test]
    fn remote_answers_require_complete_supported_values() {
        let approval = Approval {
            id: "question-1".into(),
            title: "Choose".into(),
            detail: String::new(),
            wire_id: serde_json::json!("wire-1"),
            input: serde_json::json!({
                "questions":[{"id":"choice","header":"Choice","question":"Pick one",
                    "options":[{"label":"A","description":""},{"label":"B","description":""}],
                    "multiple":false,"custom":false,"isSecret":false}],
                "schema":{"properties":{"choice":{"type":"string","enum":["A","B"]}}}
            }),
            allow_once: true,
            kind: ApprovalKind::QoderUserInput,
        };
        assert!(remote_question_supported(&approval));
        assert!(valid_remote_answers(
            &approval,
            &std::collections::BTreeMap::from([("choice".into(), vec!["A".into()])]),
        ));
        assert!(!valid_remote_answers(
            &approval,
            &std::collections::BTreeMap::from([("choice".into(), vec!["Other".into()])]),
        ));
        assert!(!valid_remote_answers(
            &approval,
            &std::collections::BTreeMap::from([("choice".into(), vec!["A".into(), "B".into()])]),
        ));
        assert!(!valid_remote_answers(&approval, &Default::default()));

        let mut numeric = approval.clone();
        numeric.input = serde_json::json!({
            "questions":[{"id":"count","header":"Count","question":"How many?",
                "options":[],"multiple":false,"custom":true,"isSecret":false}],
            "schema":{"properties":{"count":{"type":"integer","minimum":2,"maximum":8}}}
        });
        assert!(remote_question_supported(&numeric));
        assert!(valid_remote_answers(
            &numeric,
            &std::collections::BTreeMap::from([("count".into(), vec!["5".into()])]),
        ));
        assert!(!valid_remote_answers(
            &numeric,
            &std::collections::BTreeMap::from([("count".into(), vec!["9".into()])]),
        ));
        assert!(!valid_remote_answers(
            &numeric,
            &std::collections::BTreeMap::from([("count".into(), vec!["five".into()])]),
        ));
    }

    #[gpui_kit::test]
    fn web_control_answers_only_the_current_run_first_question(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "web-control-approval");
        let (host, _requests) = Host::start("", None).unwrap();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                let (runtime, _events, take_answer) = ChatRuntime::test_input_channel();
                let worktree = app.store.workspaces[0].path.clone();
                app.session_control.runs.insert(
                    1,
                    ActiveRun::new(runtime, worktree, "turn-0".into(), Default::default(), None, Default::default()),
                );
                let run_id = app.session_control.runs[&1].usage_key.clone();
                app.session_control.runs.get_mut(&1).unwrap().approvals.push(Approval {
                    id: "question-1".into(),
                    title: "Choose a plan".into(),
                    detail: "Choose one".into(),
                    wire_id: serde_json::json!("wire-1"),
                    input: serde_json::json!({"questions":[{"id":"plan","header":"Plan",
                        "question":"Choose one","options":[{"label":"A","description":""},
                        {"label":"B","description":""}],"multiple":false,"custom":false,"isSecret":false}],
                        "schema":{"properties":{"plan":{"type":"string","enum":["A","B"]}}}}),
                    allow_once: true,
                    kind: ApprovalKind::QoderUserInput,
                });
                let visible = app.remote_read(&host, Read::Approvals(1), cx).unwrap();
                let summary = app.remote_read(&host, Read::Session(1), cx).unwrap();
                assert_eq!(summary["state"], "waiting_input");
                assert_eq!(summary["pending_request"], serde_json::json!({"ticket":"question-1"}));
                assert_eq!(visible["items"][0]["id"], "question-1");
                assert_eq!(visible["items"][0]["questions"][0]["options"].as_array().unwrap().len(), 2);
                let invalid = app.remote_write(
                    &host,
                    "invalid-answer",
                    Write::Approval {
                        session: 1,
                        run: run_id.clone(),
                        ticket: "question-1".into(),
                        action: remote::ApprovalAction::Answer {
                            answers: std::collections::BTreeMap::from([("plan".into(), vec!["C".into()])]),
                        },
                    },
                    cx,
                ).unwrap_err();
                assert_eq!(invalid.http_status, 422);
                assert!(!app.session_control.runs[&1].approvals.is_submitted("question-1"));
                app.remote_write(
                    &host,
                    "valid-answer",
                    Write::Approval {
                        session: 1,
                        run: run_id,
                        ticket: "question-1".into(),
                        action: remote::ApprovalAction::Answer {
                            answers: std::collections::BTreeMap::from([("plan".into(), vec!["A".into()])]),
                        },
                    },
                    cx,
                ).unwrap();
                assert!(app.session_control.runs[&1].approvals.is_submitted("question-1"));
                assert!(app.remote_read(&host, Read::Session(1), cx).unwrap()["pending_request"].is_null());
                assert!(!app.session_control.runs[&1].runtime.is_cancelled());
                let (answered_ticket, answers) = take_answer().unwrap();
                assert_eq!(answered_ticket, "question-1");
                assert_eq!(answers["plan"], vec!["A"]);
                let stale = app.remote_write(
                    &host,
                    "stale-answer",
                    Write::Approval {
                        session: 1,
                        run: "old-run".into(),
                        ticket: "question-1".into(),
                        action: remote::ApprovalAction::Answer { answers: Default::default() },
                    },
                    cx,
                ).unwrap_err();
                assert_eq!(stale.http_status, 409);
                let _ = window;
            });
        });
        host.stop();
    }

    #[gpui_kit::test]
    fn web_control_decisions_are_single_use_and_bound_to_the_active_run(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "web-control-decision");
        let (host, _requests) = Host::start("", None).unwrap();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let (runtime, _events, take_decision) = ChatRuntime::test_approval_channel();
                let worktree = app.store.workspaces[0].path.clone();
                app.session_control.runs.insert(
                    1,
                    ActiveRun::new(
                        runtime,
                        worktree,
                        "turn-0".into(),
                        Default::default(),
                        None,
                        Default::default(),
                    ),
                );
                let run_id = app.session_control.runs[&1].usage_key.clone();
                app.session_control
                    .runs
                    .get_mut(&1)
                    .unwrap()
                    .approvals
                    .push(Approval {
                        id: "approval-1".into(),
                        title: "Run command".into(),
                        detail: String::new(),
                        wire_id: serde_json::json!("wire-approval"),
                        input: serde_json::json!({"command":"example"}),
                        allow_once: true,
                        kind: ApprovalKind::Command,
                    });
                let visible = app.remote_read(&host, Read::Approvals(1), cx).unwrap();
                assert_eq!(visible["items"][0]["kind"], "decision");
                assert_eq!(visible["items"][0]["supported"], true);
                assert_eq!(visible["items"][0]["allow_once"], true);
                assert_eq!(visible["items"][0]["questions"], serde_json::json!([]));
                app.remote_write(
                    &host,
                    "approve-current-run",
                    Write::Approval {
                        session: 1,
                        run: run_id.clone(),
                        ticket: "approval-1".into(),
                        action: remote::ApprovalAction::Decide { allow: true },
                    },
                    cx,
                )
                .unwrap();
                assert_eq!(take_decision(), Some(("approval-1".into(), true)));
                let duplicate = app
                    .remote_write(
                        &host,
                        "approve-twice",
                        Write::Approval {
                            session: 1,
                            run: run_id.clone(),
                            ticket: "approval-1".into(),
                            action: remote::ApprovalAction::Decide { allow: true },
                        },
                        cx,
                    )
                    .unwrap_err();
                assert_eq!(duplicate.http_status, 409);
                let stale = app
                    .remote_write(
                        &host,
                        "approve-old-run",
                        Write::Approval {
                            session: 1,
                            run: "previous-run".into(),
                            ticket: "approval-1".into(),
                            action: remote::ApprovalAction::Decide { allow: true },
                        },
                        cx,
                    )
                    .unwrap_err();
                assert_eq!(stale.http_status, 409);
                let _ = window;
            });
        });
        host.stop();
    }

    #[gpui_kit::test]
    fn remote_rail_opens_setup_and_manages_active_access_without_a_selected_workspace(
        cx: &mut TestAppContext,
    ) {
        use gpui_kit::component::WindowExt as _;
        use gpui_kit::{Modifiers, MouseButton, VisualTestContext, px, size};
        fn draw(cx: &mut VisualTestContext) {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
            cx.run_until_parked();
        }
        fn click(cx: &mut VisualTestContext, selector: &'static str) {
            let point = cx.debug_bounds(selector).unwrap().center();
            cx.simulate_mouse_down(point, MouseButton::Left, Modifiers::default());
            cx.simulate_mouse_up(point, MouseButton::Left, Modifiers::default());
            draw(cx);
        }
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "remote-rail");
        let (task, tailscale_events) = remote::tailscale::Task::pending(false);
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.startup = None;
                app.writable = true;
                app.remote.tailscale_task = Some(task);
                cx.notify();
            })
        });
        for (width, height) in [(1200., 800.), (850., 500.)] {
            cx.simulate_resize(size(px(width), px(height)));
            draw(cx);
            let rail = cx.debug_bounds("right-navigation-rail").unwrap();
            let button = cx.debug_bounds("navigation-remote").unwrap();
            assert!(button.left() >= rail.left() && button.right() <= rail.right());
            assert!(button.top() >= rail.top() && button.bottom() <= rail.bottom());
        }
        click(cx, "navigation-remote");
        assert!(cx.debug_bounds("remote-scope-all").is_some());
        assert!(cx.debug_bounds("remote-auto-enable").is_some());
        assert!(cx.debug_bounds("remote-instance").is_some());
        tailscale_events
            .send(remote::tailscale::Event::Finished(Ok(
                remote::tailscale::Probe {
                    origin: "https://desktop.example.ts.net".into(),
                    serving: true,
                },
            )))
            .unwrap();
        cx.update(|_, cx| app.update(cx, |app, cx| app.poll_remote_tailscale(cx)));
        draw(cx);
        let help = cx.debug_bounds("remote-help").unwrap();
        cx.simulate_mouse_move(help.center(), None, Modifiers::default());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        draw(cx);
        let tutorial = cx.debug_bounds("remote-help-content").unwrap();
        assert!(tutorial.left() >= px(0.) && tutorial.right() <= px(850.));
        assert!(tutorial.top() >= px(0.) && tutorial.bottom() <= px(500.));
        assert!(cx.debug_bounds("remote-enable-lan").is_some());
        cx.simulate_resize(size(px(850.), px(800.)));
        draw(cx);
        click(cx, "remote-advanced");
        let setup = cx.debug_bounds("remote-enable").unwrap();
        assert!(
            setup.top() >= px(0.) && setup.bottom() <= px(800.),
            "setup bounds: {setup:?}"
        );
        click(cx, "remote-enable");
        cx.update(|window, cx| {
            assert!(window.has_active_dialog(cx));
            assert_eq!(
                app.read(cx).remote.error.as_deref(),
                Some(conduit::i18n::text("remote.tailscale_required").as_str())
            );
        });
        click(cx, "remote-origin");
        cx.simulate_input("https://desktop.example.ts.net");
        draw(cx);
        click(cx, "remote-enable");
        assert!(cx.debug_bounds("remote-stop").is_some());
        assert!(cx.debug_bounds("remote-help").is_some());
        let tag = cx.debug_bounds("remote-scope-all").unwrap();
        let address = cx.debug_bounds("remote-address").unwrap();
        assert!(tag.bottom() <= address.top());
        cx.update(|window, cx| {
            assert!(app.read(cx).remote.server.as_ref().unwrap().host.active());
            window.close_all_dialogs(cx);
            app.update(cx, |app, cx| {
                app.remote.error = None;
                app.selected_workspace = None;
                cx.notify();
            });
        });
        draw(cx);
        click(cx, "navigation-remote");
        assert!(cx.debug_bounds("remote-stop").is_some());
        click(cx, "remote-pair");
        cx.update(|_, cx| {
            assert_eq!(
                app.read(cx).remote.error.as_deref(),
                Some(conduit::i18n::text("remote.copied").as_str())
            );
        });
        click(cx, "remote-stop");
        cx.update(|window, cx| {
            assert!(!window.has_active_dialog(cx));
            assert!(app.read(cx).remote.server.is_none());
        });
        click(cx, "navigation-remote");
        cx.update(|window, cx| assert!(window.has_active_dialog(cx)));
    }

    #[gpui_kit::test]
    fn web_control_restore_gets_a_persisted_auto_archive_grace_period(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "web-control-restore");
        let (host, _requests) = Host::start("", None).unwrap();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                let (saved, snapshots) = std::sync::mpsc::channel();
                app.persistence = crate::persistence::Persistence::with_writer(move |store| {
                    saved
                        .send(store.ui.auto_archive.restored_at.get(&1).copied())
                        .unwrap();
                    Ok(())
                });
                let session = app.session_mut(1).unwrap();
                session.archived = true;
                session.created_at = 1;
                session.messages.clear();
                let before = super::unix_now();
                for (archived, previous_grace) in
                    [(false, None), (false, Some(before - 5)), (true, None)]
                {
                    if let Some(previous_grace) = previous_grace {
                        app.store
                            .ui
                            .auto_archive
                            .restored_at
                            .insert(1, previous_grace);
                    }
                    let previous = app.store.ui.auto_archive.restored_at.get(&1).copied();
                    app.remote_write(
                        &host,
                        "archive-change",
                        Write::Metadata {
                            session: 1,
                            version: metadata_version(&host, app.session(1).unwrap()),
                            patch: remote::MetadataPatch {
                                title: None,
                                pinned: None,
                                archived: Some(archived),
                            },
                        },
                        cx,
                    )
                    .unwrap();
                    app.persistence.flush();
                    app.poll_remote(window, cx);
                    let restored = app.store.ui.auto_archive.restored_at.get(&1).copied();
                    assert_eq!(snapshots.recv().unwrap(), restored);
                    assert_eq!(app.session(1).unwrap().archived, archived);
                    if archived {
                        assert_eq!(restored, None);
                    } else {
                        let restored = restored.unwrap();
                        if let Some(previous) = previous {
                            assert_eq!(restored, previous);
                        } else {
                            assert!(restored >= before && restored <= super::unix_now());
                        }
                        let settings = &app.store.ui.auto_archive;
                        let boundary = restored + settings.after.days() * 24 * 60 * 60;
                        assert!(!settings.eligible(app.session(1).unwrap(), boundary - 1));
                        assert!(settings.eligible(app.session(1).unwrap(), boundary));
                    }
                }
            });
        });
        host.stop();
    }

    #[gpui_kit::test]
    fn web_control_failed_archive_save_restores_grace_without_overwriting_later_edits(
        cx: &mut TestAppContext,
    ) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "web-control-restore-failed");
        let (host, _requests) = Host::start("", None).unwrap();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence =
                    crate::persistence::Persistence::with_writer(|_| Err("disk full".into()));
                for (archived, grace, later_grace, toggled) in [
                    (true, None, None, false),
                    (false, Some(123), None, false),
                    (true, None, Some(super::unix_now() + 1), false),
                    (true, None, None, true),
                ] {
                    app.session_mut(1).unwrap().archived = archived;
                    app.store.ui.auto_archive.restored_at.clear();
                    if let Some(grace) = grace {
                        app.store.ui.auto_archive.restored_at.insert(1, grace);
                    }
                    app.remote_write(
                        &host,
                        "failed-archive-change",
                        Write::Metadata {
                            session: 1,
                            version: metadata_version(&host, app.session(1).unwrap()),
                            patch: remote::MetadataPatch {
                                title: None,
                                pinned: None,
                                archived: Some(!archived),
                            },
                        },
                        cx,
                    )
                    .unwrap();
                    if let Some(later_grace) = later_grace {
                        // A later desktop restoration must survive this older save's failure.
                        app.store.ui.auto_archive.restored_at.insert(1, later_grace);
                    }
                    let expected_grace = if toggled {
                        let same_second = app.store.ui.auto_archive.restored_at[&1];
                        app.session_mut(1).unwrap().archived = true;
                        app.store.ui.auto_archive.restored_at.remove(&1);
                        app.session_mut(1).unwrap().archived = false;
                        app.store.ui.auto_archive.restored_at.insert(1, same_second);
                        Some(same_second)
                    } else {
                        later_grace.or(grace)
                    };
                    app.persistence.flush();
                    app.poll_remote(window, cx);
                    assert!(app.remote.pending.is_empty());
                    assert_eq!(
                        app.session(1).unwrap().archived,
                        if later_grace.is_some() || toggled {
                            !archived
                        } else {
                            archived
                        }
                    );
                    assert_eq!(
                        app.store.ui.auto_archive.restored_at.get(&1).copied(),
                        expected_grace
                    );
                }
            });
        });
        host.stop();
    }

    #[gpui_kit::test]
    fn web_control_preserves_desktop_draft_and_rejects_old_run(cx: &mut TestAppContext) {
        let _locale = crate::test_support::chinese();
        let (app, cx, _) = fixture(cx, "web-control");
        let (host, _requests) = Host::start("", None).unwrap();
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.persistence = crate::persistence::Persistence::with_writer(|_| Ok(()));
                app.input.update(cx, |input, cx| {
                    input.set_value("desktop draft", window, cx);
                });
                let _other = running(app, 2);
                let foreign = app.remote_read(&host, Read::Session(2), cx).unwrap();
                assert_eq!(foreign["state"], "running");
                let _current = running(app, 1);
                let run = app.session_control.runs[&1].usage_key.clone();
                let stale = app
                    .remote_write(
                        &host,
                        "old-stop",
                        Write::Cancel {
                            session: 1,
                            run: "old-run".into(),
                        },
                        cx,
                    )
                    .unwrap_err();
                assert_eq!(stale.http_status, 409);
                assert!(!app.session_control.runs[&1].runtime.is_cancelled());
                app.remote_write(&host, "current-stop", Write::Cancel { session: 1, run }, cx)
                    .unwrap();
                assert!(app.session_control.runs[&1].runtime.is_cancelled());
                assert!(!app.session_control.runs[&2].runtime.is_cancelled());
                app.session_control.runs.remove(&1);
                let version = metadata_version(&host, app.session(1).unwrap());
                let tabs = app.open_tabs.clone();
                app.remote_write(
                    &host,
                    "archive",
                    Write::Metadata {
                        session: 1,
                        version,
                        patch: remote::MetadataPatch {
                            title: Some("Phone edit".into()),
                            pinned: Some(true),
                            archived: Some(true),
                        },
                    },
                    cx,
                )
                .unwrap();
                app.persistence.flush();
                app.poll_remote(window, cx);
                let session = app.session(1).unwrap();
                assert!(session.archived && session.pinned);
                assert_eq!(session.title, "Phone edit");
                assert_eq!(app.selected_session, Some(1));
                assert_eq!(app.open_tabs, tabs);
                assert_eq!(app.input.read(cx).value().as_ref(), "desktop draft");
            });
        });
        host.stop();
    }
}
