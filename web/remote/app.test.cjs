"use strict";

// Exercise the shipped browser script with deterministic HTTP responses and a
// small DOM double; no browser, network service, or npm dependencies are needed.
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const assert = require("node:assert/strict");
const test = require("node:test");
const source = fs.readFileSync(path.join(__dirname, "app.js"), "utf8");
const serviceWorkerSource = fs.readFileSync(path.join(__dirname, "service-worker.js"), "utf8");
const documentSource = fs.readFileSync(path.join(__dirname, "index.html"), "utf8");
const styleSource = fs.readFileSync(path.join(__dirname, "app.css"), "utf8");

class Element {
  constructor(tag = "div") {
    this.tagName = tag;
    this.children = [];
    this.dataset = {};
    this.value = "";
    this.listeners = {};
    this.style = {};
    this.scrollHeight = 1000;
    this.scrollTop = 0;
    this.clientHeight = 400;
  }
  append(...items) {
    for (const item of items) {
      if (item.parentElement) item.parentElement.children = item.parentElement.children.filter(child => child !== item);
      item.parentElement = this;
      this.children.push(item);
    }
  }
  replaceChildren(...items) { this.children.forEach(item => { item.parentElement = null; }); this.children = []; this.append(...items); }
  get lastElementChild() { return this.children.at(-1) || null; }
  remove() {
    if (this.parentElement) this.parentElement.children = this.parentElement.children.filter(child => child !== this);
    this.parentElement = null;
  }
  insertBefore(node, before) {
    if (node === before) return;
    node.remove();
    const index = before ? this.children.indexOf(before) : this.children.length;
    assert.ok(index >= 0);
    node.parentElement = this;
    this.children.splice(index, 0, node);
  }
  replaceWith(node) {
    const parent = this.parentElement;
    if (parent) { parent.insertBefore(node, this); this.remove(); }
  }
  addEventListener(name, listener) { this.listeners[name] = listener; }
  showModal() { this.open = true; }
  close() { this.open = false; this.listeners.close?.(); }
  setAttribute(name, value) { this[name] = value; }
  querySelectorAll(selector) {
    const tags = selector.split(",").map((tag) => tag.trim());
    const result = [];
    const visit = (element) => {
      for (const child of element.children || []) {
        if (tags.includes(child.tagName)) result.push(child);
        visit(child);
      }
    };
    visit(this);
    return result;
  }
}

function response(data, status = 200) {
  return { status, ok: status < 400, json: async () => data };
}

async function fixture(fetch = async () => response({}, 401), hash = "") {
  const elements = new Map();
  const storage = new Map();
  const calls = [];
  let defaults = false;
  const get = (id) => {
    if (!elements.has(id)) elements.set(id, new Element());
    return elements.get(id);
  };
  const context = vm.createContext({
    document: {
      hidden: false, getElementById: get, createElement: (tag) => new Element(tag),
      createTextNode: (text) => ({ textContent: text }), querySelectorAll: () => [], addEventListener() {},
    },
    window: { addEventListener() {} }, location: { hash, pathname: "/" }, history: { replaceState() {} },
    URLSearchParams, AbortSignal,
    Option: class extends Element { constructor(name, value) { super("option"); this.textContent = name; this.value = value; } },
    sessionStorage: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, value), removeItem: (key) => storage.delete(key),
    },
    setTimeout() { return 1; }, setInterval() {},
    EventSource: class { addEventListener() {} close() {} },
    fetch: (...args) => {
      calls.push(args[0]);
      if (defaults && args[0].endsWith("/system")) return response({writable: true, host_epoch: "epoch"});
      if (defaults && /\/workspaces(?:\?|$)/.test(args[0])) return response({items: [{id: "epoch", name: "Project"}], next_cursor: null});
      return fetch(...args);
    },
  });
  const run = (code) => vm.runInContext(code, context);
  // Capture the real startup promise instead of starting boot twice.
  await run(source.replace("void boot();", "boot();"));
  return {
    get, calls, run,
    route(handler) { fetch = handler; },
    set(name, value) { context[name] = value; },
    json(code) { return JSON.parse(run(`JSON.stringify(${code})`)); },
    signedIn() {
      defaults = true;
      run(`model.auth = {device_id: 'device', csrf_token: 'csrf'};
        model.ready = true; model.online = true;
        model.system = {writable: true, host_epoch: 'epoch'};
        model.workspace = {id: 'epoch'}; model.resumeChat = false;`);
    },
    liveDirectories() { defaults = false; },
  };
}

const message = (id) => ({ id: String(id), kind: "assistant", text_preview: `Message ${id}` });
const session = (id) => ({ id: String(id), title: String(id), engine: "codex", state: "idle" });
const range = (from, to, make = message) => Array.from({ length: to - from + 1 }, (_, i) => make(from + i));

test("device read-only permission blocks all controls and retains open forms and drafts", async () => {
  const f = await fixture(); f.signedIn();
  f.get("draft").value = "keep my draft";
  f.get("session-title").value = "keep my title";
  f.get("engine").value = "codex";
  f.get("create-dialog").showModal(); f.get("manage-dialog").showModal();
  f.run(`model.session = {id:'1',state:'idle',run_id:'run'}; model.sessionFresh = true; model.chatReady = true;
    model.models = {session_id:'1',can_change:true};
    model.approval = {id:'ticket',kind:'question',title:'Question',supported:true,questions:[{id:'q',custom:true,options:[]}]};
    renderApproval();`);
  const answer = f.get("approval").querySelectorAll("input")[0];
  answer.value = "keep my answer";
  f.run(`model.system.writable = false; model.system.device_permissions = {read:true, control:false}; online(true);`);
  for (const id of ["send","stop","manage","new-session","create-save","manage-save","choose-model","model-save"])
    assert.equal(f.get(id).disabled, true, id);
  for (const control of f.get("approval").querySelectorAll("button, input")) assert.equal(control.disabled, true);
  assert.match(f.get("connection").textContent, /只读/);
  assert.match(f.get("hint").textContent, /只读/);
  const before = f.calls.length;
  f.get("create-form").listeners.submit({preventDefault(){}});
  f.get("manage-form").listeners.submit({preventDefault(){}});
  f.get("composer").listeners.submit({preventDefault(){}});
  assert.equal(f.calls.length, before);
  assert.equal(f.get("create-dialog").open, true);
  assert.equal(f.get("manage-dialog").open, true);
  assert.equal(f.get("session-title").value, "keep my title");
  assert.equal(f.get("draft").value, "keep my draft");
  assert.equal(answer.value, "keep my answer");
  f.run(`model.system.writable = true; model.system.device_permissions.control = true; online(true);`);
  assert.equal(f.get("send").disabled, false);
  assert.equal(f.get("create-save").disabled, false);
  assert.equal(f.get("manage-save").disabled, false);
  assert.equal(answer.disabled, false);
  assert.equal(answer.value, "keep my answer");
  assert.equal(f.calls.length, before);
});

