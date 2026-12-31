//! Native navigation adapter for the backend-independent contribution registry.
use super::*;
use conduit::plugins::{
    builtins,
    context::{ContextInput, ContextTracker, PluginContext, SessionKey, WorkspaceKey},
    contributions::{ActivityAction, ActivityItem, Location},
    ids::ViewId,
    registry::{ActionRequest, Registry},
    state::WorkbenchState,
};
use std::collections::BTreeMap;

mod commands;
mod example;
pub(super) mod management;
pub(super) mod right;
mod run_configs;
mod session_data;
#[cfg(conduit_shell_desktop)]
#[path = "plugin_ui/plugin_shell.rs"]
pub(super) mod shell;
mod status;
mod summary;

#[cfg(all(test, feature = "ui-tests"))]
mod tests;

#[derive(Clone, Copy)]
struct NavigationAdapter {
    render: fn(&mut ConduitApp, &mut Context<ConduitApp>) -> AnyElement,
    activate: fn(&mut ConduitApp, &mut Context<ConduitApp>),
    element_id: &'static str,
    task_badge: bool,
    refresh_on_notify: bool,
}
pub(super) struct PluginUi {
    pub(super) packages: management::Manager,
    #[cfg(conduit_shell_desktop)]
    shell: Option<shell::ShellPluginHost>,
    registry: Registry,
    context: ContextTracker,
    snapshot: PluginContext,
    state: WorkbenchState,
    right_preference: Option<(ViewId, bool)>,
    renderers: BTreeMap<String, NavigationAdapter>,
    right_renderers: BTreeMap<String, right::RightAdapter>,
    session_data: BTreeMap<SessionKey, Entity<session_data::Sections>>,
    renderer_registrations: BTreeMap<String, conduit::plugins::registry::Registration>,
    commands: BTreeMap<conduit::plugins::ids::CommandId, commands::NativeCommand>,
    status_providers: BTreeMap<conduit::plugins::ids::ItemId, status::StatusProvider>,
    run_configs: Option<run_configs::State>,
    encourager_registration: Option<conduit::plugins::registry::Registration>,
    status_width: f32,
    instances: conduit::plugins::instances::InstanceCache<example::OverviewInstance, Task<()>>,
    pub(super) dock: right::DockLayout,
    reconciled_revision: Option<u64>,
    /// Mirrors the card deck/feedback revision so the rail redraws its motion.
    pub(super) cards_revision: u64,
}
/// Compared by SidebarView without walking chat bodies or rebuilding the navigation.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct NavigationRevision {
    registry: u64,
    icons: u64,
    context: u64,
    selected: ViewId,
    collapsed: bool,
    running: bool,
    appearance: (u32, u32, u32, bool),
    cards: u64,
}
impl PluginUi {
    fn from_registry(registry: Registry) -> Self {
        Self::from_registry_with_example(registry, true)
    }
    fn from_registry_with_example(registry: Registry, bind_example: bool) -> Self {
        let state = WorkbenchState::new(
            &registry,
            ViewId::new(builtins::WORKSPACES).unwrap(),
            ViewId::new(builtins::TOOL_DETAILS).unwrap(),
        )
        .expect("core fallback views");
        let mut context = ContextTracker::default();
        let snapshot = context
            .update(ContextInput::default())
            .expect("initial context")
            .clone();
        let renderers = [
            (
                builtins::WORKSPACES,
                NavigationAdapter {
                    render: ConduitApp::render_sidebar,
                    activate: |_, _| {},
                    element_id: "nav-workspaces",
                    task_badge: true,
                    refresh_on_notify: false,
                },
            ),
            (
                builtins::FILES,
                NavigationAdapter {
                    render: ConduitApp::render_file_tree,
                    activate: ConduitApp::activate_file_navigation,
                    element_id: "nav-files",
                    task_badge: false,
                    refresh_on_notify: true,
                },
            ),
            (
                builtins::GIT,
                NavigationAdapter {
                    render: ConduitApp::render_git_navigation,
                    activate: ConduitApp::activate_git_navigation,
                    element_id: "nav-git",
                    task_badge: false,
                    refresh_on_notify: true,
                },
            ),
            (
                builtins::CARDS,
                NavigationAdapter {
                    render: ConduitApp::render_cards_navigation,
                    activate: |_, _| {},
                    element_id: "nav-cards",
                    task_badge: false,
                    refresh_on_notify: false,
                },
            ),
            (
                builtins::BRANCHES,
                NavigationAdapter {
                    render: ConduitApp::render_branch_navigation,
                    activate: |app, _| app.refresh_branches(),
                    element_id: "nav-branches",
                    task_badge: false,
                    refresh_on_notify: true,
                },
            ),
        ]
        .into_iter()
        .map(|(key, adapter)| (key.into(), adapter))
        .collect();
        let renderer_registrations = registry
            .views()
            .filter_map(|view| {
                let owner = registry.owner_for(view.id.as_str())?;
                Some((view.renderer.clone(), registry.registration(owner)?.clone()))
            })
            .collect();
        let mut ui = Self {
            packages: Default::default(),
            #[cfg(conduit_shell_desktop)]
            shell: None,
            registry,
            context,
            snapshot,
            state,
            right_preference: None,
            renderers,
            right_renderers: right::core_renderers(),
            session_data: BTreeMap::new(),
            renderer_registrations,
            commands: BTreeMap::new(),
            status_providers: BTreeMap::new(),
            run_configs: None,
            encourager_registration: None,
            status_width: 0.,
            instances: Default::default(),
            dock: right::DockLayout::default(),
            reconciled_revision: None,
            cards_revision: 0,
        };
        commands::bind_core(&mut ui);
        status::bind_core(&mut ui);
        if bind_example {
            example::bind(&mut ui);
        }
        ui
    }
    pub(super) fn new() -> Self {
        Self::from_registry(
            builtins::register(cfg!(feature = "plugin-example"))
                .expect("valid core declarations")
                .registry,
        )
    }
    pub(super) fn new_with_encourager(enabled: bool) -> Self {
        let mut ui = Self::new();
        if enabled {
            let _ = ui.set_encourager_enabled(true);
        }
        ui
    }
    pub(super) fn set_encourager_enabled(&mut self, enabled: bool) -> bool {
        if enabled == self.encourager_registration.is_some() {
            return true;
        }
        if enabled {
            let Ok(set) = builtins::programmer_encourager() else {
                return false;
            };
            let Ok(handle) = self.registry.register(set, Default::default()) else {
                return false;
            };
            self.renderer_registrations
                .insert(builtins::ENCOURAGER_VIEW.into(), handle.clone());
            // Reconciliation drops adapters while the plugin is unregistered.
            // Restore the native renderer on every enable, including startup.
            self.right_renderers.insert(
                builtins::ENCOURAGER_VIEW.into(),
                right::encourager_renderer(),
            );
            self.encourager_registration = Some(handle);
            true
        } else if let Some(handle) = self.encourager_registration.take() {
            let _ = self.registry.unregister(&handle);
            self.renderer_registrations
                .remove(builtins::ENCOURAGER_VIEW);
            true
        } else {
            true
        }
    }
    pub(super) fn selected(&self) -> &ViewId {
        self.state.navigation()
    }
    pub(super) fn is_selected(&self, id: &str) -> bool {
        self.selected().as_str() == id
    }
    pub(super) fn collapsed(&self) -> bool {
        self.state.collapsed()
    }
    pub(super) fn set_collapsed(&mut self, collapsed: bool) {
        self.state.set_collapsed(collapsed);
        self.reconcile_instance_visibility();
    }
    fn update_context(&mut self, input: ContextInput) {
        if self.snapshot.input() == &input
            && self.reconciled_revision == Some(self.registry.revision())
        {
            return;
        }
        let session_changed = self.snapshot.input().session != input.session;
        self.snapshot = self
            .context
            .update(input)
            .expect("context version available")
            .clone();
        #[cfg(conduit_shell_desktop)]
        if let Some(shell) = &mut self.shell {
            shell.reconcile_registrations(&self.registry);
            shell.invalidate_context(self.snapshot.version());
        }
        self.state
            .reconcile(&self.registry, &self.snapshot)
            .expect("core fallbacks remain registered");
        // Choose the inspector only on first entry. Retain the user's view and
        // open/closed preference even when it is temporarily unavailable.
        if session_changed && self.snapshot.input().session.is_some() {
            let (view, open) = self
                .right_preference
                .clone()
                .unwrap_or_else(|| (ViewId::new(builtins::SESSION_DATA).unwrap(), true));
            if let Ok(request) = self.registry.prepare_view(&view, &self.snapshot) {
                let _ = self.state.open(&self.registry, &request, &self.snapshot);
                if !open {
                    self.state.close_right();
                }
            }
        }
        self.commands
            .retain(|_, binding| self.registry.is_registered(&binding.registration));
        self.status_providers
            .retain(|_, binding| self.registry.is_registered(&binding.registration));
        self.renderer_registrations
            .retain(|_, registration| self.registry.is_registered(registration));
        self.renderers
            .retain(|key, _| self.renderer_registrations.contains_key(key));
        self.right_renderers
            .retain(|key, _| self.renderer_registrations.contains_key(key));
        self.reconciled_revision = Some(self.registry.revision());
    }
    pub(super) fn revision(&self) -> NavigationRevision {
        NavigationRevision {
            registry: self.registry.revision(),
            icons: self.packages.revision,
            context: self.snapshot.version(),
            selected: self.selected().clone(),
            collapsed: self.collapsed(),
            running: self.snapshot.input().session_running,
            appearance: (
                palette().canvas,
                palette().sidebar_bg,
                palette().text,
                theme::background_visible(),
            ),
            cards: self.cards_revision,
        }
    }
    fn adapter(&self, view: &ViewId) -> Option<NavigationAdapter> {
        let descriptor = self.registry.view(view)?;
        if !self.renderer_bound(&descriptor.renderer) {
            return None;
        }
        self.renderers.get(&descriptor.renderer).copied()
    }
    fn renderer_bound(&self, key: &str) -> bool {
        self.renderer_registrations
            .get(key)
            .is_some_and(|registration| self.registry.is_registered(registration))
    }
    fn bind_renderer(&mut self, key: &str) {
        let view = self
            .registry
            .views()
            .find(|view| view.renderer == key)
            .expect("declared native renderer");
        let owner = self.registry.owner_for(view.id.as_str()).unwrap();
        self.renderer_registrations.insert(
            key.into(),
            self.registry.registration(owner).unwrap().clone(),
        );
        self.instances.retain_registered(&self.registry);
    }
    pub(super) fn navigation_refresh_on_notify(&self) -> bool {
        !self.collapsed()
            && self
                .adapter(self.selected())
                .is_some_and(|adapter| adapter.refresh_on_notify)
    }
    fn visible_instance_keys(&self) -> Vec<conduit::plugins::state::ViewInstanceKey> {
        [
            (!self.collapsed())
                .then(|| self.state.navigation_key())
                .flatten(),
            self.right_visible(self.is_selected(builtins::BRANCHES))
                .then(|| self.right_key())
                .flatten(),
        ]
        .into_iter()
        .flatten()
        .cloned()
        .collect()
    }
    fn reconcile_instance_visibility(&mut self) {
        let visible = self.visible_instance_keys();
        #[cfg(conduit_shell_desktop)]
        if let Some(shell) = &mut self.shell {
            shell.host.set_visible(&visible);
        }
        self.instances
            .reconcile(&self.registry, &self.snapshot, &visible, |_| true);
    }
    pub(super) fn stop_instances(&mut self) {
        self.instances.clear();
        #[cfg(conduit_shell_desktop)]
        self.stop_shell();
    }
    fn request(&self, item: &ActivityItem) -> Option<ActionRequest> {
        let request = self
            .registry
            .prepare_activity(&item.id, &self.snapshot)
            .ok()?;
        match &request {
            ActionRequest::OpenView(view) if self.adapter(&view.key().view).is_some() => {
                Some(request)
            }
            ActionRequest::Command(command) if self.command_bound(command.command()) => {
                Some(request)
            }
            _ => None,
        }
    }
    fn select(&mut self, id: &ViewId) -> conduit::plugins::Result<NavigationAdapter> {
        let request = self.registry.prepare_view(id, &self.snapshot)?;
        let view = self.registry.validate_view(&request, &self.snapshot)?;
        if view.location != Location::Navigation {
            return Err(conduit::plugins::Error("not a navigation view".into()));
        }
        let adapter = self
            .adapter(id)
            .ok_or_else(|| conduit::plugins::Error("navigation renderer unavailable".into()))?;
        self.state.open(&self.registry, &request, &self.snapshot)?;
        self.reconcile_instance_visibility();
        Ok(adapter)
    }
}

