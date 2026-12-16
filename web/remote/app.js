"use strict";

const $ = (id) => document.getElementById(id);
const apiPath = "/api/remote/v1";
const stateLabels = {
  idle: "空闲", busy: "原生会话正在其他标签运行", pending_save: "正在保存",
  running: "运行中", waiting_input: "等待回答", waiting_approval: "等待审批",
  cancelling: "正在停止", cleanup_blocked: "电脑正在重新清理进程",
  external_running: "外部会话运行中", external_unknown: "外部状态待确认",
};
const sessionStateLabels = {
  idle: "空闲", busy: "其他标签运行", pending_save: "保存中",
  running: "运行中", waiting_input: "待回答", waiting_approval: "待审批",
  cancelling: "停止中", cleanup_blocked: "需清理",
  external_running: "外部运行中", external_unknown: "状态待确认",
};
const model = {
  auth: null, ready: false, system: null, workspace: null, workspaces: [], session: null, approval: null, archived: false,
  sessions: [], history: [], latest: [], earlierCursor: null, nextSession: null,
  liveRevision: 0, liveUpdates: new Map(),
  eventSource: null, timer: null, updating: false, again: false, online: false,
  pending: null, checking: false, metadata: null, generation: 0,
  authRetry: true, sessionPages: 1, loadingOlder: false,
  sessionFresh: false, models: null, statusRequest: null,
  permissions: null, permissionsStale: false, permissionSequence: 0,
  settings: null, settingsVersion: null, defaultModels: null, defaultSequence: 0,
  providers: [], providerDraft: null, providerSequence: 0,
  lastStatusAt: 0, browserOpen: false, resumeChat: true, restoredWorkspace: null, workspaceChoiceRequired: false,
};
let pairSecret = new URLSearchParams(location.hash.slice(1)).get("pair");
if (location.hash) history.replaceState(null, "", location.pathname);

function stored(key, value) {
  try {
    if (value === undefined) return sessionStorage.getItem(key);
    if (value === null) sessionStorage.removeItem(key);
    else sessionStorage.setItem(key, value);
  } catch { /* A private browser can deny tab storage. */ }
}

let noticeVersion = 0;
function notice(text = "", duration = 0) {
  const version = ++noticeVersion;
  const element = $("notice");
  element.textContent = text;
  element.hidden = !text;
  // Timed notices confirm success; persistent ones need attention.
  element.dataset.tone = duration ? "info" : "warn";
  // Re-entering the top layer keeps the notice above an open drawer or sheet.
  try {
    if (element.matches?.(":popover-open")) element.hidePopover();
    if (text) element.showPopover?.();
  } catch { /* Browsers without popovers fall back to the fixed-position layout. */ }
  if (duration) setTimeout(() => { if (version === noticeVersion) notice(); }, duration);
}

class HttpError extends Error {
  constructor(status, message) { super(message); this.status = status; }
}

async function api(path, options = {}) {
  const response = await fetch(apiPath + path, {
    cache: "no-store", credentials: "same-origin", ...options,
    signal: AbortSignal.timeout(10000),
  });
  if (response.status === 204) return null;
  const data = await response.json().catch(() => null);
  if (!response.ok) throw new HttpError(response.status, data?.message || `请求失败 (${response.status})`);
  return data;
}

function online(value) {
  model.online = value;
  if (!value) model.sessionFresh = false;
  $("connection").dataset.online = String(value);
  const instance = model.system?.desktop_profile === "development" ? "开发版" : "桌面端";
  $("connection").textContent = value ? `${instance}已连接${model.system?.device_permissions?.control === false ? " · 只读" : ""}` : "电脑未连接";
  const scope = model.system?.workspace_scope?.kind === "selected" ? " · 仅限指定工作空间" : "";
  $("connection").title = (model.system?.desktop_pid ? `Conduit ${model.system.desktop_version || ""} · ${instance} · PID ${model.system.desktop_pid}` : "") + scope;
  $("instance").textContent = model.system?.desktop_pid
    ? [model.system.desktop_version && `v${model.system.desktop_version}`, `PID ${model.system.desktop_pid}`].filter(Boolean).join(" · ") : "";
  renderSessionStatus();
  renderWorkspaces();
  if (!value && (!model.session || model.browserOpen)) renderSessions();
  controls();
}

function connectivity(error) {
  online(false);
  if (error.status === 401) {
    model.generation++;
    model.auth = null;
    model.authRetry = false;
    model.ready = false;
    model.eventSource?.close();
    model.eventSource = null;
    closeSessionBrowser();
    show();
    if (model.pending) notice("配对已失效。待确认的请求不会自动重发，请配对后先检查会话。");
  }
}

function controls() {
  const session = model.session;
  const blocked = !model.online || !model.ready || !model.system?.writable;
  $("new-session").disabled = blocked || !model.workspace || !!model.pending;
  $("open-settings").disabled = !model.online || !model.ready
    || model.system?.device_permissions?.configure !== true || !!model.pending;
  $("manage").disabled = blocked || !session || !!model.pending;
  $("create-save").disabled = $("new-session").disabled;
  $("manage-save").disabled = $("manage").disabled;
  $("send").disabled = blocked || !model.sessionFresh || !!model.pending || !session || session.archived || session.state !== "idle" || !model.chatReady || session.queued || !$("draft").value.trim();
  $("choose-model").disabled = blocked || !model.sessionFresh || !session || session.state !== "idle" || session.queued || !!model.pending;
  $("model-save").disabled = $("choose-model").disabled || !model.models?.can_change || model.models.session_id !== session?.id;
  const reasoning = modelReasoning();
  if (model.models?.reasoning_effort !== undefined && (!reasoning || !reasoning.includes($("model-reasoning").value))) $("model-save").disabled = true;
  for (const id of ["model-channel", "model-name", "model-reasoning"]) $(id).disabled = $("choose-model").disabled || !model.models?.can_change;
  $("choose-permission").hidden = model.system?.session_permissions?.version !== 1;
  $("choose-permission").disabled = $("choose-model").disabled || !!session?.archived || $("choose-permission").hidden;
  const permission = model.permissions;
  const permissionBlocked = $("choose-permission").disabled || !permission?.can_change || permission.confined
    || permission.session_id !== session?.id || permission.engine !== session?.engine
    || permission.epoch !== model.system?.host_epoch || model.permissionsStale;
  $("permission-level").disabled = permissionBlocked;
  $("permission-save").disabled = permissionBlocked || !permission?.choices.includes($("permission-level").value)
    || $("permission-level").value === permission?.permission;
  if (model.permissionsStale || (permission && permission.epoch !== model.system?.host_epoch))
    $("permission-hint").textContent = "设置或连接已变化，请重新打开执行权限后再保存。";
  $("stop").hidden = !session?.run_id || ["cancelling", "cleanup_blocked"].includes(session.state);
  $("stop").disabled = blocked;
  $("more-sessions").disabled = !model.online || model.updating;
  $("older").disabled = !model.online || model.updating || model.loadingOlder;
  $("hint").textContent = model.pending?.kind === "send" ? "正在确认保存结果…" : model.system?.device_permissions?.control === false ? "此设备为只读，可查看历史和实时回复。请在被控电脑允许控制后再操作。" : session?.archived ? "取消归档后可发送" : session?.queued ? "电脑上有待发消息"
    : session?.state === "external_running" ? "会话在其他实例运行，请在原窗口处理。此处显示已保存内容。"
    : session?.state === "external_unknown" ? "尚无法确认原生会话状态，暂不可发送。请检查电脑上的原窗口。" : "";
  syncApprovalControls();
  if (model.settings) syncSettingsControls();
  if (model.providerDraft) syncProviderControls();
}

function syncApprovalControls() {
  const disabled = !!model.pending || !!model.approval?.submitted
    || !model.online || !model.sessionFresh || !model.ready || !model.system?.writable || !model.session?.run_id;
  for (const control of $("approval").querySelectorAll("button, input")) control.disabled = disabled;
}

function show() {
  $("pairing").hidden = !!model.auth;
  $("pair-form").hidden = !pairSecret;
  // Chat and the drawer switch workspaces from the drawer; only the inline list shows the bar.
  $("workspace-bar").hidden = !model.auth || !!model.session || model.browserOpen;
  $("home-slot").hidden = !model.auth || !!model.session || model.browserOpen;
  $("home").hidden = !model.auth || (!!model.session && !model.browserOpen);
  $("chat").hidden = !model.auth || !model.session;
  controls();
}

function events() {
  if (model.eventSource) return;
  const session = model.session?.id || "";
  const stream = new EventSource(apiPath + `/events?session=${session}`);
  model.eventSource = stream;
  stream.addEventListener("refresh", refreshSoon);
  stream.addEventListener("live", event => { if (model.eventSource === stream) liveMessage(event); });
  stream.onerror = () => { online(false); refreshSoon(); };
}

function liveMessage(event) {
  const data = JSON.parse(event.data);
  if (data.session_id !== String(model.session?.id)) return;
  const item = {
    id: data.id,
    kind: data.kind,
    text_preview: data.text_preview,
    content_truncated: data.content_truncated,
  };
  model.liveUpdates.set(item.id, {item, revision: ++model.liveRevision});
  upsertLiveMessage(item);
  renderMessages("ready");
  model.chatReady = true;
}