test("configuration access stays independent of session control and settings wait for the saved receipt", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.system.writable = false; model.system.device_permissions = {read:true,control:false,configure:true}; controls()");
  assert.equal(f.get("open-settings").disabled, false);
  f.route(async url => url.endsWith("/settings") ? response({
    version:'\"settings-v1\"', language:"en", auto_rename:true,
    default_session_permission:"workspace_write", languages:[{id:"en",name:"English"},{id:"zh-CN",name:"简体中文"}],
  }) : response({}, 404));
  await f.get("open-settings").listeners.click();
  assert.equal(f.get("settings-dialog").open, true);
  f.get("app-language").value = "zh-CN";
  f.get("app-auto-rename").checked = false;
  f.get("app-default-permission").value = "full_access";
  f.get("app-language").listeners.change();
  let submitted;
  f.route(async (url, options = {}) => {
    if (url.endsWith("/settings")) { submitted = options; return response({operation_id:"settings-op"}, 202); }
    if (url.includes("/operations/")) return response({
      id:url.split("/").at(-1),host_epoch:"epoch",state:"succeeded",result:{settings:true,saved:true},
    });
    return response({}, 404);
  });
  f.get("settings-form").listeners.submit({preventDefault(){}});
  await new Promise(setImmediate);
  assert.equal(submitted.method, "PATCH");
  assert.equal(submitted.headers["If-Match"], '"settings-v1"');
  assert.deepEqual(JSON.parse(submitted.body), {
    language:"zh-CN",auto_rename:false,default_session_permission:"full_access",
  });
  assert.equal(f.run("model.pending"), null);
  assert.equal(f.get("settings-dialog").open, false);
  f.run("model.system.device_permissions.configure = false; controls()");
  assert.equal(f.get("open-settings").disabled, true);
});

test("a delayed settings response cannot open for a different host generation", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.system.device_permissions = {read:true,control:false,configure:true}; controls()");
  let release;
  f.route(() => new Promise(resolve => { release = resolve; }));
  const opening = f.get("open-settings").listeners.click();
  f.run("model.generation++; model.system.host_epoch = 'new-epoch'");
  release(response({version:'\"settings-v1\"',language:"en",auto_rename:true,
    default_session_permission:"workspace_write",languages:[{id:"en",name:"English"}]}));
  await opening;
  assert.notEqual(f.get("settings-dialog").open, true);
  assert.equal(f.run("model.settings"), null);
});

test("external activity is explicit and blocks duplicate sends and model changes until confirmed idle", async () => {
  const f = await fixture(); f.signedIn();
  f.get("draft").value = "keep this draft";
  f.run(`model.session = {id: '1', engine: 'codex', state: 'external_running', runtime_source: 'native_history'}; model.sessionFresh = true; model.chatReady = true; renderSessionStatus(); controls();`);
  assert.match(f.get("state").textContent, /外部会话运行中/);
  assert.match(f.get("hint").textContent, /其他实例/);
  assert.equal(f.get("send").disabled, true);
  assert.equal(f.get("choose-model").disabled, true);
  assert.equal(f.get("stop").hidden, true);
  f.run(`model.session.state = 'external_unknown'; renderSessionStatus(); controls();`);
  assert.match(f.get("state").textContent, /待确认/);
  assert.equal(f.get("send").disabled, true);
  f.run(`model.session.state = 'idle'; renderSessionStatus(); controls();`);
  assert.equal(f.get("send").disabled, false);
  assert.equal(f.get("choose-model").disabled, false);
  assert.equal(f.get("hint").textContent, "");
  assert.equal(f.get("draft").value, "keep this draft");
});

test("connection identifies the desktop instance serving the phone", async () => {
  const f = await fixture(); f.signedIn();
  f.run(`model.system = {...model.system, desktop_profile: 'development', desktop_version: '0.3.24', desktop_pid: 123}; online(true);`);
  assert.equal(f.get("connection").textContent, "开发版已连接");
  assert.match(f.get("connection").title, /0\.3\.24.*PID 123/);
  f.run(`model.system.desktop_profile = 'installed'; online(true);`);
  assert.equal(f.get("connection").textContent, "桌面端已连接");
  f.run("online(false);");
  assert.equal(f.get("connection").textContent, "电脑未连接");
});

function messageRoutes(f, all) {
  f.route(async (url) => {
    if (url.includes("/messages")) {
      const cursor = new URL(url, "http://local").searchParams.get("cursor");
      const before = cursor === null ? all.length : Number(cursor);
      const start = Math.max(0, before - 30);
      return response({ items: all.slice(start, before), next_cursor: start ? String(start) : null, transcript_state: "ready" });
    }
    if (url.endsWith("/approvals")) return response({ items: [] });
    return response(session(1));
  });
}

test("ordinary approvals show both decisions and respect allow_once", async () => {
  const f = await fixture(); f.signedIn();
  f.run(`model.session = {id: '1', run_id: 'run'};
    model.approval = {id: 'ticket', kind: 'decision', title: 'Command', supported: true, allow_once: true};
    renderApproval();`);
  assert.deepEqual(f.get("approval").querySelectorAll("button").map((button) => button.textContent), ["拒绝", "允许一次"]);
  f.run(`model.approval = {...model.approval, id: 'deny-only', allow_once: false}; renderApproval();`);
  assert.deepEqual(f.get("approval").querySelectorAll("button").map((button) => button.textContent), ["拒绝"]);
});

test("new messages retain the boundary after all older history was loaded", async () => {
  const f = await fixture(); f.signedIn();
  f.set("initial", range(31, 60));
  f.run("model.session = {id: '1'}; model.latest = initial; model.earlierCursor = '30';");
  messageRoutes(f, range(1, 60));
  await f.get("older").listeners.click();
  messageRoutes(f, range(1, 62));
  await f.run("refresh()");
  assert.deepEqual(f.json("[...model.history, ...model.latest].map(item => item.id)"), range(1, 62).map((item) => item.id));
  assert.equal(f.run("model.earlierCursor"), null);
});

test("resuming after several pages of messages fills the gap in order", async () => {
  const f = await fixture(); f.signedIn();
  f.set("initial", range(11, 40));
  f.run("model.session = {id: '1'}; model.latest = initial; model.earlierCursor = '10';");
  messageRoutes(f, range(1, 101));
  await f.run("refresh()");
  assert.deepEqual(f.json("[...model.history, ...model.latest].map(item => item.id)"), range(11, 101).map((item) => item.id));
  assert.equal(f.run("model.earlierCursor"), "10");
  await f.get("older").listeners.click();
  assert.deepEqual(f.json("[...new Map([...model.history, ...model.latest].map(item => [item.id, item])).keys()]"), range(1, 101).map((item) => item.id));
});