const RAIL_BUTTON_SIZE: f32 = 32.;

fn navigation_button_row() -> Div {
    h_flex()
        .relative()
        .w_full()
        .h(px(TAB_BAR_HEIGHT))
        .flex_shrink_0()
        .items_center()
        .justify_center()
}

// Rail rows are 36px + 4px gap. Reserve the usage and collapse controls,
// their gaps and the spacer gap. An overflow button needs one slot.
fn visible_activity_count(count: usize, height: f32) -> usize {
    let slots = ((height - 76.).max(0.) / 40.).floor() as usize;
    if count <= slots {
        count
    } else {
        slots.saturating_sub(1)
    }
}
fn activity_icon(name: &str) -> Option<FullIconName> {
    match name {
        "folder" => Some(FullIconName::Folder),
        "file" => Some(FullIconName::File),
        "git-fork" => Some(FullIconName::GitFork),
        "gallery-vertical-end" => Some(FullIconName::GalleryVerticalEnd),
        "play" => Some(FullIconName::Play),
        "layout-dashboard" => Some(FullIconName::LayoutDashboard),
        _ => None,
    }
}
impl ConduitApp {
    // The host polls even while idle. Compare borrowed values before building owned
    // workspace/session keys. Still validate membership when a session was removed.
    fn sync_plugin_input(&mut self) {
        let selected = self
            .selected_workspace
            .and_then(|index| self.store.workspaces.get(index))
            .filter(|w| w.path.is_absolute());
        let session_id = self
            .selected_session
            .filter(|id| selected.is_some_and(|w| w.sessions.iter().any(|s| s.id == *id)));
        let running = session_id.is_some_and(|id| self.session_control.runs.contains_key(&id));
        let document = self
            .active_file
            .map(|id| ("file", id))
            .or_else(|| self.active_diff.map(|id| ("diff", id)));
        let input = self.plugins.snapshot.input();
        let same_document = match (input.document.as_deref(), document) {
            (None, None) => true,
            (Some(old), Some((kind, id))) => old
                .split_once(':')
                .is_some_and(|(prefix, value)| prefix == kind && value.parse::<u64>() == Ok(id)),
            _ => false,
        };
        if self.plugins.reconciled_revision == Some(self.plugins.registry.revision())
            && input.workspace.as_ref().map(WorkspaceKey::path)
                == selected.map(|w| w.path.as_path())
            && input.session.as_ref().map(|key| key.id) == session_id
            && input.session_running == running
            && input.writable == self.writable
            && input.closing == self.closing
            && same_document
        {
            return;
        }
        let workspace = selected.and_then(|w| WorkspaceKey::from_host_path(w.path.clone()).ok());
        let session = session_id
            .zip(workspace.as_ref())
            .map(|(id, key)| SessionKey {
                workspace: key.clone(),
                id,
            });
        self.plugins.update_context(ContextInput {
            workspace,
            session,
            document: document.map(|(kind, id)| format!("{kind}:{id}")),
            session_running: running,
            writable: self.writable,
            closing: self.closing,
        });
    }