function upsertLiveMessage(item) {
  const page = model.history.some(message => message.id === item.id) ? model.history : model.latest;
  const index = page.findIndex(message => message.id === item.id);
  if (index < 0) page.push(item);
  else page[index] = { ...page[index], ...item };
}

function desktopRestarted() {
  model.generation++;
  model.liveUpdates.clear();
  model.restoredWorkspace = model.workspace ? {id: model.workspace.id, name: model.workspace.name} : null;
  model.auth = null;
  model.authRetry = true;
  model.system = null;
  model.workspace = null;
  model.ready = false;
  model.sessionFresh = false;
  model.eventSource?.close();
  model.eventSource = null;
  notice("电脑上的 Conduit 已重启，已自动恢复连接。", 4000);
  refreshSoon();
}

function renderSessionStatus() {
  const session = model.session;
  if (!session) return;
  const status = !model.online ? "连接中断，状态待同步" : !model.sessionFresh ? "正在同步状态" : (stateLabels[session.state] || "未知状态");
  $("state").textContent = `${session.engine} · ${status}`;
  $("state").dataset.state = model.sessionFresh ? session.state : "unknown";
  $("chat-workspace").textContent = model.workspaces.find(item => item.id === session.workspace_id)?.name || model.workspace?.name || "";
  $("choose-model").textContent = session.model || "默认模型";
  $("choose-model").title = `当前模型：${session.model || "默认模型"}`;
  $("model-context").textContent = !model.sessionFresh ? "状态待同步" : session.state === "idle" ? "下一条生效" : "结束后可切换";
  $("activity").textContent = model.sessionFresh ? session.activity || "" : "";
  $("elapsed").textContent = model.sessionFresh && session.elapsed_seconds != null ? `${session.elapsed_seconds} 秒` : "";
  $("activity").title = $("activity").textContent;
}

async function readWorkspaces(generation) {
  const items = [];
  let cursor;
  do {
    const page = await api(`/workspaces${cursor ? `?cursor=${encodeURIComponent(cursor)}` : ""}`);
    if (generation !== model.generation) return null;
    items.push(...page.items);
    cursor = page.next_cursor;
  } while (cursor);
  return items;
}

function renderWorkspaces() {
  for (const id of ["workspace", "drawer-workspace"]) {
    const container = $(id);
    const existing = new Map([...container.children].map(button => [button.dataset.workspaceId, button]));
    const tabs = model.workspaces.map(item => {
      let button = existing.get(item.id);
      if (!button) {
        button = document.createElement("button");
        button.type = "button";
        button.className = "workspace-tab";
        button.dataset.workspaceId = item.id;
        const name = document.createElement("span");
        const running = document.createElement("span");
        running.className = "workspace-running";
        button.append(name, running);
        button.addEventListener("click", () => switchWorkspace(item.id));
      }
      button.children[0].textContent = item.name;
      button.children[1].textContent = String(item.running_count || 0);
      button.children[1].hidden = !model.online || !item.running_count;
      button.setAttribute("aria-pressed", String(item.id === model.workspace?.id));
      button.title = `${item.name}${model.online && item.running_count ? ` · ${item.running_count} 运行中` : ""}`;
      button.setAttribute("aria-label", button.title);
      return button;
    });
    // Keep focused tabs and horizontal scroll stable during live updates.
    if (tabs.length !== container.children.length || tabs.some((tab, i) => tab !== container.children[i])) container.replaceChildren(...tabs);
  }
  $("space-title").textContent = model.workspace?.name || "会话";
  // The chat view has no workspace tabs, so surface other running work on the menu button.
  // Workspace counts include the open session whenever the desktop treats it as busy.
  const total = model.online ? model.workspaces.reduce((sum, item) => sum + (item.running_count || 0), 0) : 0;
  const current = model.session;
  const counted = !!current && model.sessionFresh && !["idle", "external_unknown"].includes(current.state)
    && model.workspaces.some(item => item.id === (current.workspace_id || model.workspace?.id));
  const running = Math.max(0, total - (counted ? 1 : 0));
  $("menu-badge").textContent = String(running);
  $("menu-badge").hidden = !running;
  $("back").setAttribute("aria-label", running ? `切换会话，其他 ${running} 个会话运行中` : "切换会话");
}

function switchWorkspace(id) {
  const workspace = model.workspaces.find(item => item.id === id);
  if (!workspace || workspace.id === model.workspace?.id) return;
  model.workspace = workspace;
  model.workspaceChoiceRequired = false;
  stored("conduit-workspace", id);
  model.sessionFresh = false;
  exitChat();
  model.resumeChat = !model.browserOpen;
  if (model.resumeChat) archivedTab(false);
  renderWorkspaces();
}

function openSessionBrowser() {
  model.browserOpen = true;
  model.resumeChat = false;
  $("session-dialog-body").append($("home"));
  renderSessions();
  show();
  $("session-dialog").showModal();
  refreshSoon();
}

function closeSessionBrowser() {
  model.browserOpen = false;
  if ($("session-dialog").open) $("session-dialog").close();
  $("home-slot").append($("home"));
  show();
}

function refreshSoon() {
  if (document.hidden || model.timer) return;
  model.timer = setTimeout(() => { model.timer = null; void refresh(); }, 180);
}

async function refreshSessionStatus(generation) {
  const id = model.session?.id;
  if (!id) return null;
  const pending = model.statusRequest;
  if (pending?.generation === generation && pending.id === id) return pending.promise;
  const request = { id, generation };
  request.promise = (async () => {
    const session = await api(`/sessions/${id}`);
    if (generation !== model.generation || model.session?.id !== id) return null;
    model.session = session;
    model.sessionFresh = true;
    model.lastStatusAt = Date.now();
    online(true);
    $("title").textContent = session.title;
    return session;
  })();
  model.statusRequest = request;
  try { return await request.promise; }
  finally { if (model.statusRequest === request) model.statusRequest = null; }
}

async function refresh() {
  if (document.hidden || (!model.auth && (pairSecret || !model.authRetry))) return;
  if (model.updating) {
    model.again = true;
    // History may need multiple pages; keep runtime status live while it loads.
    const generation = model.generation;
    try { await refreshSessionStatus(generation); }
    catch (error) { if (generation === model.generation) connectivity(error); }
    return;
  }
  model.updating = true;
  controls();
  const generation = model.generation;
  try {
    if (!model.auth) {
      const auth = await api("/auth/session");
      if (generation !== model.generation) return;
      model.auth = auth;
      show();
    }
    {
      const [system, workspaces] = await Promise.all([api("/system"), readWorkspaces(generation)]);
      if (generation !== model.generation) return;
      if (model.system && model.system.host_epoch !== system.host_epoch) {
        // The desktop restarted but restored this pairing. Workspace IDs and the CSRF
        // token are per-launch, so reload them; unconfirmed requests stay for checking.
        desktopRestarted();
        return;
      }
      model.system = { ...system, local_time: Math.floor(Date.now() / 1000) };
      model.workspaces = workspaces;
      const selected = model.workspace?.id || stored("conduit-workspace");
      // Current desktops use persistent identities. Older desktops may change IDs;
      // only restore by name when it is unambiguous.
      const restored = model.restoredWorkspace;
      model.restoredWorkspace = null;
      const matches = restored ? workspaces.filter(item => item.name === restored.name) : [];
      model.workspace = workspaces.find(item => item.id === selected || item.id === restored?.id)
        || (matches.length === 1 ? matches[0] : null)
        || (restored || model.workspaceChoiceRequired ? null : workspaces[0]) || null;
      if (restored && !model.workspace) {
        model.workspaceChoiceRequired = true;
        model.resumeChat = false;
        model.sessions = [];
        notice("无法唯一确定之前的工作区，请重新选择。");
      }
      if (model.workspace) stored("conduit-workspace", model.workspace.id);
      model.ready = true;
      renderWorkspaces();
      events();
    }
    if (!model.session || model.browserOpen) {
      await refreshSessionList(generation);
      if (generation !== model.generation) return;
    }
    if (model.session) {
      const id = model.session.id;
      // Show authoritative activity before fetching potentially slow history.
      await refreshSessionStatus(generation);
      if (generation !== model.generation) return;
      if (model.loadingOlder) return;
      const liveRevision = model.liveRevision;
      const previous = [...model.history, ...model.latest];
      const [messages, approvals] = await Promise.all([
        api(`/sessions/${id}/messages`), api(`/sessions/${id}/approvals`),
      ]);
      if (generation !== model.generation) return;
      const transcript = await mergeMessages(id, messages, generation, previous);
      if (generation !== model.generation) return;
      model.approval = approvals.items[0] || null;
      model.chatReady = messages.transcript_state === "ready";
      if (transcript) {
        model.history = transcript.history;
        model.latest = messages.items;
        model.earlierCursor = transcript.cursor;
        // HTTP may finish after a newer SSE update. Apply only events received
        // during this snapshot, preserving chronological position and metadata.
        for (const [key, update] of model.liveUpdates) {
          if (update.revision > liveRevision) upsertLiveMessage(update.item);
          else model.liveUpdates.delete(key);
        }
      }
      renderSessionStatus();
      renderMessages(messages.transcript_state);
      renderApproval();
    }
    $("sync-time").textContent = `已同步 ${new Date().toLocaleTimeString([], {hour: "2-digit", minute: "2-digit", second: "2-digit"})}`;
    online(true);
    void checkPending();
  } catch (error) {
    if (generation !== model.generation) return;
    if (error.status === 404 && model.session) {
      exitChat();
      notice("此会话已从工作区移除。");
    } else connectivity(error);
  } finally {
    model.updating = false;
    controls();
    if (model.again) { model.again = false; refreshSoon(); }
  }
}