test("streaming text replaces the existing message without duplication", async () => {
  const f = await fixture(); f.signedIn();
  f.set("initial", range(1, 30));
  f.run("model.session = {id: '1'}; model.latest = initial;");
  const messages = range(1, 31);
  messages[29].text_preview = "completed response";
  messageRoutes(f, messages);
  await f.run("refresh()");
  assert.equal(f.run("model.latest.find(item => item.id === '30').text_preview"), "completed response");
  assert.equal(f.run("model.history.length + model.latest.length"), 31);
});

test("navigating away during gap recovery cannot replace the next chat", async () => {
  const f = await fixture(); f.signedIn();
  f.set("initial", range(1, 30));
  f.run("model.session = {id: '1'}; model.latest = initial;");
  let release;
  let entered;
  const waiting = new Promise((resolve) => { entered = resolve; });
  f.route(async (url) => {
    if (url.includes("?cursor=")) {
      entered();
      return new Promise((resolve) => { release = resolve; });
    }
    if (url.endsWith("/messages")) return response({ items: range(61, 90), next_cursor: "60", transcript_state: "ready" });
    if (url.endsWith("/approvals")) return response({ items: [] });
    return response(session(1));
  });
  const refreshing = f.run("refresh()");
  await waiting;
  f.set("nextSession", session(2));
  f.run("openChat(nextSession)");
  release(response({ items: range(31, 60), next_cursor: "30", transcript_state: "ready" }));
  await refreshing;
  assert.equal(f.run("model.session.id"), "2");
  assert.equal(f.run("model.history.length + model.latest.length"), 0);
  assert.equal(f.run("model.updating"), false);
});

test("a failed gap fetch preserves the loaded transcript for retry", async () => {
  const f = await fixture(); f.signedIn();
  f.set("initial", range(1, 30));
  f.run("model.session = {id: '1'}; model.latest = initial;");
  f.route(async (url) => {
    if (url.includes("?cursor=")) throw new Error("offline");
    if (url.endsWith("/messages")) return response({ items: range(61, 90), next_cursor: "60", transcript_state: "ready" });
    if (url.endsWith("/approvals")) return response({ items: [] });
    return response(session(1));
  });
  await f.run("refresh()");
  assert.deepEqual(f.json("model.latest.map(item => item.id)"), range(1, 30).map((item) => item.id));
  messageRoutes(f, range(1, 90));
  await f.run("refresh()");
  assert.equal(f.run("model.history.length + model.latest.length"), 90);
});

function sessionRoutes(f, current) {
  f.route(async (url) => {
    const start = Number(new URL(url, "http://local").searchParams.get("cursor") || 0);
    const end = Math.min(start + 30, current.length);
    return response({ items: current.slice(start, end), next_cursor: end < current.length ? String(end) : null });
  });
}

test("paged sessions retain boundaries after insert, then load the remainder", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.sessionPages = 2;");
  sessionRoutes(f, range(1, 60, session));
  await f.run("refresh()");
  const current = [session(61), ...range(1, 60, session)];
  sessionRoutes(f, current);
  await f.run("refresh()");
  assert.deepEqual(f.json("model.sessions.map(item => item.id)"), current.slice(0, 60).map((item) => item.id));
  assert.equal(f.run("model.nextSession"), "60");
  await f.get("more-sessions").listeners.click();
  assert.deepEqual(f.json("model.sessions.map(item => item.id)"), current.map((item) => item.id));
  assert.equal(f.run("model.nextSession"), null);
});

test("paged session refresh removes archived rows and follows new pin ordering", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.sessionPages = 2;");
  sessionRoutes(f, range(1, 70, session));
  await f.run("refresh()");
  const current = [session(50), ...range(1, 70, session).filter(({ id }) => id !== "1" && id !== "50")];
  sessionRoutes(f, current);
  await f.run("refresh()");
  assert.deepEqual(f.json("model.sessions.map(item => item.id)"), current.slice(0, 60).map((item) => item.id));
});

test("a failed later session page leaves the visible list and cursor intact", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.sessionPages = 2;");
  sessionRoutes(f, range(1, 70, session));
  await f.run("refresh()");
  f.route(async (url) => {
    if (url.includes("cursor=")) throw new Error("offline");
    return response({ items: [session(71), ...range(1, 29, session)], next_cursor: "30" });
  });
  await f.run("refresh()");
  assert.deepEqual(f.json("model.sessions.map(item => item.id)"), range(1, 60, session).map((item) => item.id));
  assert.equal(f.run("model.nextSession"), "60");
});

test("first authentication network failure recovers on refresh", async () => {
  const f = await fixture(async () => { throw new Error("offline"); });
  f.route(async (url) => {
    if (url.endsWith("/auth/session")) return response({ device_id: "device", csrf_token: "csrf" });
    if (url.endsWith("/system")) return response({ writable: true, host_epoch: "epoch" });
    if (url.endsWith("/workspaces")) return response({ items: [{ id: "epoch", name: "Project" }] });
    return response({ items: [], next_cursor: null });
  });
  await f.run("refresh()");
  assert.equal(f.calls.filter((url) => url.endsWith("/auth/session")).length, 2);
  assert.equal(f.run("model.online && model.ready"), true);
  assert.equal(f.get("pairing").hidden, true);
});

test("revoked authentication waits for pairing instead of retrying indefinitely", async () => {
  const f = await fixture();
  await f.run("refresh()");
  assert.equal(f.calls.length, 1);
  assert.equal(f.get("pairing").hidden, false);
});

test("opening a pairing link does not restore the previous device session", async () => {
  const f = await fixture(async () => { throw new Error("must not fetch"); }, "#pair=one-time-secret");
  await f.run("refresh()");
  assert.equal(f.calls.length, 0);
  assert.equal(f.get("pair-form").hidden, false);
});

test("all workspace pages are available and switching rejects the old list response", async () => {
  const f = await fixture(); f.signedIn(); f.liveDirectories();
  let release, entered;
  const waiting = new Promise(resolve => { entered = resolve; });
  f.route(async url => {
    if (url.endsWith("/system")) return response({writable: true, host_epoch: "epoch"});
    if (url.endsWith("/workspaces")) return response({items: [{id: "epoch", name: "First"}], next_cursor: "1"});
    if (url.endsWith("/workspaces?cursor=1")) return response({items: [{id: "second", name: "Second"}], next_cursor: null});
    if (url.includes("/workspaces/epoch/sessions")) { entered(); return new Promise(resolve => { release = resolve; }); }
    return response({items: [session(2)], next_cursor: null});
  });
  const refresh = f.run("refresh()");
  await waiting;
  assert.equal(f.run("model.workspaces.length"), 2);
  f.run("switchWorkspace('second')");
  f.run("model.resumeChat = false");
  release(response({items: [session(1)], next_cursor: null}));
  await refresh;
  assert.equal(f.run("model.sessions.length"), 0);
  await f.run("refresh()");
  assert.equal(f.run("model.workspace.id"), "second");
  assert.deepEqual(f.json("model.sessions.map(item => item.id)"), ["2"]);
});