    pub(super) fn sync_plugin_context(&mut self) {
        use conduit::plugins::context::ScopeKey;
        let removed =
            self.plugins
                .right_key()
                .is_some_and(|key| match &key.scope {
                    ScopeKey::Global => false,
                    ScopeKey::Workspace(key) => {
                        !self.store.workspaces.iter().any(|w| w.path == key.path())
                    }
                    ScopeKey::Session { workspace, id } => !self.store.workspaces.iter().any(|w| {
                        w.path == workspace.path() && w.sessions.iter().any(|s| s.id == *id)
                    }),
                });
        self.sync_plugin_input();
        self.plugins.session_data.retain(|key, _| {
            self.store.workspaces.iter().any(|workspace| {
                workspace.path == key.workspace.path()
                    && workspace
                        .sessions
                        .iter()
                        .any(|session| session.id == key.id)
            })
        });
        if removed {
            self.plugins
                .state
                .reset_right(&self.plugins.registry, &self.plugins.snapshot)
                .expect("core fallback remains registered");
        }
        #[cfg(conduit_shell_desktop)]
        let has_shell = self.plugins.shell.is_some();
        #[cfg(not(conduit_shell_desktop))]
        let has_shell = false;
        if !has_shell && self.plugins.instances.is_empty() {
            return;
        }
        let visible = if self.startup.is_some() {
            vec![]
        } else {
            self.plugins.visible_instance_keys()
        };
        self.plugins.instances.reconcile(
            &self.plugins.registry,
            &self.plugins.snapshot,
            &visible,
            |key| match &key.scope {
                ScopeKey::Global => true,
                ScopeKey::Workspace(key) => {
                    self.store.workspaces.iter().any(|w| w.path == key.path())
                }
                ScopeKey::Session { workspace, id } => {
                    self.store.workspaces.iter().any(|w| {
                        w.path == workspace.path() && w.sessions.iter().any(|s| s.id == *id)
                    })
                }
            },
        );
        #[cfg(conduit_shell_desktop)]
        if let Some(shell) = &mut self.plugins.shell {
            shell.host.set_visible(&visible);
        }
    }
    fn select_navigation(&mut self, id: &ViewId) -> conduit::plugins::Result<NavigationAdapter> {
        self.sync_plugin_context();
        self.plugins.select(id)
    }
    pub(super) fn open_navigation(&mut self, id: &ViewId, cx: &mut Context<Self>) {
        match self.select_navigation(id) {
            Ok(adapter) => (adapter.activate)(self, cx),
            Err(error) => {
                self.notify_feedback(
                    NoticeSource::App,
                    NoticeLevel::Error,
                    conduit::i18n::format(
                        "plugin_ui.unable_to_open_navigation",
                        &[("error", format!("{}", error))],
                    ),
                    None,
                    cx,
                );
            }
        }
        cx.notify();
    }
    fn dispatch_navigation(&mut self, request: &ActionRequest, cx: &mut Context<Self>) {
        self.sync_plugin_context();
        let ActionRequest::OpenView(view) = request else {
            return;
        };
        let validated = self
            .plugins
            .registry
            .validate_view(view, &self.plugins.snapshot);
        if validated.is_err() {
            return;
        }
        if let Some(adapter) = self.plugins.adapter(&view.key().view)
            && self
                .plugins
                .state
                .open(&self.plugins.registry, view, &self.plugins.snapshot)
                .is_ok()
        {
            self.plugins.reconcile_instance_visibility();
            (adapter.activate)(self, cx);
            cx.notify();
        }
    }
    pub(super) fn workspace_navigation_active(&self) -> bool {
        self.plugins.is_selected(builtins::WORKSPACES)
    }
    fn render_branch_navigation(&mut self, cx: &mut Context<Self>) -> AnyElement {
        self.branch_manager
            .as_ref()
            .map(|v| v.read(cx).tree.clone().into_any_element())
            .unwrap_or_else(|| div().into_any_element())
    }
    fn activity_selected(&self, item: &ActivityItem) -> bool {
        matches!(&item.action, ActivityAction::OpenView(id) if id == self.plugins.selected())
    }
    fn activity_button(&self, item: &ActivityItem, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.activity_selected(item);
        let icon = Icon::new(activity_icon(&item.icon).unwrap_or(FullIconName::CirclePile));
        let icon = if selected {
            icon.text_color(rgb(palette().activity_running))
        } else {
            icon
        };
        let adapter = match &item.action {
            ActivityAction::OpenView(id) => self.plugins.adapter(id),
            _ => None,
        };
        let id = adapter
            .filter(|a| !a.element_id.is_empty())
            .map(|a| a.element_id.to_owned())
            .unwrap_or_else(|| item.id.to_string());
        let request = self.plugins.request(item);
        let pending = self.session_control.unread_completed.len() + self.session_control.runs.len();
        let badge = adapter.is_some_and(|a| a.task_badge);
        let tooltip = if badge {
            conduit::i18n::format(
                "plugin_ui.running_or_unread_tasks",
                &[
                    ("arg0", contribution_title(item.id.as_str(), &item.title)),
                    ("pending", format!("{}", pending)),
                ],
            )
        } else {
            contribution_title(item.id.as_str(), &item.title)
        };
        let button = Button::new(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .ghost()
            .focus_ring(true)
            .small()
            .compact()
            .w(px(RAIL_BUTTON_SIZE))
            .h(px(RAIL_BUTTON_SIZE))
            .flex_shrink_0()
            .icon(icon)
            .selected(selected)
            .tooltip(tooltip)
            .accessibility_label(contribution_title(item.id.as_str(), &item.title))
            .disabled(request.is_none())
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(request) = &request {
                    this.dispatch_activity(request, window, cx);
                }
            }));
        let is_cards =
            matches!(&item.action, ActivityAction::OpenView(id) if id.as_str() == builtins::CARDS);
        let (button, cards_badge) = if is_cards {
            self.cards_rail_motion(button.into_any_element(), cx)
        } else {
            (button.into_any_element(), None)
        };
        navigation_button_row()
            .child(button)
            .when_some(cards_badge, |row, badge| row.child(badge))
            .when(badge && pending > 0, |row| {
                row.child(
                    h_flex()
                        .debug_selector(|| "nav-workspaces-badge".into())
                        .absolute()
                        .top_0()
                        .right_0()
                        .min_w(px(14.))
                        .h(px(14.))
                        .px(px(3.))
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(rgb(palette().text))
                        .text_color(rgb(palette().on_text))
                        .text_size(ui_text_size(10.))
                        .line_height(relative(1.))
                        .child(if pending > 99 {
                            "99+".to_owned()
                        } else {
                            pending.to_string()
                        }),
                )
            })
            .into_any_element()
    }
    pub(super) fn branch_toolbar_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let colors = palette();
        let updates = [
            (
                IconName::ArrowDown,
                colors.activity_running,
                self.incoming_commits(),
            ),
            (
                IconName::ArrowUp,
                colors.activity_completed,
                self.pending_push_status(),
            ),
        ];
        let counts = updates
            .iter()
            .filter_map(|(arrow, color, status)| {
                let (count, _) = status.as_ref()?;
                let label = if *count > 99 {
                    "99+".to_owned()
                } else {
                    count.to_string()
                };
                Some(
                    h_flex()
                        .items_center()
                        .gap(px(2.))
                        .text_color(rgb(*color))
                        .text_size(ui_text_size(12.))
                        .line_height(relative(1.))
                        .child(
                            Icon::new(arrow.clone())
                                .size(px(14.))
                                .text_color(rgb(*color)),
                        )
                        .child(label),
                )
            })
            .collect::<Vec<_>>();
        let tooltip = updates
            .into_iter()
            .filter_map(|(_, _, status)| status.map(|(_, tooltip)| tooltip))
            .collect::<Vec<_>>()
            .join("\n");
        let branch_tooltip = if tooltip.is_empty() {
            conduit::i18n::text_static("plugin_ui.git_branches_and_log").to_owned()
        } else {
            conduit::i18n::format(
                "plugin_ui.git_branches_and_log_27c010",
                &[("tooltip", tooltip)],
            )
        };
        let current_branch = self
            .git
            .repository
            .as_ref()
            .filter(|repository| !repository.detached)
            .map(|repository| repository.current.clone());
        let mut button = Button::new("nav-branches")
            .debug_selector(|| "git-branch-trigger".into())
            .ghost()
            .small()
            .compact()
            .flex_shrink_0()
            .icon(FullIconName::GitBranch)
            .selected(self.branch_navigation_open())
            .tooltip(branch_tooltip.clone())
            .accessibility_label(branch_tooltip)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| {
                if this.branch_navigation_open() {
                    this.leave_branch_navigation();
                    cx.notify();
                } else {
                    this.show_branch_navigation(window, cx);
                }
            }));
        if let Some(branch) = current_branch {
            button = button.child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .text_size(ui_text_size(12.))
                    .child(branch),
            );
        }
        let button = button.when(!counts.is_empty(), |button| {
            button.child(
                h_flex()
                    .id("nav-branches-counts")
                    .test_support()
                    .debug_selector(|| "nav-branches-counts".into())
                    .items_center()
                    .gap(px(4.))
                    .children(counts),
            )
        });
        h_flex()
            .items_center()
            .gap(px(4.))
            .flex_shrink_0()
            .child(button)
            .into_any_element()
    }

    pub(super) fn render_navigation(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.sync_plugin_context();
        let items: Vec<_> = self
            .plugins
            .registry
            .activities(&self.plugins.snapshot)
            .into_iter()
            .cloned()
            .collect();
        let height =
            f32::from(window.viewport_size().height - gpui_kit::component::TITLE_BAR_HEIGHT);
        let visible = visible_activity_count(items.len(), height);
        let mut rail = v_flex()
            .w(px(38.))
            .h_full()
            .flex_shrink_0()
            // Start at the same top edge as the navigation header and tab bar.
            .items_center()
            .gap_1()
            .bg(chrome_background(palette().sidebar_bg))
            .border_r_1()
            .border_color(rgb(palette().border))
            .children(
                items[..visible]
                    .iter()
                    .map(|item| self.activity_button(item, cx)),
            );
        if visible < items.len() {
            let hidden: Vec<_> = items[visible..]
                .iter()
                .map(|item| {
                    (
                        item.clone(),
                        self.plugins.request(item),
                        self.activity_selected(item),
                    )
                })
                .collect();
            let selected = hidden.iter().any(|(_, _, selected)| *selected);
            let icon = Icon::new(IconName::Ellipsis);
            let icon = if selected {
                icon.text_color(rgb(palette().activity_running))
            } else {
                icon
            };
            let app = cx.entity();
            rail = rail.child(
                navigation_button_row().child(
                    Button::new("nav-more")
                        .debug_selector(|| "nav-more".into())
                        .ghost()
                        .small()
                        .compact()
                        .w(px(RAIL_BUTTON_SIZE))
                        .h(px(RAIL_BUTTON_SIZE))
                        .flex_shrink_0()
                        .icon(icon)
                        .selected(selected)
                        .tooltip(conduit::i18n::text_static("plugin_ui.more_features"))
                        .accessibility_label(conduit::i18n::text_static("plugin_ui.more_features"))
                        .dropdown_menu(move |mut menu, _, _| {
                            // Keep every contribution reachable even when the menu has
                            // more rows than the rail or the window can display. The
                            // menu recomputes its default height limit on each resize.
                            menu = menu.scrollable(true);
                            for (item, request, selected) in &hidden {
                                let app = app.clone();
                                let request = request.clone();
                                let label = contribution_title(item.id.as_str(), &item.title);
                                let debug = format!("nav-more-{}", item.id);
                                let entry = PopupMenuItem::element(move |_, _| {
                                    div()
                                        .id(SharedString::from(debug.clone()))
                                        .test_support()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .debug_selector({
                                            let debug = debug.clone();
                                            move || debug.clone()
                                        })
                                        .child(label.clone())
                                })
                                .checked(*selected)
                                .disabled(request.is_none())
                                .icon(activity_icon(&item.icon).unwrap_or(FullIconName::CirclePile))
                                .on_click(move |_, window, cx| {
                                    if let Some(request) = &request {
                                        app.update(cx, |app, cx| {
                                            app.dispatch_activity(request, window, cx)
                                        });
                                    }
                                });
                                menu = menu.item(entry);
                            }
                            menu
                        }),
                ),
            );
        }
        let rail = rail
            .when_some(self.cards_flight_overlay(), |rail, flight| {
                rail.child(flight)
            })
            .when_some(self.cards_confetti_overlay(), |rail, burst| {
                rail.child(burst)
            })
            .child(div().flex_1());
        let rail = rail.child(
            navigation_button_row().child(
                self.usage_button(cx, None)
                    .w(px(RAIL_BUTTON_SIZE))
                    .h(px(RAIL_BUTTON_SIZE))
                    .flex_shrink_0()
                    .debug_selector(|| "navigation-usage".into()),
            ),
        );
        let compact = self.compact_workspace_rail(window);
        let rail_only = compact || self.plugins.collapsed();
        let rail = rail.child(
            Button::new("nav-collapse")
                .debug_selector(|| "nav-collapse".into())
                .ghost()
                .small()
                .compact()
                .w(px(RAIL_BUTTON_SIZE))
                .h(px(RAIL_BUTTON_SIZE))
                .flex_shrink_0()
                .icon(if rail_only {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronLeft
                })
                .tooltip(conduit::i18n::text_static(
                    "plugin_ui.expand_collapse_sidebar",
                ))
                .cursor_pointer()
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.compact_workspace_rail(window) {
                        this.close_right_view(window, cx);
                        this.plugins.set_collapsed(false);
                    } else {
                        this.plugins.set_collapsed(!this.plugins.collapsed());
                    }
                    this.activate_git_navigation(cx);
                    cx.notify();
                })),
        );

        if rail_only {
            return rail.into_any_element();
        }
        let renderer = self
            .plugins
            .adapter(self.plugins.selected())
            .map(|adapter| adapter.render);
        let pane = renderer.map(|render| render(self, cx)).unwrap_or_else(|| {
            div()
                .p_3()
                .child(conduit::i18n::text_static(
                    "plugin_ui.navigation_view_unavailable",
                ))
                .into_any_element()
        });
        h_flex()
            .id("navigation-panel")
            .test_support()
            .debug_selector(|| "navigation-panel".into())
            .size_full()
            .child(rail)
            .child(div().flex_1().min_w_0().h_full().child(pane))
            .into_any_element()
    }
}

fn contribution_title(id: &str, title: &str) -> String {
    if id.starts_with("conduit.") {
        conduit::i18n::retained(title).to_string()
    } else {
        title.to_string()
    }
}