async function refreshSessionList(generation) {
  // Rebuild the loaded prefix atomically when the desktop inserts or reorders sessions.
  const items = new Map();
  let cursor;
  let pages = 0;
  if (model.workspace) {
    do {
      const page = await api(sessionPath(cursor));
      if (generation !== model.generation) return;
      for (const item of page.items) items.set(item.id, item);
      cursor = page.next_cursor;
      pages++;
    } while (cursor && pages < model.sessionPages);
  }
  model.sessions = [...items.values()];
  model.nextSession = cursor;
  model.sessionPages = pages || 1;
  model.online = true;
  model.lastStatusAt = Date.now();
  renderSessions();
  if (model.resumeChat && !model.session && !model.browserOpen) {
    model.resumeChat = false;
    const previous = stored(`conduit-last-session-${model.workspace?.id}`);
    const session = model.sessions.find(item => item.id === previous) || model.sessions[0];
    if (session) openChat(session);
  }
}

async function mergeMessages(id, messages, generation, previous = [...model.history, ...model.latest]) {
  if (messages.transcript_state !== "ready") return null;
  const known = new Set(previous.map(({id}) => id));
  let incoming = messages.items;
  let cursor = messages.next_cursor;
  let overlap = incoming.some(({id}) => known.has(id));
  // A phone can resume after more than one page arrived. Walk back to the
  // loaded transcript before merging, including messages missed while asleep.
  while (known.size && !overlap && cursor) {
    const page = await api(`/sessions/${id}/messages?cursor=${encodeURIComponent(cursor)}`);
    if (generation !== model.generation) return null;
    if (page.transcript_state !== "ready") throw new Error("会话记录正在重新载入");
    incoming = page.items.concat(incoming);
    overlap = page.items.some(({id}) => known.has(id));
    cursor = page.next_cursor;
  }
  if (overlap) incoming = incoming.slice(incoming.findIndex(({id}) => known.has(id)));
  const combined = new Map((overlap ? previous : []).map((item) => [item.id, item]));
  for (const item of incoming) combined.set(item.id, item);
  const latest = new Set(messages.items.map(({id}) => id));
  return {
    history: [...combined.values()].filter(({id}) => !latest.has(id)),
    cursor: overlap ? model.earlierCursor : cursor,
  };
}

function sessionPath(cursor) {
  const params = new URLSearchParams({ archived: String(model.archived) });
  if (cursor) params.set("cursor", cursor);
  return `/workspaces/${model.workspace.id}/sessions?${params}`;
}

function renderSessions() {
  $("session-count").textContent = `${model.sessions.length}${model.nextSession ? "+" : ""} 个${model.archived ? "已归档" : ""}会话`;
  const key = JSON.stringify([model.online, model.archived, model.session?.id, model.nextSession,
    model.sessions.map(({id, title, engine, model, pinned, state}) => [id, title, engine, model, pinned, state])]);
  if ($("sessions").dataset.key === key) return;
  $("sessions").dataset.key = key;
  const items = model.sessions.map((session) => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "session";
    button.setAttribute("aria-current", String(session.id === model.session?.id));
    const info = document.createElement("span");
    info.className = "session-info";
    const title = document.createElement("strong");
    const titleText = document.createElement("span");
    titleText.textContent = session.title;
    if (session.pinned) {
      const svg = "http://www.w3.org/2000/svg";
      const pin = document.createElementNS(svg, "svg");
      pin.setAttribute("viewBox", "0 0 24 24");
      pin.setAttribute("class", "session-pin");
      pin.setAttribute("role", "img");
      pin.setAttribute("aria-label", "已置顶");
      const path = document.createElementNS(svg, "path");
      path.setAttribute("d", "M9 4h6l-1 6 4 4H6l4-4-1-6zM12 14v6");
      pin.append(path);
      title.append(pin);
    }
    title.append(titleText);
    const meta = document.createElement("span");
    meta.className = "session-meta";
    const engine = document.createElement("span");
    engine.textContent = session.engine;
    meta.append(engine);
    if (session.model) {
      const name = document.createElement("span");
      name.textContent = session.model;
      meta.append(name);
    }
    const state = document.createElement("span");
    state.className = "session-state";
    state.dataset.state = model.online ? session.state : "unknown";
    state.textContent = model.online ? (sessionStateLabels[session.state] || "未知状态") : "待同步";
    const arrow = document.createElement("span");
    arrow.className = "arrow";
    arrow.setAttribute("aria-hidden", "true");
    info.append(title, meta);
    button.append(info, state, arrow);
    button.addEventListener("click", () => openChat(session));
    return button;
  });
  if (!items.length) {
    const empty = document.createElement("div");
    empty.className = "empty-state";
    const mark = document.createElement("span");
    mark.className = "empty-mark";
    mark.setAttribute("aria-hidden", "true");
    const title = document.createElement("strong");
    title.textContent = model.archived ? "没有已归档会话" : "从一段新会话开始";
    const description = document.createElement("p");
    description.textContent = model.archived ? "归档的会话会显示在这里" : "创建会话后，就能在手机上查看和继续桌面上的工作";
    empty.append(mark, title, description);
    items.push(empty);
  }
  $("sessions").replaceChildren(...items);
  $("more-sessions").hidden = !model.nextSession;
}