test("live status updates before slow history and is unknown after disconnect", async () => {
  const f = await fixture(); f.signedIn();
  f.run("openChat({id:'1', engine:'codex', state:'idle', title:'Test'})");
  assert.match(f.get("state").textContent, /同步/);
  let release, entered;
  const waiting = new Promise(resolve => { entered = resolve; });
  f.route(async url => {
    if (url.endsWith("/messages")) { entered(); return new Promise(resolve => { release = resolve; }); }
    if (url.endsWith("/approvals")) return response({items: []});
    return response({...session(1), state:"running", run_id:"live", activity:"正在回复", elapsed_seconds:12});
  });
  const refresh = f.run("refresh()");
  await waiting;
  assert.match(f.get("state").textContent, /运行中/);
  assert.match(f.get("activity").textContent, /正在回复/);
  assert.equal(f.get("send").disabled, true);
  release(response({items:[], next_cursor:null, transcript_state:"ready"}));
  await refresh;
  f.run("online(false)");
  assert.match(f.get("state").textContent, /连接中断/);
  assert.equal(f.get("state").dataset.state, "unknown");
});

test("loading older messages does not block current run status", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.session = {id:'1'}; model.loadingOlder = true;");
  f.route(async url => {
    assert.ok(!url.endsWith("/messages"));
    return response({...session(1), state:"running", run_id:"live"});
  });
  await f.run("refresh()");
  assert.equal(f.run("model.session.state"), "running");
});

test("runtime keeps updating while the latest history request is pending", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.session = {id:'1'};");
  let release, entered, state = "idle";
  const waiting = new Promise(resolve => { entered = resolve; });
  f.route(async url => {
    if (url.endsWith("/messages")) { entered(); return new Promise(resolve => { release = resolve; }); }
    if (url.endsWith("/approvals")) return response({items: []});
    return response({...session(1), state, run_id: state === "running" ? "live" : null});
  });
  const history = f.run("refresh()");
  await waiting;
  assert.match(f.get("state").textContent, /空闲/);
  state = "running";
  await f.run("refresh()");
  assert.match(f.get("state").textContent, /运行中/);
  assert.equal(f.get("choose-model").disabled, true);
  state = "idle";
  await f.run("refresh()");
  assert.match(f.get("state").textContent, /空闲/);
  release(response({items:[], next_cursor:null, transcript_state:"ready"}));
  await history;
});

test("model selection is session-bound, versioned, and preserves the draft", async () => {
  const f = await fixture(); f.signedIn();
  f.run(`model.session = {id:'2',state:'idle',engine:'claude'}; model.sessionFresh = true;
    model.models = {session_id:'2',version:'model-version',can_change:true,channel:'cli',model:null,
      channels:[{id:'cli',name:'CLI',models:[{id:'model-b',name:'Model B'}]}]}; controls();`);
  f.get("draft").value = "unsent phone draft";
  f.get("model-channel").value = "0";
  f.get("model-name").value = "model-b";
  f.route(async () => { throw new Error("hold request"); });
  f.get("model-form").listeners.submit({preventDefault(){}});
  assert.equal(f.run("model.pending.path"), "/sessions/2/models");
  assert.equal(f.run("model.pending.version"), "model-version");
  assert.equal(f.run("model.pending.method"), "PATCH");
  assert.deepEqual(f.json("JSON.parse(model.pending.body)"), {channel:"cli",model:"model-b"});
  assert.equal(f.get("draft").value, "unsent phone draft");
});

function permissionState() {
  return {session_id:"2",version:'"p1"',engine:"codex",permission:"workspace_write",confined:false,can_change:true,
    choices:["read_only","workspace_write","full_access"],
    descriptions:{read_only:"本地只读沙箱；MCP 可能修改外部数据。",workspace_write:"工作区操作",full_access:"允许修改工作区外的内容"}};
}

async function openPermission(f, state = permissionState()) {
  f.signedIn();
  f.run(`model.session = {id:"2",engine:"codex",state:"idle",archived:false,queued:false}; model.sessionFresh = true;
    model.system.session_permissions = {version:1}; model.system.server_time = 1000;
    model.system.local_time = Math.floor(Date.now()/1000); controls();`);
  f.route(async () => response(state));
  await f.get("choose-permission").listeners.click();
}

test("execution permissions use host choices and block read-only devices, busy and stale sessions", async () => {
  const f = await fixture(); await openPermission(f);
  assert.equal(f.get("permission-dialog").open, true);
  assert.equal(f.get("permission-level").value, "workspace_write");
  assert.equal(f.get("permission-save").disabled, true);
  f.get("permission-level").value = "full_access";
  f.get("permission-level").listeners.change();
  assert.equal(f.get("permission-save").disabled, false);
  assert.match(f.get("permission-description").textContent, /工作区外/);
  f.get("draft").value = "keep draft";
  for (const block of ["model.system.writable = false", "model.session.state = 'running'", "model.session.queued = true",
    "model.session.archived = true", "model.sessionFresh = false", "model.system.host_epoch = 'new-epoch'"]) {
    f.run(`${block}; controls()`);
    assert.equal(f.get("permission-save").disabled, true);
    assert.equal(f.get("permission-level").disabled, true);
    f.get("permission-form").listeners.submit({preventDefault(){}});
    assert.equal(f.run("model.pending"), null);
    f.run("model.system.writable = true; model.session.state = 'idle'; model.session.queued = false; model.session.archived = false; model.sessionFresh = true; model.system.host_epoch = 'epoch';");
  }
  assert.equal(f.get("permission-level").value, "full_access");
  assert.equal(f.get("draft").value, "keep draft");
});

test("execution permission forms reject invalid policies and respect design confinement and legacy hosts", async () => {
  const f = await fixture(); await openPermission(f);
  f.get("permission-dialog").close();
  for (const patch of [{permission:"unknown"}, {session_id:"3"}, {engine:"gemini"}, {version:"bad\nversion"},
    {choices:["read_only","read_only","full_access"]}, {confined:true}, {descriptions:{}}]) {
    f.route(async () => response({...permissionState(), ...patch}));
    await f.get("choose-permission").listeners.click();
    assert.equal(f.get("permission-dialog").open, false);
  }
  const confined = {...permissionState(),confined:true,can_change:false,choices:["workspace_write"]};
  f.route(async () => response(confined));
  await f.get("choose-permission").listeners.click();
  assert.deepEqual(f.get("permission-level").children.map(item => item.value), ["workspace_write"]);
  assert.match(f.get("permission-hint").textContent, /设计会话/);
  assert.equal(f.get("permission-save").disabled, true);
  f.get("permission-dialog").close();
  f.route(async () => response({...confined, permission:"read_only", choices:["read_only"]}));
  await f.get("choose-permission").listeners.click();
  assert.deepEqual(f.get("permission-level").children.map(item => item.value), ["read_only"]);
  assert.equal(f.get("permission-save").disabled, true);
  f.run("delete model.system.session_permissions; controls()");
  assert.equal(f.get("choose-permission").hidden, true);
});