function messageContent(text) {
  const parts = [];
  let lines = [], fence = null, language = "";
  const flush = () => {
    if (fence) {
      const block = document.createElement("div");
      block.className = "code-block";
      const label = document.createElement("span");
      label.className = "code-language";
      label.textContent = language || "代码";
      const pre = document.createElement("pre");
      pre.tabIndex = 0;
      const code = document.createElement("code");
      code.textContent = lines.join("\n");
      pre.append(code);
      block.append(label, pre);
      parts.push(block);
    } else if (lines.some(line => line.trim())) {
      for (const paragraph of lines.join("\n").replace(/^\n+|\n+$/g, "").split(/\n[ \t]*\n+/)) {
        const content = document.createElement("p");
        content.className = "message-text";
        content.textContent = paragraph;
        parts.push(content);
      }
    }
    lines = [];
  };
  for (const line of text.split("\n")) {
    const marker = line.match(/^ {0,3}(`{3,}|~{3,})(.*)$/);
    if (!fence && marker) {
      flush();
      fence = marker[1];
      language = marker[2].trim();
    } else if (fence && marker && marker[1][0] === fence[0] && marker[1].length >= fence.length && !marker[2].trim()) {
      flush();
      fence = null;
    } else lines.push(line);
  }
  flush(); // An unfinished fence is common while an answer is streaming.
  return parts;
}

function errorContent(error) {
  // Older desktops send no failure details; keep their generic message.
  if (!error) {
    const text = document.createElement("p");
    text.className = "message-text";
    text.textContent = "本轮运行遇到错误，请在电脑查看详情。";
    return [text];
  }
  const parts = [];
  if (error.summary) {
    const summary = document.createElement("p");
    summary.className = "message-text error-summary";
    summary.textContent = error.summary;
    parts.push(summary);
  }
  if (error.guidance) {
    const guidance = document.createElement("p");
    guidance.className = "error-guidance";
    guidance.textContent = error.guidance;
    parts.push(guidance);
  }
  if (error.detail) {
    const details = document.createElement("details");
    details.className = "error-detail";
    const label = document.createElement("summary");
    label.textContent = "错误详情";
    const pre = document.createElement("pre");
    pre.tabIndex = 0;
    pre.textContent = error.detail;
    details.append(label, pre);
    if (error.detail_truncated) {
      const note = document.createElement("p");
      note.className = "muted message-note";
      note.textContent = "… 完整详情请在电脑查看";
      details.append(note);
    }
    parts.push(details);
  }
  return parts;
}

const messageVersions = new WeakMap();
function renderMessages(transcript, forceBottom = false) {
  const scroll = $("messages-scroll");
  const bottom = forceBottom || scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 70;
  const combined = new Map([...model.history, ...model.latest].map((item) => [item.id, item]));
  const container = $("messages");
  const existing = new Map([...container.children].map(node => [node.dataset.id, node]));
  for (const node of [...container.children]) {
    if (!combined.has(node.dataset.id)) node.remove();
  }
  let index = 0;
  for (const item of combined.values()) {
    const version = JSON.stringify([item.kind, item.text_preview, !!item.content_truncated, item.error]);
    let node = existing.get(item.id);
    if (!node || messageVersions.get(node) !== version) {
      const updated = messageCard(item);
      messageVersions.set(updated, version);
      if (node) node.replaceWith(updated);
      node = updated;
    }
    if (container.children[index] !== node) container.insertBefore(node, container.children[index] || null);
    index++;
  }
  if (!$("messages").children.length) {
    const empty = document.createElement("div");
    empty.className = "empty-state empty-conversation";
    const mark = document.createElement("span");
    mark.className = "empty-mark";
    mark.setAttribute("aria-hidden", "true");
    const title = document.createElement("strong");
    const description = document.createElement("p");
    if (transcript === "failed") {
      title.textContent = "无法载入会话记录";
      description.textContent = "请确认电脑仍在运行，然后重试";
    } else if (transcript === "ready") {
      title.textContent = "这段会话还没有消息";
      description.textContent = "发送一条消息，继续桌面上的工作";
    } else {
      title.textContent = "正在载入会话";
      description.textContent = "正在同步桌面上的消息记录";
    }
    empty.append(mark, title, description);
    $("messages").replaceChildren(empty);
  }
  if (bottom) scroll.scrollTop = scroll.scrollHeight;
}

function messageCard(item) {
  const article = document.createElement("article");
  article.className = "message";
  article.dataset.kind = item.kind;
  article.dataset.id = item.id;
  const role = document.createElement("h2");
  role.textContent = item.kind === "user" ? "你" : item.kind === "error" ? (item.error?.title || "运行错误") : "助手";
  if (item.kind === "error") {
    article.append(role, ...errorContent(item.error));
    return article;
  }
  article.append(role, ...messageContent(item.text_preview));
  if (item.content_truncated) {
    const note = document.createElement("p");
    note.className = "muted message-note";
    note.textContent = "… 请在电脑查看完整内容";
    article.append(note);
  }
  return article;
}

function renderApproval() {
  const panel = $("approval");
  const approval = model.approval;
  const key = approval ? `${model.session?.run_id || ""}/${approval.id}/${approval.submitted}/${approval.supported}` : "";
  if (panel.dataset.key === key) {
    panel.hidden = !approval;
    syncApprovalControls();
    return;
  }
  panel.dataset.key = key;
  panel.replaceChildren();
  if (!approval) { panel.hidden = true; return; }
  panel.hidden = false;

  const title = document.createElement("h2");
  title.textContent = approval.kind === "question" ? "需要你回答" : "需要你审批";
  const summary = document.createElement("strong");
  summary.textContent = approval.title;
  panel.append(title, summary);
  if (approval.detail) {
    const detail = document.createElement("pre");
    detail.textContent = approval.detail;
    panel.append(detail);
  }
  if (approval.submitted) {
    const waiting = document.createElement("p");
    waiting.className = "muted";
    waiting.textContent = "已提交，正在等待电脑处理。";
    panel.append(waiting);
  } else if (!approval.supported) {
    const unsupported = document.createElement("p");
    unsupported.className = "muted";
    unsupported.textContent = "此问题格式暂不支持，请在电脑上完成。";
    panel.append(unsupported);
  } else if (approval.kind === "decision") {
    const actions = document.createElement("div");
    actions.className = "approval-actions";
    const deny = document.createElement("button");
    deny.type = "button";
    deny.textContent = "拒绝";
    deny.addEventListener("click", () => sendApproval({kind: "decision", allow: false}));
    actions.append(deny);
    if (approval.allow_once) {
      const allow = document.createElement("button");
      allow.type = "button";
      allow.className = "primary";
      allow.textContent = "允许一次";
      allow.addEventListener("click", () => sendApproval({kind: "decision", allow: true}));
      actions.append(allow);
    }
    panel.append(actions);
  } else {
    const form = document.createElement("form");
    form.className = "approval-form";
    for (const [index, question] of approval.questions.entries()) {
      const field = document.createElement("fieldset");
      const legend = document.createElement("legend");
      legend.textContent = question.header || question.question;
      field.append(legend);
      if (question.header && question.question !== question.header) {
        const prompt = document.createElement("p");
        prompt.textContent = question.question;
        field.append(prompt);
      }
      for (const option of question.options) {
        const label = document.createElement("label");
        label.className = "answer-option";
        const input = document.createElement("input");
        input.type = question.multiple ? "checkbox" : "radio";
        input.name = `answer-${index}`;
        input.value = option.label;
        input.dataset.questionId = question.id;
        label.append(input, document.createTextNode(option.label));
        if (option.description) {
          const description = document.createElement("small");
          description.textContent = option.description;
          label.append(description);
        }
        field.append(label);
      }
      if (question.custom) {
        const custom = document.createElement("input");
        custom.type = question.secret ? "password" : "text";
        custom.autocomplete = "off";
        custom.dataset.questionId = question.id;
        custom.dataset.customAnswer = "true";
        custom.placeholder = question.options.length ? "自定义答案（可选）" : "输入答案";
        custom.required = question.options.length === 0;
        if (!question.multiple && question.options.length) {
          for (const choice of field.querySelectorAll('input[type="radio"]')) {
            choice.addEventListener("change", () => { custom.value = ""; });
          }
          custom.addEventListener("input", () => {
            if (custom.value.trim()) for (const choice of field.querySelectorAll('input[type="radio"]')) choice.checked = false;
          });
        }
        field.append(custom);
      }
      form.append(field);
    }
    const actions = document.createElement("div");
    actions.className = "approval-actions";
    const skip = document.createElement("button");
    skip.type = "button";
    skip.textContent = "跳过";
    skip.addEventListener("click", () => sendApproval({kind: "decision", allow: false}));
    const answer = document.createElement("button");
    answer.type = "submit";
    answer.className = "primary";
    answer.textContent = "提交回答";
    actions.append(skip, answer);
    form.append(actions);
    form.addEventListener("submit", (event) => {
      event.preventDefault();
      const answers = Object.create(null);
      let valid = true;
      for (const question of approval.questions) {
        const values = [...form.querySelectorAll("input[data-question-id]")]
          .filter((input) => input.dataset.questionId === question.id)
          .filter((input) => input.dataset.customAnswer ? !!input.value.trim() : input.checked)
          .map((input) => input.dataset.customAnswer ? input.value.trim() : input.value);
        if (!values.length || (!question.multiple && values.length !== 1)
          || new Set(values).size !== values.length) valid = false;
        answers[question.id] = values;
      }
      if (!valid) { notice("请为每个问题提供有效答案。"); return; }
      void sendApproval({kind: "answer", answers}, true);
    });
    panel.append(form);
  }
  syncApprovalControls();
}

function sendApproval(body, sensitive = false) {
  const {id, run_id} = model.session || {};
  const approval = model.approval;
  if (!id || !run_id || !approval || model.pending) return;
  const path = `/sessions/${encodeURIComponent(id)}/runs/${encodeURIComponent(run_id)}/approvals/${encodeURIComponent(approval.id)}`;
  const request = requestInfo(path, body.kind === "answer" ? "answer" : "approval", body);
  request.approval = approval.id;
  request.run = run_id;
  if (sensitive) request.sensitive = true;
  void startRequest(request);
}

function draftKey(id) { return `conduit-draft-${id}`; }

function openChat(session) {
  if (model.session?.id === session.id) { closeSessionBrowser(); return; }
  model.generation++;
  model.session = session;
  model.resumeChat = false;
  stored(`conduit-last-session-${session.workspace_id || model.workspace?.id}`, session.id);
  model.sessionFresh = false;
  model.models = null;
  model.permissions = null;
  model.approval = null;
  model.chatReady = false;
  model.history = [];
  model.latest = [];
  model.liveUpdates.clear();
  model.earlierCursor = null;
  model.eventSource?.close();
  model.eventSource = null;
  events();
  $("draft").value = stored(draftKey(session.id)) || "";
  $("title").textContent = session.title;
  renderSessionStatus();
  renderApproval();
  closeSessionBrowser();
  resizeDraft();
  renderMessages("loading", true);
  refreshSoon();
}

function exitChat() {
  model.generation++;
  model.session = null;
  model.resumeChat = false;
  model.sessionFresh = false;
  model.models = null;
  model.permissions = null;
  model.approval = null;
  model.sessions = [];
  model.sessionPages = 1;
  model.nextSession = null;
  $("sessions").dataset.key = "";
  $("sessions").replaceChildren();
  show();
  refreshSoon();
}

function resizeDraft() {
  const draft = $("draft");
  draft.style.height = "auto";
  draft.style.height = `${Math.max(44, Math.min(144, draft.scrollHeight))}px`;
}

function remember(pending) {
  if (!pending && model.pending?.sensitive) model.pending.body = undefined;
  model.pending = pending;
  const persisted = pending?.sensitive ? {...pending, body: undefined, canRetry: false} : pending;
  stored("conduit-pending", persisted ? JSON.stringify(persisted) : null);
  controls();
}

function requestInfo(path, kind, body, version, method = "POST") {
  return {
    id: requestId(), epoch: model.system.host_epoch, device: model.auth.device_id,
    expires: Math.floor(Date.now() / 1000) + model.system.server_time - model.system.local_time + 540,
    path, kind, body: body === undefined ? undefined : JSON.stringify(body), version, method,
    session: model.session?.id,
  };
}

function requestId() {
  if (globalThis.crypto?.randomUUID) return globalThis.crypto.randomUUID();
  const bytes = new Uint8Array(16);
  try {
    globalThis.crypto?.getRandomValues(bytes);
    if (bytes.some(Boolean)) return [...bytes].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  } catch { /* Request keys are identifiers, not authentication secrets. */ }
  return `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}-${Math.random().toString(36).slice(2)}`;
}

function submit(request) {
  const headers = {
    "X-CSRF-Token": model.auth.csrf_token, "X-Conduit-Epoch": request.epoch,
    "Idempotency-Key": request.id, "X-Conduit-Request-Expires": String(request.expires),
  };
  if (request.version) headers["If-Match"] = request.version;
  if (request.body !== undefined) headers["Content-Type"] = "application/json";
  return api(request.path, { method: request.method, headers, body: request.body });
}

async function startRequest(request) {
  const allowed = ["settings", "defaults", "provider-create", "provider-save", "provider-delete"].includes(request.kind)
    ? model.system?.device_permissions?.configure === true
    : model.system?.writable === true;
  if (model.pending || !model.online || !model.ready || !allowed) return;
  notice();
  remember(request);
  await checkPending(true);
}

async function checkPending(first = false) {
  const request = model.pending;
  if (!request || model.checking || !model.auth || !model.ready) return;
  model.checking = true;
  try {
    if (request.epoch !== model.system.host_epoch || request.device !== model.auth.device_id) {
      remember(null);
      notice("连接身份已更新。请检查历史确认上一条请求的结果，草稿已保留。");
      return;
    }
    if (first && request.canRetry !== false) await submit(request);
    let operation;
    try {
      operation = await api(`/operations/${request.id}`);
    } catch (error) {
      if (error.status !== 404) throw error;
      if (request.canRetry === false) {
        remember(null);
        notice("回答结果尚未确认。请刷新请求状态后再决定是否重新回答。");
        return;
      }
      await submit(request);
      operation = await api(`/operations/${request.id}`);
    }
    if (operation.state === "failed") {
      if (request.kind === "permission") model.permissionsStale = true;
      if (request.kind === "defaults" && [409, 412].includes(operation.error?.http_status)) {
        model.defaultModels = null;
        $("default-model-hint").textContent = "默认配置已变化。关闭并重新打开设置后再保存。";
        syncSettingsControls();
      }
      remember(null);
      notice(operation.error.message);
    } else if (operation.state === "succeeded") {
      if (request.kind === "send" && operation.result.saved) {
        const sent = JSON.parse(request.body).text;
        if (stored(draftKey(request.session)) === sent) stored(draftKey(request.session), null);
        if (model.session?.id === request.session && $("draft").value === sent) { $("draft").value = ""; resizeDraft(); }
        notice("已发送", 3000);
      } else if (request.kind === "create") {
        const workspace = JSON.parse(request.body).workspace_id;
        const generation = model.generation;
        const created = await api(`/sessions/${operation.result.session_id}`);
        if (model.workspace?.id === workspace && generation === model.generation && model.session?.id === request.session) openChat(created);
        notice("已新建会话", 3000);
      } else if (request.kind === "answer") {
        if (model.session?.id === request.session && model.session?.run_id === request.run
          && model.approval?.id === request.approval) {
          model.approval.submitted = true;
          renderApproval();
        }
        notice("已提交回答", 3000);
      } else if (request.kind === "approval") {
        if (model.session?.id === request.session && model.session?.run_id === request.run
          && model.approval?.id === request.approval) {
          model.approval.submitted = true;
          renderApproval();
        }
        notice("已提交审批", 3000);
      }
      else if (request.kind === "model") {
        if (operation.result?.saved !== true) throw new Error("保存结果尚未确认");
        if (model.session?.id === request.session) $("model-dialog").close();
        notice("模型与推理设置已保存，对下一条消息生效", 3000);
      }
      else if (request.kind === "permission") {
        if (operation.result?.saved !== true || operation.result.session_id !== request.session
          || operation.host_epoch !== request.epoch || operation.id !== request.id) throw new Error("保存结果尚未确认");
        if (model.session?.id === request.session) $("permission-dialog").close();
        model.permissionsStale = true;
        notice("执行权限已保存，对下一条消息生效", 3000);
      }
      else if (request.kind === "settings") {
        if (operation.result?.saved !== true || operation.result?.settings !== true
          || operation.host_epoch !== request.epoch || operation.id !== request.id) {
          throw new Error("设置保存结果尚未确认");
        }
        $("settings-dialog").close();
        model.settings = null;
        notice("应用设置已保存", 3000);
      }
      else if (request.kind === "defaults") {
        const engine = request.path.split("/").at(-1);
        if (operation.result?.saved !== true || operation.result?.defaults !== true
          || operation.result?.engine !== engine || operation.host_epoch !== request.epoch
          || operation.id !== request.id) throw new Error("新会话默认保存结果尚未确认");
        if (model.defaultModels?.engine === engine) {
          try {
            await loadDefaultModels(engine, model.generation);
          } catch (error) {
            model.defaultModels = null;
            $("default-model-hint").textContent = error.message;
          }
        }
        notice("新会话默认模型已保存", 3000);
      }
      else if (["provider-create", "provider-save", "provider-delete"].includes(request.kind)) {
        if (operation.result?.saved !== true || operation.host_epoch !== request.epoch || operation.id !== request.id) throw new Error("模型服务保存结果尚未确认");
        $("provider-key").value = "";
        model.providerDraft = null;
        try {
          await loadProviders(model.generation);
          if (model.defaultModels?.engine) await loadDefaultModels(model.defaultModels.engine, model.generation);
        } catch (error) {
          $("provider-hint").textContent = error.message;
        }
        notice(request.kind === "provider-delete" ? "模型服务已删除" : "模型服务已保存", 3000);
      }
      else notice("已保存", 3000);
      remember(null);
    }
  } catch (error) {
    if ([400, 403, 409, 410, 412, 413, 422, 428].includes(error.status)) {
      if (request.kind === "permission") model.permissionsStale = true;
      if (request.kind === "defaults" && [409, 412].includes(error.status)) {
        model.defaultModels = null;
        $("default-model-hint").textContent = "默认配置已变化。关闭并重新打开设置后再保存。";
        syncSettingsControls();
      }
      remember(null);
      notice(error.message);
    } else {
      if (error.status !== 429 && error.status !== 503) connectivity(error);
      notice("正在核对请求结果。连接恢复后会继续查询，草稿已保留。");
    }
  } finally {
    model.checking = false;
    if (!model.pending) refreshSoon();
  }
}

$("pair-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  if (!pairSecret) return;
  try {
    model.auth = await api("/auth/pair", {method: "POST", headers: {"Content-Type": "application/json"},
      body: JSON.stringify({secret: pairSecret, device_name: $("device").value})});
    pairSecret = null;
    model.ready = false;
    model.session = null;
    model.resumeChat = true;
    model.sessions = [];
    model.sessionPages = 1;
    model.nextSession = null;
    notice();
    show();
    refreshSoon();
  } catch (error) { notice(error.message); }
});

$("logout").addEventListener("click", async () => {
  if (model.pending && !window.confirm("有尚未确认的请求，确定要断开配对吗？")) return;
  try {
    await api("/auth/logout", {method: "POST", headers: {"X-CSRF-Token": model.auth.csrf_token}});
    connectivity(new HttpError(401, ""));
    notice("配对已断开。");
  } catch (error) { notice(error.message); }
});

function archivedTab(archived) {
  model.generation++;
  model.archived = archived;
  model.sessions = [];
  model.sessionPages = 1;
  model.nextSession = null;
  $("active-tab").setAttribute("aria-pressed", String(!archived));
  $("archived-tab").setAttribute("aria-pressed", String(archived));
  renderSessions();
  refreshSoon();
}
$("notice").addEventListener("click", () => notice());
$("active-tab").addEventListener("click", () => archivedTab(false));
$("archived-tab").addEventListener("click", () => archivedTab(true));
$("back").addEventListener("click", openSessionBrowser);
$("session-dialog").addEventListener("close", () => { if (!$("session-dialog").open) closeSessionBrowser(); });
$("more-sessions").addEventListener("click", async () => {
  if (!model.nextSession || model.updating) return;
  model.sessionPages++;
  await refresh();
});
$("older").addEventListener("click", async () => {
  if (!model.earlierCursor || model.updating || model.loadingOlder) return;
  model.loadingOlder = true;
  controls();
  const generation = model.generation;
  try {
    const page = await api(`/sessions/${model.session.id}/messages?cursor=${model.earlierCursor}`);
    if (generation !== model.generation) return;
    const scroll = $("messages-scroll");
    const height = scroll.scrollHeight;
    const position = scroll.scrollTop;
    model.history.unshift(...page.items);
    model.earlierCursor = page.next_cursor;
    renderMessages(page.transcript_state);
    scroll.scrollTop = position + scroll.scrollHeight - height;
  } catch (error) { notice(error.message); }
  finally {
    model.loadingOlder = false;
    controls();
    if (model.again) { model.again = false; refreshSoon(); }
  }
});
$("draft").addEventListener("input", () => {
  if (model.session) stored(draftKey(model.session.id), $("draft").value);
  resizeDraft();
  controls();
});
$("draft").addEventListener("keydown", (event) => {
  // Enter keeps inserting newlines (phone keyboards); Ctrl/⌘+Enter sends from a desktop browser.
  if (event.key !== "Enter" || !(event.ctrlKey || event.metaKey) || event.isComposing) return;
  event.preventDefault();
  if (!$("send").disabled) $("composer").requestSubmit();
});
$("composer").addEventListener("submit", (event) => {
  event.preventDefault();
  if ($("send").disabled) return;
  void startRequest(requestInfo(`/sessions/${model.session.id}/runs`, "send", {text: $("draft").value}, model.session.version));
});
$("stop").addEventListener("click", async () => {
  const {id, run_id} = model.session;
  if (!run_id || $("stop").disabled) return;
  $("stop").disabled = true;
  try {
    const request = requestInfo(`/sessions/${id}/runs/${encodeURIComponent(run_id)}/cancel`, "stop");
    await submit(request);
    for (let attempt = 0; attempt < 20; attempt++) {
      const operation = await api(`/operations/${request.id}`);
      if (operation.state === "failed") throw new Error(operation.error.message);
      if (operation.state === "succeeded") { notice("已请求停止本轮"); return; }
      await new Promise((resolve) => setTimeout(resolve, 150));
    }
    notice("已提交停止请求，请查看本轮状态。");
  } catch (error) { notice(error.message); }
  finally { controls(); refreshSoon(); }
});
$("new-session").addEventListener("click", () => {
  if ($("new-session").disabled) return;
  const options = model.system.engines.map(({id, name}) => new Option(name, id));
  $("engine").replaceChildren(...options);
  $("create-dialog").showModal();
});
$("create-form").addEventListener("submit", (event) => {
  event.preventDefault();
  if ($("create-save").disabled) return;
  $("create-dialog").close();
  void startRequest(requestInfo("/sessions", "create", {workspace_id: model.workspace.id, engine: $("engine").value}));
});
$("manage").addEventListener("click", async () => {
  if ($("manage").disabled) return;
  try {
    const id = model.session.id;
    const metadata = await api(`/sessions/${id}/metadata`);
    if (model.session?.id !== id) return;
    model.metadata = metadata;
    $("session-title").value = metadata.title;
    $("pinned").checked = metadata.pinned;
    $("archived").checked = metadata.archived;
    $("manage-dialog").showModal();
  } catch (error) { notice(error.message); }
});
$("manage-form").addEventListener("submit", (event) => {
  event.preventDefault();
  if ($("manage-save").disabled) return;
  const original = model.metadata;
  const patch = {};
  if ($("session-title").value.trim() !== original.title) patch.title = $("session-title").value.trim();
  if ($("pinned").checked !== original.pinned) patch.pinned = $("pinned").checked;
  if ($("archived").checked !== original.archived) patch.archived = $("archived").checked;
  $("manage-dialog").close();
  if (Object.keys(patch).length) void startRequest(requestInfo(`/sessions/${original.session_id}/metadata`, "metadata", patch, original.version, "PATCH"));
});

const reasoningLabels = {default:"跟随默认", none:"不推理", minimal:"最低", low:"低", medium:"中", high:"高", xhigh:"很高", max:"最高", ultra:"Ultra"};

function modelReasoning() {
  const catalog = model.models;
  if (catalog?.reasoning_effort === undefined) return null; // Older hosts keep model-only editing.
  const channel = catalog.channels[Number($("model-channel").value)];
  const selected = $("model-name").value;
  const capabilities = (selected ? channel?.models.find(item => item.id === selected) : channel)?.reasoning;
  if (!capabilities || !Array.isArray(capabilities.levels)
      || capabilities.levels.length > 8
      || capabilities.levels.some(level => level === "default" || !Object.hasOwn(reasoningLabels, level))
      || new Set(capabilities.levels).size !== capabilities.levels.length) return null;
  return ["default", ...capabilities.levels];
}

function renderReasoning(preferred = $("model-reasoning").value) {
  const choices = modelReasoning();
  const supported = model.models?.reasoning_effort !== undefined;
  $("model-reasoning").hidden = $("model-reasoning-label").hidden = !supported;
  $("model-reasoning-hint").hidden = !supported;
  $("model-reasoning").replaceChildren(...(choices || []).map(level => new Option(reasoningLabels[level], level)));
  $("model-reasoning").value = choices?.includes(preferred) ? preferred : "default";
  $("model-reasoning-hint").textContent = !choices ? "推理档位信息不完整，请重新打开模型面板。"
    : choices.length === 1 ? "此模型没有已确认可调整的推理档位，保持跟随默认。"
    : "保存后对下一条消息生效，不修改正在运行的任务。";
  controls();
}

function renderModelOptions(preferred) {
  const catalog = model.models;
  if (!catalog) return;
  const channel = catalog.channels[Number($("model-channel").value)];
  const options = [new Option("默认模型", ""), ...(channel?.models || []).map(item => new Option(item.name, item.id))];
  $("model-name").replaceChildren(...options);
  $("model-name").value = JSON.stringify(channel?.id) === JSON.stringify(catalog.channel) ? (catalog.model || "") : "";
  $("model-hint").textContent = catalog.can_change ? "" : "当前会话正在运行或保存，请结束后再切换。";
  renderReasoning(typeof preferred === "string" ? preferred : $("model-reasoning").value);
}
$("choose-model").addEventListener("click", async () => {
  if ($("choose-model").disabled) return;
  const id = model.session.id;
  const generation = model.generation;
  try {
    const catalog = await api(`/sessions/${id}/models`);
    if (model.session?.id !== id || generation !== model.generation) return;
    model.models = catalog;
    $("model-channel").replaceChildren(...catalog.channels.map((item, index) => new Option(item.name, String(index))));
    $("model-channel").value = String(Math.max(0, catalog.channels.findIndex(item => JSON.stringify(item.id) === JSON.stringify(catalog.channel))));
    renderModelOptions(catalog.reasoning_effort || "default");
    $("model-dialog").showModal();
  } catch (error) { notice(error.message); }
});
$("model-channel").addEventListener("change", renderModelOptions);
$("model-name").addEventListener("change", () => renderReasoning());
$("model-reasoning").addEventListener("change", controls);
$("model-form").addEventListener("submit", (event) => {
  event.preventDefault();
  if ($("model-save").disabled) return;
  const catalog = model.models;
  const channel = catalog.channels[Number($("model-channel").value)];
  if (!channel || catalog.session_id !== model.session?.id) return;
  const body = {
    channel: channel.id, model: $("model-name").value || null,
  };
  if (catalog.reasoning_effort !== undefined) {
    if (!modelReasoning()?.includes($("model-reasoning").value)) return;
    body.reasoning_effort = $("model-reasoning").value;
  }
  void startRequest(requestInfo(`/sessions/${catalog.session_id}/models`, "model", body, catalog.version, "PATCH"));
});
const permissionLabels = {read_only:"只读", workspace_write:"工作区写入", full_access:"完全访问"};

function validPermissions(state, id) {
  const choices = state?.confined ? [state.permission === "read_only" ? "read_only" : "workspace_write"] : Object.keys(permissionLabels);
  return state?.session_id === id && typeof state.version === "string" && state.version.length >= 3
    && state.version.length <= 128 && !/[\x00-\x1f\x7f]/.test(state.version)
    && ["claude","codex","opencode","qoder","gemini"].includes(state.engine)
    && typeof state.can_change === "boolean" && typeof state.confined === "boolean"
    && (!state.confined || !state.can_change) && Array.isArray(state.choices)
    && state.choices.length === choices.length && choices.every(level => state.choices.includes(level))
    && state.choices.includes(state.permission)
    && choices.every(level => typeof state.descriptions?.[level] === "string" && state.descriptions[level].length <= 2048);
}

function renderPermission() {
  const state = model.permissions;
  $("permission-description").textContent = state?.descriptions?.[$("permission-level").value] || "";
  $("permission-hint").textContent = model.permissionsStale ? "设置已变化或保存未完成，请重新打开执行权限后再保存。"
    : state?.confined ? "设计会话的权限只能在主机上修改。"
    : !state?.can_change ? "会话正在运行、排队或保存，请结束后再修改。" : "保存成功后对下一条消息生效。";
  controls();
}

$("choose-permission").addEventListener("click", async () => {
  controls();
  if ($("choose-permission").disabled) return;
  const id = model.session.id, generation = model.generation, epoch = model.system.host_epoch;
  const sequence = ++model.permissionSequence;
  try {
    const state = await api(`/sessions/${id}/permission`);
    if (model.session?.id !== id || generation !== model.generation || epoch !== model.system?.host_epoch
      || sequence !== model.permissionSequence) return;
    if (!validPermissions(state, id) || state.engine !== model.session.engine) throw new Error("执行权限信息不完整，请刷新后重试。");
    model.permissions = {...state, epoch};
    model.permissionsStale = false;
    $("permission-level").replaceChildren(...state.choices.map(level => new Option(permissionLabels[level], level)));
    $("permission-level").value = state.permission;
    renderPermission();
    $("manage-dialog").close();
    $("permission-dialog").showModal();
  } catch (error) { notice([404,405].includes(error.status) ? "此电脑尚不支持远程执行权限设置。" : error.message); }
});
$("permission-level").addEventListener("change", renderPermission);
$("permission-form").addEventListener("submit", (event) => {
  event.preventDefault();
  controls();
  if ($("permission-save").disabled) return;
  const state = model.permissions;
  void startRequest(requestInfo(`/sessions/${state.session_id}/permission`, "permission",
    {permission:$("permission-level").value}, state.version, "PATCH"));
});

function settingsDraft() {
  return {
    language: $("app-language").value,
    auto_rename: $("app-auto-rename").checked,
    default_session_permission: $("app-default-permission").value,
  };
}

function syncSettingsControls() {
  const disabled = !model.settings || !model.online || !model.ready
    || model.system?.device_permissions?.configure !== true || !!model.pending;
  const draft = settingsDraft();
  const original = model.settings;
  $("settings-save").disabled = disabled || !["read_only", "workspace_write", "full_access"].includes(draft.default_session_permission)
    || (draft.language === original?.language && draft.auto_rename === original?.auto_rename
      && draft.default_session_permission === original?.default_session_permission);
  for (const id of ["app-language", "app-auto-rename", "app-default-permission"]) $(id).disabled = disabled;
  const defaultsDisabled = !model.defaultModels || !model.online || !model.ready
    || model.system?.device_permissions?.configure !== true || !!model.pending;
  for (const id of ["app-default-engine", "app-default-channel", "app-default-model"])
    $(id).disabled = defaultsDisabled;
  $("default-model-save").disabled = defaultsDisabled || !sessionDefaultsChanged();
}

function providerDraftValues() {
  return {
    name: $("provider-name").value.trim(),
    base_url: $("provider-url").value.trim(),
    models: $("provider-models").value.split(/\r?\n/).map(value => value.trim()).filter(Boolean),
  };
}

function providerCredential() {
  const action = $("provider-credential-mode").value;
  if (action === "set") return {action, value: $("provider-key").value};
  if (action === "use_env") return {action, name: $("provider-env").value.trim()};
  return {action};
}

function selectedProvider() {
  const id = $("provider-select").value;
  return model.providers.find(provider => provider.id === id) || null;
}

function providerEngineOptions() {
  return (model.system?.engines || []).filter(engine => engine.model_services === true);
}

function syncProviderControls() {
  const draft = model.providerDraft;
  const configure = model.online && model.ready && model.system?.device_permissions?.configure === true && !model.pending;
  const readOnly = !!draft?.provider?.read_only;
  const creating = !!draft?.creating;
  const fields = ["provider-name", "provider-url", "provider-models", "provider-credential-mode", "provider-key", "provider-env"];
  for (const id of fields) $(id).disabled = !configure || (!creating && readOnly) || !!model.pending;
  $("provider-engine").disabled = !configure || !creating || !!model.pending;
  $("provider-select").disabled = !configure || !!model.pending;
  $("provider-new").disabled = !configure || !!model.pending;
  $("provider-refresh").disabled = !configure || !!model.pending;
  $("provider-delete").disabled = !configure || creating || readOnly || !!model.pending;
  const values = providerDraftValues();
  const mode = $("provider-credential-mode").value;
  $("provider-key").hidden = mode !== "set";
  $("provider-env").hidden = mode !== "use_env";
  const changed = creating || !draft?.provider || values.name !== draft.provider.name
    || values.base_url !== draft.provider.base_url
    || JSON.stringify(values.models) !== JSON.stringify(draft.provider.models)
    || mode !== "keep";
  $("provider-save").disabled = !configure || readOnly || !draft || !values.name || !values.base_url
    || values.models.length === 0 || (creating && mode === "keep")
    || (mode === "set" && !$("provider-key").value.trim())
    || (mode === "use_env" && !$("provider-env").value.trim()) || !changed;
  const credential = draft?.provider?.credential;
  $("provider-hint").textContent = readOnly
    ? (draft.provider.read_only_reason || "此服务由原来源管理，只能查看。")
    : credential?.configured
      ? (credential.mode === "environment" ? "凭据已配置（环境变量 " + credential.environment_name + "），不会显示原值。" : "凭据已配置，不会显示原值。")
      : "API Key 只会发送到被控电脑，并不会保存到浏览器。";
}

function renderProviders() {
  const list = model.providers;
  const select = $("provider-select");
  const previous = select.value;
  select.replaceChildren(...list.map(provider => new Option(provider.name + " · " + provider.engine, provider.id)));
  const selected = list.some(provider => provider.id === previous) ? previous : list[0]?.id || "";
  select.value = selected;
  if (selected) {
    const provider = list.find(item => item.id === selected);
    model.providerDraft = {provider, creating: false};
    $("provider-engine").value = provider.engine;
    $("provider-name").value = provider.name;
    $("provider-url").value = provider.base_url;
    $("provider-models").value = provider.models.join("\n");
    $("provider-credential-mode").value = "keep";
    $("provider-key").value = "";
    $("provider-env").value = provider.credential.environment_name || "";
  } else {
    providerNewDraft();
  }
  syncProviderControls();
}

function providerNewDraft() {
  const engine = providerEngineOptions()[0]?.id || "";
  model.providerDraft = {creating: true, provider: null};
  $("provider-engine").value = engine;
  $("provider-name").value = "";
  $("provider-url").value = "";
  $("provider-models").value = "";
  $("provider-credential-mode").value = "set";
  $("provider-key").value = "";
  $("provider-env").value = "";
  syncProviderControls();
}

async function loadProviders(generation) {
  const sequence = ++model.providerSequence;
  const items = [];
  let cursor;
  do {
    const path = "/providers?limit=100" + (cursor ? "&cursor=" + encodeURIComponent(cursor) : "");
    const page = await api(path);
    if (generation !== model.generation || sequence !== model.providerSequence) return;
    if (!Array.isArray(page?.items) || page.items.length > 100) throw new Error("桌面返回的模型服务目录不完整，请刷新后重试。");
    items.push(...page.items);
    cursor = page.next_cursor;
  } while (cursor);
  if (items.length > 256 || items.some(item => !item || typeof item.id !== "string" || typeof item.version !== "string"
    || typeof item.engine !== "string" || typeof item.name !== "string" || typeof item.base_url !== "string"
    || !Array.isArray(item.models) || !item.credential || typeof item.credential.mode !== "string")) {
    throw new Error("桌面返回的模型服务目录不完整，请刷新后重试。");
  }
  model.providers = items;
  renderProviders();
}

function selectedDefaultModel() {
  const catalog = model.defaultModels;
  if (!catalog) return null;
  const channel = catalog.channels[Number($("app-default-channel").value)];
  if (!channel) return null;
  return {channel:channel.id, model:$("app-default-model").value || null};
}

function sessionDefaultsChanged() {
  const catalog = model.defaultModels;
  const selected = selectedDefaultModel();
  return !!catalog && !!selected
    && (JSON.stringify(selected.channel) !== JSON.stringify(catalog.channel)
      || selected.model !== catalog.model);
}

function renderDefaultModelModels(preferred) {
  const catalog = model.defaultModels;
  const channel = catalog?.channels[Number($("app-default-channel").value)];
  if (!channel) {
    $("app-default-model").replaceChildren();
    syncSettingsControls();
    return;
  }
  const options = [new Option("使用服务默认模型", ""),
    ...channel.models.map(item => new Option(item.name + (item.name === item.id ? "" : " · " + item.id), item.id))];
  $("app-default-model").replaceChildren(...options);
  const sameChannel = JSON.stringify(channel.id) === JSON.stringify(catalog.channel);
  const selected = preferred === undefined ? (sameChannel ? catalog.model || "" : "") : preferred;
  $("app-default-model").value = options.some(option => option.value === selected) ? selected : "";
  syncSettingsControls();
}

function renderDefaultModelControls() {
  const catalog = model.defaultModels;
  if (!catalog) return;
  const channelIndex = catalog.channels.findIndex(item => JSON.stringify(item.id) === JSON.stringify(catalog.channel));
  if (channelIndex < 0) throw new Error("默认服务不在桌面返回的目录中。");
  $("app-default-channel").replaceChildren(...catalog.channels.map((item, index) => new Option(item.name, String(index))));
  $("app-default-channel").value = String(channelIndex);
  renderDefaultModelModels(catalog.model || "");
  $("default-model-hint").textContent = "只影响之后创建的新会话；凭据留在被控电脑。";
}

function validDefaultChannel(channel) {
  return !!channel && typeof channel === "object" && !Array.isArray(channel)
    && ((channel.kind === "cli" && Object.keys(channel).length === 1)
      || (channel.kind === "provider" && typeof channel.provider_id === "string"
        && channel.provider_id.length > 0 && channel.provider_id.length <= 512
        && Object.keys(channel).length === 2));
}

async function loadDefaultModels(engine, generation) {
  const sequence = ++model.defaultSequence;
  model.defaultModels = null;
  $("default-model-hint").textContent = "正在读取已配置服务和模型…";
  syncSettingsControls();
  const catalog = await api("/settings/defaults/" + encodeURIComponent(engine));
  if (generation !== model.generation || sequence !== model.defaultSequence
    || !model.ready || model.system?.device_permissions?.configure !== true) return;
  const choices = Array.isArray(catalog?.channels) ? catalog.channels : [];
  const totalModels = choices.reduce((sum, item) => sum + (Array.isArray(item?.models) ? item.models.length : 0), 0);
  if (!catalog || catalog.engine !== engine || typeof catalog.version !== "string"
    || !catalog.version || catalog.version.length > 128
    || (catalog.model !== null && (typeof catalog.model !== "string" || !catalog.model || catalog.model.length > 512))
    || choices.length < 1 || choices.length > 128 || totalModels > 4096
    || !validDefaultChannel(catalog.channel)
    || !choices.some(item => JSON.stringify(item?.id) === JSON.stringify(catalog.channel))
    || choices.some(item => !item || !validDefaultChannel(item.id)
      || typeof item.name !== "string" || !item.name || item.name.length > 1024
      || !Array.isArray(item.models) || item.models.length > 4096
      || item.models.some(entry => typeof entry?.id !== "string" || !entry.id || entry.id.length > 512
        || typeof entry.name !== "string" || !entry.name || entry.name.length > 1024))
    || choices.some((item, index) => choices.slice(0, index)
      .some(previous => JSON.stringify(previous.id) === JSON.stringify(item.id)))) {
    throw new Error("桌面返回的新会话模型目录不完整，请刷新后重试。");
  }
  const current = choices.find(item => JSON.stringify(item.id) === JSON.stringify(catalog.channel));
  if (catalog.model && !current.models.some(entry => entry.id === catalog.model)) {
    throw new Error("当前默认模型不在桌面返回的模型目录中，请先在电脑确认模型配置。");
  }
  model.defaultModels = catalog;
  renderDefaultModelControls();
}

$("open-settings").addEventListener("click", async () => {
  controls();
  if ($("open-settings").disabled) return;
  const generation = model.generation, epoch = model.system?.host_epoch;
  try {
    const state = await api("/settings");
    if (generation !== model.generation || epoch !== model.system?.host_epoch
      || !model.ready || model.system?.device_permissions?.configure !== true) return;
    if (typeof state.version !== "string" || typeof state.language !== "string"
      || typeof state.auto_rename !== "boolean"
      || !["read_only", "workspace_write", "full_access"].includes(state.default_session_permission)
      || !Array.isArray(state.languages) || !state.languages.some(item => item?.id === state.language)) {
      throw new Error("桌面返回的设置不完整，请刷新后重试。");
    }
    model.settings = {language:state.language, auto_rename:state.auto_rename, default_session_permission:state.default_session_permission};
    model.settingsVersion = state.version;
    $("app-language").replaceChildren(...state.languages.map(item => new Option(item.name, item.id)));
    $("app-language").value = state.language;
    $("app-auto-rename").checked = state.auto_rename;
    $("app-default-permission").value = state.default_session_permission;
    $("settings-hint").textContent = "语言与会话偏好会同步到被控电脑。";
    const engines = model.system?.engines || [];
    $("app-default-engine").replaceChildren(...engines.map(engine => new Option(engine.name, engine.id)));
    $("default-model-settings").hidden = engines.length === 0;
    const serviceEngines = providerEngineOptions();
    $("provider-engine").replaceChildren(...serviceEngines.map(engine => new Option(engine.name, engine.id)));
    $("provider-settings").hidden = serviceEngines.length === 0;
    model.defaultModels = null;
    if (engines.length) {
      $("app-default-engine").value = engines[0].id;
      try {
        await loadDefaultModels(engines[0].id, generation);
      } catch (error) {
        model.defaultModels = null;
        $("default-model-settings").hidden = [404, 405].includes(error.status);
        $("default-model-hint").textContent = [404, 405].includes(error.status)
          ? "此电脑暂不支持远程修改新会话默认模型。" : error.message;
      }
    }
    model.providers = [];
    model.providerDraft = null;
    if (serviceEngines.length) {
      try {
        await loadProviders(generation);
      } catch (error) {
        $("provider-hint").textContent = error.message;
      }
    }
    syncSettingsControls();
    $("settings-dialog").showModal();
  } catch (error) { notice([404, 405].includes(error.status) ? "此电脑尚不支持远程应用设置。" : error.message); }
});
for (const id of ["app-language", "app-auto-rename", "app-default-permission"]) {
  $(id).addEventListener("change", syncSettingsControls);
}
$("app-default-engine").addEventListener("change", () => {
  const generation = model.generation;
  void loadDefaultModels($("app-default-engine").value, generation).catch(error => {
    if (![404, 405].includes(error.status)) $("default-model-hint").textContent = error.message;
    model.defaultModels = null;
    syncSettingsControls();
  });
});
$("app-default-channel").addEventListener("change", () => renderDefaultModelModels(""));
$("app-default-model").addEventListener("change", syncSettingsControls);
$("default-model-save").addEventListener("click", () => {
  syncSettingsControls();
  const catalog = model.defaultModels, selection = selectedDefaultModel();
  if (!catalog || !selection || $("default-model-save").disabled) return;
  void startRequest(requestInfo(
    "/settings/defaults/" + encodeURIComponent(catalog.engine),
    "defaults", selection, catalog.version, "PATCH"));
});
$("provider-select").addEventListener("change", () => renderProviders());
$("provider-new").addEventListener("click", providerNewDraft);
$("provider-refresh").addEventListener("click", () => {
  void loadProviders(model.generation).catch(error => { $("provider-hint").textContent = error.message; });
});
for (const id of ["provider-engine", "provider-name", "provider-url", "provider-models", "provider-credential-mode", "provider-key", "provider-env"]) {
  $(id).addEventListener("input", syncProviderControls);
  $(id).addEventListener("change", syncProviderControls);
}
$("provider-save").addEventListener("click", () => {
  syncProviderControls();
  const draft = model.providerDraft;
  if (!draft || $("provider-save").disabled) return;
  const values = providerDraftValues();
  const credential = providerCredential();
  if (draft.creating) {
    const body = {engine:$("provider-engine").value, ...values, credential};
    const request = requestInfo("/providers", "provider-create", body, undefined, "POST");
    if (credential.action === "set") request.sensitive = true;
    void startRequest(request);
    return;
  }
  const before = draft.provider;
  const patch = {};
  if (values.name !== before.name) patch.name = values.name;
  if (values.base_url !== before.base_url) patch.base_url = values.base_url;
  if (JSON.stringify(values.models) !== JSON.stringify(before.models)) patch.models = values.models;
  if (credential.action !== "keep") patch.credential = credential;
  if (!Object.keys(patch).length) return;
  const request = requestInfo("/providers/" + encodeURIComponent(before.id), "provider-save", patch, before.version, "PATCH");
  if (credential.action === "set") request.sensitive = true;
  void startRequest(request);
});
$("provider-delete").addEventListener("click", () => {
  const provider = selectedProvider();
  if (!provider || $("provider-delete").disabled) return;
  if (!window.confirm("删除模型服务“" + provider.name + "”？")) return;
  const request = requestInfo("/providers/" + encodeURIComponent(provider.id), "provider-delete", undefined, provider.version, "DELETE");
  void startRequest(request);
});
$("settings-form").addEventListener("submit", (event) => {
  event.preventDefault();
  syncSettingsControls();
  if ($("settings-save").disabled || !model.settingsVersion) return;
  const draft = settingsDraft();
  void startRequest(requestInfo("/settings", "settings", draft, model.settingsVersion, "PATCH"));
});

for (const button of document.querySelectorAll("[data-close]")) {
  button.addEventListener("click", () => button.closest("dialog").close());
}

document.addEventListener("visibilitychange", () => {
  model.sessionFresh = false;
  renderSessionStatus();
  controls();
  refreshSoon();
});
window.addEventListener("pageshow", () => { model.sessionFresh = false; renderSessionStatus(); controls(); refreshSoon(); });
window.addEventListener("online", refreshSoon);
window.addEventListener("offline", () => online(false));
function resizeViewport() {
  const viewport = window.visualViewport;
  if (viewport && viewport.scale === 1) document.documentElement.style.setProperty("--app-height", `${viewport.height}px`);
  resizeDraft();
}
window.visualViewport?.addEventListener("resize", resizeViewport);
window.addEventListener("resize", resizeViewport);
setInterval(() => {
  if (model.online && Date.now() - model.lastStatusAt > 7500) online(false);
  refreshSoon();
}, 2500);

async function boot() {
  try { model.pending = JSON.parse(stored("conduit-pending") || "null"); } catch { stored("conduit-pending", null); }
  show();
  resizeViewport();
  await refresh();
}
if (typeof navigator !== "undefined" && "serviceWorker" in navigator) {
  window.addEventListener("load", () => {
    void navigator.serviceWorker.register("/service-worker.js", {scope: "/", updateViaCache: "none"}).catch(() => {});
  }, {once: true});
}
void boot();