test("execution permission retries preserve request identity and wait for a matching saved receipt", async () => {
  const f = await fixture(); await openPermission(f);
  f.get("draft").value = "keep draft";
  f.get("permission-level").value = "full_access";
  f.route(async () => { throw new Error("lost response"); });
  f.get("permission-form").listeners.submit({preventDefault(){}});
  await new Promise(setImmediate);
  const pending = f.json("model.pending");
  assert.equal(pending.version, '"p1"');
  assert.deepEqual(JSON.parse(pending.body), {permission:"full_access"});
  let reads = 0, submitted;
  f.route(async (url, options) => {
    if (url.endsWith("/permission")) { submitted = options; return response({}, 202); }
    return ++reads === 1 ? response({}, 404) : response({state:"saving"});
  });
  await f.run("checkPending()");
  assert.equal(submitted.method, "PATCH");
  assert.equal(submitted.body, pending.body);
  assert.equal(submitted.headers["Idempotency-Key"], pending.id);
  assert.equal(submitted.headers["If-Match"], pending.version);
  assert.equal(f.get("permission-dialog").open, true);
  for (const result of [{session_id:"3",saved:true}, {session_id:"2",saved:false}]) {
    f.route(async () => response({id:pending.id,host_epoch:pending.epoch,state:"succeeded",result}));
    await f.run("checkPending()");
    assert.equal(f.run("model.pending.id"), pending.id);
    assert.equal(f.get("permission-dialog").open, true);
  }
  f.route(async () => response({id:pending.id,host_epoch:pending.epoch,state:"succeeded",result:{session_id:"2",saved:true}}));
  await f.run("checkPending()");
  assert.equal(f.run("model.pending"), null);
  assert.equal(f.get("permission-dialog").open, false);
  assert.equal(f.get("draft").value, "keep draft");
});

test("failed execution permission saves keep the selection and require a fresh snapshot", async () => {
  const f = await fixture(); await openPermission(f);
  f.get("permission-level").value = "read_only";
  f.get("draft").value = "keep draft";
  f.route(async url => url.endsWith("/permission") ? response({}, 202)
    : response({state:"failed",error:{code:"stale_version",message:"Refresh permission"}}));
  f.get("permission-form").listeners.submit({preventDefault(){}});
  await new Promise(setImmediate);
  assert.equal(f.run("model.pending"), null);
  assert.equal(f.get("permission-dialog").open, true);
  assert.equal(f.get("permission-level").value, "read_only");
  assert.equal(f.get("permission-save").disabled, true);
  assert.equal(f.get("draft").value, "keep draft");
  assert.match(f.get("permission-hint").textContent, /重新打开/);
});

test("a delayed permission response cannot open a form for another session or host epoch", async () => {
  const f = await fixture(); await openPermission(f);
  f.get("permission-dialog").close();
  let release;
  f.route(() => new Promise(resolve => { release = resolve; }));
  const opening = f.get("choose-permission").listeners.click();
  f.run("model.system.host_epoch = 'new-epoch'");
  release(response(permissionState()));
  await opening;
  assert.equal(f.get("permission-dialog").open, false);
  f.run("model.system.host_epoch = 'epoch'; controls()");
  const moved = f.get("choose-permission").listeners.click();
  f.run("model.session.id = '3'; model.generation++");
  release(response(permissionState()));
  await moved;
  assert.equal(f.get("permission-dialog").open, false);
});

function reasoningCatalog() {
  return {session_id:"2",version:'"m1"',can_change:true,engine:"codex",channel:"cli",model:"gpt-5",reasoning_effort:"ultra",
    channels:[{id:"cli",name:"CLI",reasoning:{levels:["low"],default:"low"},models:[
      {id:"gpt-5",name:"Model",reasoning:{levels:["none","low","ultra"],default:"low"}},
      {id:"unknown",name:"Unknown",reasoning:{levels:[],default:null}},
    ]},{id:{provider:"service"},name:"Service",reasoning:{levels:["high"],default:"high"},models:[]}]};
}

async function openReasoning(f) {
  f.signedIn();
  f.run(`model.session = {id:'2',state:'idle',engine:'codex'}; model.sessionFresh = true; controls();`);
  f.route(async () => response(reasoningCatalog()));
  await f.get("choose-model").listeners.click();
}

test("reasoning options follow the selected model and service without inventing levels", async () => {
  const f = await fixture(); await openReasoning(f);
  assert.equal(f.get("model-reasoning").hidden, false);
  assert.equal(f.get("model-reasoning").value, "ultra");
  assert.deepEqual(f.get("model-reasoning").children.map(item => item.value), ["default","none","low","ultra"]);
  f.get("model-name").value = "unknown";
  f.get("model-name").listeners.change();
  assert.equal(f.get("model-reasoning").value, "default");
  assert.deepEqual(f.get("model-reasoning").children.map(item => item.value), ["default"]);
  assert.match(f.get("model-reasoning-hint").textContent, /没有已确认/);
  f.get("model-channel").value = "1";
  f.get("model-channel").listeners.change();
  assert.deepEqual(f.get("model-reasoning").children.map(item => item.value), ["default","high"]);
  f.get("model-reasoning").value = "high";
  f.run("model.system.writable = false; controls();");
  for (const id of ["model-save","model-channel","model-name","model-reasoning"]) assert.equal(f.get(id).disabled, true);
  assert.equal(f.get("model-reasoning").value, "high");
  f.run("model.system.writable = true; controls();");
  assert.equal(f.get("model-save").disabled, false);
  f.run("model.models.channels[1].reasoning = null; renderReasoning();");
  assert.equal(f.get("model-save").disabled, true);
});

test("reasoning-only edits retain their exact request through disconnect and wait for saved receipt", async () => {
  const f = await fixture(); await openReasoning(f);
  f.get("draft").value = "keep draft";
  f.get("model-reasoning").value = "none";
  f.get("model-reasoning").listeners.change();
  f.route(async () => { throw new Error("lost response"); });
  f.get("model-form").listeners.submit({preventDefault(){}});
  await new Promise(setImmediate);
  const pending = f.json("model.pending");
  assert.deepEqual(JSON.parse(pending.body), {channel:"cli",model:"gpt-5",reasoning_effort:"none"});
  assert.equal(pending.version, '"m1"');
  assert.equal(f.get("model-dialog").open, true);
  assert.equal(f.get("model-reasoning").value, "none");
  f.route(async () => response({id:pending.id,host_epoch:"epoch",state:"saving"}));
  await f.run("checkPending()");
  assert.equal(f.json("model.pending").body, pending.body);
  assert.equal(f.get("model-dialog").open, true);
  f.route(async () => response({id:pending.id,host_epoch:"epoch",state:"succeeded",result:{session_id:"2",saved:true}}));
  await f.run("checkPending()");
  assert.equal(f.run("model.pending"), null);
  assert.equal(f.get("model-dialog").open, false);
  assert.equal(f.get("draft").value, "keep draft");
});

test("failed reasoning saves retain the open form and old version for explicit retry", async () => {
  const f = await fixture(); await openReasoning(f);
  f.get("draft").value = "keep draft";
  f.get("model-reasoning").value = "low";
  f.route(async (url) => url.endsWith("/models") ? response({}, 202)
    : response({state:"failed",error:{code:"stale",message:"Refresh the model selection."}}));
  f.get("model-form").listeners.submit({preventDefault(){}});
  await new Promise(setImmediate);
  assert.equal(f.run("model.pending"), null);
  assert.equal(f.get("model-dialog").open, true);
  assert.equal(f.get("model-reasoning").value, "low");
  assert.equal(f.run("model.models.version"), '"m1"');
  assert.equal(f.get("draft").value, "keep draft");
});

test("older hosts keep model editing without sending reasoning fields", async () => {
  const f = await fixture(); await openReasoning(f);
  const legacy = reasoningCatalog(); delete legacy.reasoning_effort;
  for (const channel of legacy.channels) { delete channel.reasoning; for (const item of channel.models) delete item.reasoning; }
  f.route(async () => response(legacy));
  await f.get("choose-model").listeners.click();
  assert.equal(f.get("model-reasoning").hidden, true);
  f.route(async () => { throw new Error("offline"); });
  f.get("model-form").listeners.submit({preventDefault(){}});
  await new Promise(setImmediate);
  assert.equal(f.json("JSON.parse(model.pending.body)").reasoning_effort, undefined);
});

test("chat-first opening resumes the remembered session and its draft", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.resumeChat = true; stored('conduit-last-session-epoch', '2'); stored('conduit-draft-2', 'continue here');");
  sessionRoutes(f, range(1, 3, session));
  await f.run("refresh()");
  assert.equal(f.run("model.session.id"), "2");
  assert.equal(f.get("draft").value, "continue here");
  assert.equal(f.get("chat").hidden, false);
  assert.equal(f.get("home-slot").hidden, true);
  assert.equal(f.get("send").disabled, true, "must first fetch current run status");
});

test("workspace tabs retain their DOM and stop advertising stale running counts", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.workspaces = [{id:'epoch', name:'工作空间', running_count:2}]; renderWorkspaces();");
  const tab = f.get("workspace").children[0];
  assert.equal(tab["aria-pressed"], "true");
  assert.equal(tab.children[0].textContent, "工作空间");
  assert.equal(tab.children[1].hidden, false);
  f.run("renderWorkspaces(); online(false);");
  assert.equal(f.get("workspace").children[0], tab);
  assert.equal(tab.children[1].hidden, true);
  assert.equal(f.get("drawer-workspace").children[0].children[1].hidden, true);
});

test("session drawer keeps the current chat and draft while refreshing the session list", async () => {
  const f = await fixture(); f.signedIn();
  f.run("openChat({id:'1',title:'First',engine:'codex',state:'running'}); openSessionBrowser();");
  f.get("draft").value = "still drafting";
  f.route(async url => {
    if (url.includes("/workspaces/")) return response({items: range(1, 3, session), next_cursor: null});
    if (url.endsWith("/messages")) return response({items: [], transcript_state: "ready", next_cursor: null});
    if (url.endsWith("/approvals")) return response({items: []});
    return response({...session(1), state: "running", run_id: "live"});
  });
  await f.run("refresh()");
  assert.equal(f.run("model.sessions.length"), 3);
  assert.equal(f.run("model.session.id"), "1");
  assert.equal(f.get("home").parentElement, f.get("session-dialog-body"));
  assert.equal(f.get("home").hidden, false);
  assert.equal(f.get("chat").hidden, false);
  assert.match(f.get("state").textContent, /运行中/);
  f.get("session-dialog").close();
  assert.equal(f.run("model.browserOpen"), false);
  assert.equal(f.get("home").parentElement, f.get("home-slot"));
  assert.equal(f.get("home").hidden, true);
  assert.equal(f.get("draft").value, "still drafting");
});

test("switching workspaces in the drawer waits for a choice and restores session drafts", async () => {
  const f = await fixture(); f.signedIn();
  f.run("model.workspaces = [{id:'epoch'},{id:'second'}]; openChat({id:'1',workspace_id:'epoch'}); openSessionBrowser();");
  f.get("draft").value = "first draft";
  f.get("draft").listeners.input();
  f.run("switchWorkspace('second')");
  sessionRoutes(f, [{...session(2), workspace_id:"second"}]);
  await f.run("refreshSessionList(model.generation)");
  assert.equal(f.run("model.session"), null);
  assert.equal(f.run("model.browserOpen"), true);
  f.run("openChat(model.sessions[0]);");
  assert.equal(f.get("session-dialog").open, false);
  assert.equal(f.get("draft").value, "");
  f.run("switchWorkspace('epoch'); openChat({id:'1',workspace_id:'epoch'});");
  assert.equal(f.get("draft").value, "first draft");
});

test("fenced and streaming code stays literal and renders separately from prose", async () => {
  const f = await fixture(); f.signedIn();
  f.set("preview", '说明\n```html\n<img src=x onerror=alert(1)>\n```\n后续说明\n```js\nconst streaming = true;');
  f.run("model.latest = [{id:'1',kind:'assistant',text_preview:preview,content_truncated:true}]; renderMessages('ready');");
  const article = f.get("messages").children[0];
  assert.deepEqual(article.querySelectorAll("code").map(code => code.textContent), ["<img src=x onerror=alert(1)>", "const streaming = true;"]);
  assert.equal(article.querySelectorAll("img").length, 0);
  assert.match(article.children.at(-1).textContent, /完整内容/);
  f.run("renderMessages('ready');");
  assert.equal(f.get("messages").children[0], article, "unchanged refresh preserves code scroll and text selection");
});

test("creating from an open session drawer selects the new session without losing the old draft", async () => {
  const f = await fixture(); f.signedIn();
  f.run("openChat({id:'1',workspace_id:'epoch'}); openSessionBrowser(); stored('conduit-draft-1','keep'); model.pending = {kind:'create',id:'op',epoch:'epoch',device:'device',session:'1',body:JSON.stringify({workspace_id:'epoch'})};");
  f.route(async url => url.includes("/operations/")
    ? response({state:"succeeded",result:{session_id:"2"}})
    : response({...session(2),workspace_id:"epoch"}));
  await f.run("checkPending()");
  assert.equal(f.run("model.session.id"), "2");
  assert.equal(f.run("model.browserOpen"), false);
  assert.equal(f.run("stored('conduit-draft-1')"), "keep");
});

test("engine errors show the desktop failure card with collapsible bounded details", async () => {
  const f = await fixture(); f.signedIn();
  f.run(`model.latest = [{id:'e', kind:'error', text_preview:'generic', error:{title:'服务限流或额度不足', summary:'API Error: 429', guidance:'稍后重试', detail:'API Error: 429\\nretry-after: 30', detail_truncated:true}}]; renderMessages('ready');`);
  const article = f.get("messages").children[0];
  assert.equal(article.children[0].textContent, "服务限流或额度不足");
  assert.equal(article.children[1].textContent, "API Error: 429");
  assert.equal(article.children[2].textContent, "稍后重试");
  assert.deepEqual(article.querySelectorAll("pre").map(pre => pre.textContent), ["API Error: 429\nretry-after: 30"]);
  assert.match(article.querySelectorAll("details")[0].children.at(-1).textContent, /电脑查看/);
  f.run(`model.latest = [{id:'old', kind:'error', text_preview:'generic'}]; renderMessages('ready');`);
  const legacy = f.get("messages").children[0];
  assert.equal(legacy.children[0].textContent, "运行错误");
  assert.match(legacy.children[1].textContent, /电脑查看详情/);
});

test("menu badge counts running sessions other than the open one", async () => {
  const f = await fixture(); f.signedIn();
  f.run(`model.workspaces = [{id:'epoch', name:'A', running_count:2}, {id:'b', name:'B', running_count:1}];
    model.session = {id:'1', workspace_id:'epoch', state:'running', run_id:'r'}; model.sessionFresh = true; renderWorkspaces();`);
  assert.equal(f.get("menu-badge").textContent, "2");
  assert.equal(f.get("menu-badge").hidden, false);
  f.run(`model.session.state = 'idle'; renderWorkspaces();`);
  assert.equal(f.get("menu-badge").textContent, "3");
  f.run(`model.workspaces = [{id:'epoch', name:'A', running_count:1}]; model.session.state = 'running'; renderWorkspaces();`);
  assert.equal(f.get("menu-badge").hidden, true);
  f.run(`model.workspaces[0].running_count = 4; online(false);`);
  assert.equal(f.get("menu-badge").hidden, true);
});

test("live events update only the growing last message", async () => {
  const f = await fixture(); f.signedIn();
  f.run(`model.session = {id: '5'}; model.history = [{id: 'u1', kind: 'user', text_preview: '提问'}];
    model.latest = [{id: 'reply', kind: 'assistant', text_preview: '回复开始'}]; renderMessages('ready');`);
  assert.equal(f.get("messages").children[1].dataset.id, "reply");
  f.set("event", { data: JSON.stringify({ session_id: '5', id: 'reply', kind: 'assistant', text_preview: '回复开始，然后又多了很多字' }) });
  f.run(`liveMessage(event)`);
  assert.equal(f.json("model.latest[0].text_preview"), "回复开始，然后又多了很多字");
  assert.equal(f.get("messages").children[1].dataset.id, "reply");
  // Other sessions don't interfere.
  f.set("event", { data: JSON.stringify({session_id: '999', id: 'other', kind: 'assistant', text_preview: 'different session'}) });
  f.run(`liveMessage(event)`);
  assert.equal(f.json("model.latest[0].text_preview"), "回复开始，然后又多了很多字");
});

test("live updates retain every latest-page message and reconcile content by ID", async () => {
  const f = await fixture(); f.signedIn();
  f.set("page", range(1, 3));
  f.run("model.session = {id:'5'}; model.latest = page; renderMessages('ready');");
  const first = f.get("messages").children[0];
  const second = f.get("messages").children[1];
  f.set("event", {data: JSON.stringify({session_id:'5', ...message(3), text_preview:'new response'})});
  f.run("liveMessage(event); liveMessage(event);");
  assert.deepEqual(f.get("messages").children.map(node => node.dataset.id), ["1", "2", "3"]);
  assert.equal(f.get("messages").children[0], first);
  assert.equal(f.get("messages").children[1], second);
  assert.equal(f.get("messages").children[2].querySelectorAll("p")[0].textContent, "new response");
  f.run("model.latest[0].text_preview = 'corrected first'; renderMessages('ready');");
  assert.equal(f.get("messages").children[0].querySelectorAll("p")[0].textContent, "corrected first");
  assert.equal(f.get("messages").children[1], second);
  f.set("event", {data: JSON.stringify({session_id:'5', ...message(4)})});
  f.run("liveMessage(event);");
  assert.deepEqual(f.get("messages").children.map(node => node.dataset.id), ["1", "2", "3", "4"]);
  const last = f.get("messages").children[3];
  f.run("model.history = [{id:'0',kind:'user',text_preview:'older'}]; renderMessages('ready');");
  assert.deepEqual(f.get("messages").children.map(node => node.dataset.id), ["0", "1", "2", "3", "4"]);
  assert.equal(f.get("messages").children[4], last);
});

test("desktop restart restores stable workspace identity and refuses ambiguous legacy names", async () => {
  for (const stable of [true, false]) {
    const f = await fixture(); f.signedIn(); f.liveDirectories();
    f.run("model.workspace = {id:'b', name:'conduit'}; desktopRestarted();");
    const workspaces = [{id:stable ? 'a' : 'new-a', name:'conduit'}, {id:stable ? 'b' : 'new-b', name:'conduit'}];
    f.route(async url => {
      if (url.endsWith('/auth/session')) return response({device_id:'device', csrf_token:'csrf'});
      if (url.endsWith('/system')) return response({writable:true, host_epoch:'new-epoch'});
      if (url.endsWith('/workspaces')) return response({items:workspaces, next_cursor:null});
      return response({items:[], next_cursor:null});
    });
    await f.run("refresh()");
    await f.run("refresh()");
    assert.equal(f.run("model.workspace?.id || null"), stable ? 'b' : null);
    if (!stable) {
      assert.equal(f.get("new-session").disabled, true);
      assert.match(f.get("notice").textContent, /重新选择/);
      f.run("switchWorkspace('new-b');");
      await f.run("refresh()");
      assert.equal(f.run("model.workspace.id"), 'new-b');
    }
  }
});

test("slow HTTP snapshots cannot overwrite newer streamed text or reorder appended replies", async () => {
  const f = await fixture(); f.signedIn();
  f.set("page", range(1, 2));
  f.run("model.session = {id:'5'}; model.latest = page; renderMessages('ready');");
  let release, entered;
  const waiting = new Promise(resolve => { entered = resolve; });
  f.route(async url => {
    if (url.endsWith('/messages')) { entered(); return new Promise(resolve => { release = resolve; }); }
    if (url.endsWith('/approvals')) return response({items:[]});
    return response(session(5));
  });
  const refresh = f.run("refresh()");
  await waiting;
  for (const id of [2, 3]) {
    f.set("event", {data:JSON.stringify({session_id:'5', ...message(id), text_preview:`new ${id}`})});
    f.run("liveMessage(event)");
  }
  release(response({items:range(1, 2), transcript_state:'ready', next_cursor:null}));
  await refresh;
  assert.deepEqual(f.get('messages').children.map(node => node.dataset.id), ['1','2','3']);
  assert.deepEqual(f.get('messages').children.map(node => node.querySelectorAll('p')[0].textContent), ['Message 1', 'new 2', 'new 3']);
});



test("selected workspace scope is visible without changing connection or draft state", async () => {
  const f = await fixture(); f.signedIn();
  f.run(`model.system = {desktop_profile:"installed",desktop_pid:42,workspace_scope:{kind:"selected",ids:["w"]}}; $("draft").value="keep draft"; online(true);`);
  assert.match(f.get("connection").title, /仅限指定工作空间/);
  assert.equal(f.get("draft").value, "keep draft");
  f.run(`model.system.workspace_scope = {kind:"all"}; online(true);`);
  assert.doesNotMatch(f.get("connection").title, /仅限指定工作空间/);
});

test("pairing again with a selected scope cannot resend an old device's pending command", async () => {
  const f = await fixture(); f.signedIn();
  f.run(`model.system.workspace_scope = {kind:"selected",ids:["w"]};
    $("draft").value = "keep draft";
    remember({id:"old-request",epoch:"epoch",device:"revoked-device",path:"/sessions/1/runs",kind:"send",body:'{"text":"keep draft"}'});`);
  const before = f.calls.length;
  await f.run("checkPending(true)");
  assert.equal(f.calls.length, before);
  assert.equal(f.json("model.pending"), null);
  assert.equal(f.get("draft").value, "keep draft");
  assert.match(f.get("notice").textContent, /连接身份已更新/);
});

test("service worker serves the offline shell and leaves API and SSE on the network", async () => {
  const listeners = {};
  const stored = new Map();
  let networkFails = false;
  let networkCalls = 0;
  const cache = {
    async addAll(paths) { for (const item of paths) stored.set(item, {source: item}); },
    async put(request, response) { stored.set(new URL(request.url).pathname, response); },
    async match(request) { return stored.get(new URL(request.url).pathname); },
  };
  const context = vm.createContext({
    URL,
    Promise,
    self: {
      location: {origin: "https://remote.test"},
      clients: {claim: async () => {}},
      skipWaiting() {},
      addEventListener: (name, listener) => { listeners[name] = listener; },
    },
    caches: {
      open: async () => cache,
      keys: async () => ["conduit-remote-shell-v0"],
      delete: async () => true,
    },
    fetch: async request => {
      networkCalls++;
      if (networkFails) throw new Error("offline");
      return {ok: true, clone() { return this; }, url: request.url};
    },
    Response: {error: () => ({error: true})},
  });
  vm.runInContext(serviceWorkerSource, context);
  let installation;
  listeners.install({waitUntil(promise) { installation = promise; }});
  await installation;

  const dispatched = async (url, method = "GET") => {
    let response;
    listeners.fetch({
      request: {method, url: "https://remote.test" + url},
      respondWith(value) { response = value; },
    });
    return response === undefined ? {intercepted: false} : {intercepted: true, response: await response};
  };

  const shell = await dispatched("/");
  assert.equal(shell.intercepted, true);
  assert.equal(shell.response.ok, true);
  networkFails = true;
  assert.deepEqual(await dispatched("/app.js"), {intercepted: true, response: {source: "/app.js"}});
  assert.equal((await dispatched("/api/remote/v1/snapshot")).intercepted, false);
  assert.equal((await dispatched("/api/remote/v1/events?session=1")).intercepted, false);
  assert.equal((await dispatched("/app.js?version=2")).intercepted, false);
  assert.equal((await dispatched("/app.css", "POST")).intercepted, false);
  assert.equal(networkCalls, 2);
});

test("keyboard users can skip navigation and dialog scrolling stays contained", () => {
  assert.match(documentSource, /<a class="skip-link" href="#main-content">/);
  assert.match(documentSource, /<main id="main-content" tabindex="-1">/);
  for (const [dialog, title] of [["session-dialog", "session-dialog-title"], ["create-dialog", "create-title"],
    ["manage-dialog", "manage-title"], ["model-dialog", "model-title"], ["settings-dialog", "settings-title"],
    ["permission-dialog", "permission-title"]]) {
    assert.ok(documentSource.includes('<dialog id="' + dialog + '"'));
    assert.ok(documentSource.includes('aria-labelledby="' + title + '"'));
    assert.ok(documentSource.includes('<h2 id="' + title + '">'));
  }
  assert.match(documentSource, /id="provider-key"[^>]*autocomplete="new-password"[^>]*aria-label="新的 API Key"/);
  assert.match(documentSource, /id="provider-env"[^>]*autocomplete="off"[^>]*aria-label="环境变量名称"/);
  assert.match(styleSource, /\.skip-link:focus-visible\s*\{[^}]*transform:\s*translateY\(0\)/);
  assert.match(styleSource, /dialog\s*\{[^}]*overscroll-behavior:\s*contain/);
});

test("provider API keys are sent once but never persisted in browser request state", async () => {
  const f = await fixture(); f.signedIn();
  const secret = "remote-browser-test-key";
  f.run("model.system.device_permissions = {configure:true}; model.providerDraft = {creating:true,provider:null};");
  f.get("provider-engine").value = "codex";
  f.get("provider-name").value = "Test proxy";
  f.get("provider-url").value = "https://proxy.example/v1";
  f.get("provider-models").value = "model-a";
  f.get("provider-credential-mode").value = "set";
  f.get("provider-key").value = secret;
  let submitted;
  f.route(async (url, options = {}) => {
    if (url.endsWith("/providers")) {
      submitted = options;
      return response({operation_id:"provider-operation"}, 202);
    }
    if (url.endsWith("/operations/provider-operation"))
      return response({id:"provider-operation",host_epoch:"epoch",state:"running"});
    return response({}, 404);
  });

  f.get("provider-save").listeners.click();
  await new Promise(setImmediate);

  assert.equal(JSON.parse(submitted.body).credential.value, secret);
  const pending = JSON.parse(f.run("stored('conduit-pending')"));
  assert.equal(pending.sensitive, true);
  assert.equal(pending.canRetry, false);
  assert.equal(Object.hasOwn(pending, "body"), false);
  assert.doesNotMatch(JSON.stringify(pending), /remote-browser-test-key/);
});
