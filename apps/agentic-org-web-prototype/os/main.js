/* Agentic OS shell: Top System Status Bar, Desktop App Surface + Live Widgets,
   Window Manager (float, drag, minimize, maximize, tile left/right), Bottom/Left Dock,
   Top-bar Control Center popovers, and Spotlight (Cmd/Ctrl+K) universal launcher. */
import { APPS, EXTERNAL_AGENTS, NEEDS_YOU, OFFICES, RECENT_CHAT_PINGS, esc, ic } from "./data.js";
import { renderWindowBody } from "./windows.js";

const root = document.getElementById("os-root");

const state = {
  theme: "graphite",       /* graphite | ocean | report */
  dock: "bottom",          /* bottom | left */
  winMode: "windowed",     /* windowed | maximized */
  showWidgets: true,
  dnd: false,
  apps: APPS.map((a) => ({ ...a })),
  windows: [],             /* { id, x, y, w, h, z, minimized, layout: 'float'|'max'|'left'|'right' } */
  zSeq: 120,
  focusedId: null,
  popover: null,           /* null | 'brand' | 'fleet' | 'budget' | 'notifs' | 'tess' | 'control' */
  spotlight: false,
  spotQuery: "",
  catalogCat: "All",
  settingsTab: "desktop",
  approvedIds: new Set(),
  chatChannel: "agentic-org-v1",
  chatMsgs: {
    "agentic-org-v1": [
      { who: "Tomas · Reviewer", at: "09:40", text: "READY on Kai's 0a520e5b for T-A121. Ready for owner Tier A merge sign-off." },
      { who: "Ada · External", at: "09:43", text: "Approved on my side. Once signed off we can tag v1.0 RC." },
    ],
    platform: [
      { who: "Rowan · External", at: "Yesterday", text: "Custody lock ruling is posted — waiting on owner choice between lease vs per-office lock." },
    ],
    design: [
      { who: "Eden Lin · External", at: "10:12", text: "Presence vocabulary unified across Directory, Org Chart, and Chat." },
    ],
    "dm-ada": [
      { who: "Ada · External", at: "08:50", text: "Handing T-A146 to you: notarizing the v1.0 build needs the account holder to accept Apple's updated agreement." },
    ],
    "dm-rowan": [
      { who: "Rowan · External", at: "Yesterday", text: "Keep the old codec behind a flag for one release or remove it now?" },
    ],
  },
  tessLog: [
    { who: "Tess", text: "Good morning. 2 offices are online, 8 agents are active, and 4 decisions wait in Org HQ. Ask me to open an app, tile a workspace, or summarize today's risk." },
  ],
  toast: null,
};

let toastTimer = 0;
function notify(msg) {
  state.toast = msg;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { state.toast = null; render(); }, 2800);
  render();
}

const getApp = (id) => state.apps.find((a) => a.id === id);
const getWin = (id) => state.windows.find((w) => w.id === id);

function syncHtmlAttrs() {
  document.documentElement.dataset.theme = state.theme;
  document.documentElement.dataset.dock = state.dock;
}

function openApp(id, opts = {}) {
  const app = getApp(id);
  if (!app) return;
  if (!app.installed) {
    openApp("catalog");
    notify(`${app.name} is not installed yet — install it from App Catalog`);
    return;
  }
  state.popover = null;
  state.spotlight = false;
  let win = getWin(id);
  if (!win) {
    const offset = (state.windows.length % 5) * 24;
    const r = app.defaultRect;
    const maxW = Math.max(460, window.innerWidth - (state.dock === "left" ? 110 : 48));
    const maxH = Math.max(360, window.innerHeight - 140);
    win = {
      id,
      x: Math.min(r.x + offset, Math.max(16, window.innerWidth - Math.min(r.w, maxW) - 24)),
      y: Math.min(r.y + offset, Math.max(16, window.innerHeight - Math.min(r.h, maxH) - 104)),
      w: Math.min(r.w, maxW),
      h: Math.min(r.h, maxH),
      z: ++state.zSeq,
      minimized: false,
      layout: opts.layout || (state.winMode === "maximized" ? "max" : "float"),
    };
    state.windows.push(win);
  } else {
    win.minimized = false;
    win.z = ++state.zSeq;
    if (opts.layout) win.layout = opts.layout;
  }
  state.focusedId = id;
  render();
}

function focusWin(id) {
  const win = getWin(id);
  if (!win) return;
  win.minimized = false;
  win.z = ++state.zSeq;
  state.focusedId = id;
  state.popover = null;
  render();
}

function closeWin(id) {
  state.windows = state.windows.filter((w) => w.id !== id);
  if (state.focusedId === id) {
    const visible = state.windows.filter((w) => !w.minimized).sort((a, b) => b.z - a.z);
    state.focusedId = visible[0]?.id || null;
  }
  render();
}

function minimizeWin(id) {
  const win = getWin(id);
  if (!win) return;
  win.minimized = true;
  if (state.focusedId === id) {
    const visible = state.windows.filter((w) => !w.minimized).sort((a, b) => b.z - a.z);
    state.focusedId = visible[0]?.id || null;
  }
  render();
}

function showDesktop() {
  state.windows.forEach((w) => { w.minimized = true; });
  state.focusedId = null;
  state.popover = null;
  render();
}

function openSplitWorkspace() {
  openApp("hq", { layout: "left" });
  openApp("chat", { layout: "right" });
  notify("Tiled Org HQ + Chat side by side");
}

function clockStr() {
  return new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hour12: false });
}

/* ---------------------------------------------------------------- Top System Status Bar */
function renderTopbar() {
  const activeApp = state.focusedId ? getApp(state.focusedId) : null;
  const openAsks = NEEDS_YOU.filter((x) => !state.approvedIds.has(x.id)).length;
  return `<header class="os-topbar" role="banner">
    <div class="tb-left">
      <button type="button" class="tb-btn is-brand ${state.popover === "brand" ? "is-open" : ""}" data-act="popover" data-v="brand" aria-expanded="${state.popover === "brand"}">
        <span class="tb-logo">A</span><span>Agentic OS</span>
      </button>
      <span class="tb-sep" aria-hidden="true"></span>
      <button type="button" class="tb-btn tb-app-name" data-act="show-desktop" title="Show Desktop & App Surface">
        ${activeApp ? `${ic(activeApp.icon, "ic14")}<span>${esc(activeApp.name)}</span>` : `${ic("grid", "ic14")}<span>App Surface</span>`}
      </button>
      ${activeApp ? `
        <button type="button" class="tb-btn tb-menu-item" data-act="tile-pair" title="Tile Org HQ and Chat side by side">Split View</button>
        <button type="button" class="tb-btn tb-menu-item" data-act="show-desktop">Desktop</button>
      ` : `
        <button type="button" class="tb-btn tb-menu-item" data-act="open-app" data-id="catalog">Install Apps</button>
        <button type="button" class="tb-btn tb-menu-item" data-act="tile-pair">Split Demo</button>
      `}
    </div>

    <div class="tb-center">
      <button type="button" class="tb-search" data-act="open-spotlight" aria-label="Universal Search and Launcher">
        ${ic("search", "ic14")}
        <span>Search apps, agents, tasks, or ask Tess…</span>
        <kbd class="tb-kbd">⌘K</kbd>
      </button>
    </div>

    <div class="tb-right">
      <button type="button" class="tb-btn ${state.popover === "fleet" ? "is-open" : ""}" data-act="popover" data-v="fleet" title="Offices & Agent Fleet (Org Compute)">
        <span class="status-dot ok"></span><span>2 Offices · 8 Active</span>
      </button>
      <button type="button" class="tb-btn ${state.popover === "budget" ? "is-open" : ""}" data-act="popover" data-v="budget" title="Organization Compute Runway">
        <span>$412 / $1.2k</span>
      </button>
      <button type="button" class="tb-btn ${state.popover === "notifs" ? "is-open" : ""}" data-act="popover" data-v="notifs" aria-label="Notifications and Needs You">
        ${ic("bell", "ic14")}${openAsks ? `<span class="tb-badge">${openAsks}</span>` : ""}
      </button>
      <button type="button" class="tb-btn tb-tess ${state.popover === "tess" ? "is-open" : ""}" data-act="popover" data-v="tess" title="Ask Tess (Chief of Staff)">
        ${ic("spark", "ic14")}<span>Tess</span>
      </button>
      <button type="button" class="tb-btn ${state.popover === "control" ? "is-open" : ""}" data-act="popover" data-v="control" aria-label="Control Center" title="Control Center">
        ${ic("sliders", "ic14")}
      </button>
      <span class="tb-clock" id="os-clock">${clockStr()}</span>
    </div>
  </header>`;
}

/* ---------------------------------------------------------------- Desktop Surface (Live Widgets + Installed Apps Grid) */
function renderDesktop() {
  const coreApps = state.apps.filter((a) => a.installed && a.category === "Core");
  const modApps = state.apps.filter((a) => a.installed && a.category !== "Core" && a.category !== "System");
  const openAsks = NEEDS_YOU.filter((x) => !state.approvedIds.has(x.id));
  const runningIds = new Set(state.windows.map((w) => w.id));

  const tile = (a) => `<button type="button" class="app-tile" data-act="open-app" data-id="${esc(a.id)}">
    <div class="app-squircle tint-${esc(a.tint)}">
      ${ic(a.icon, "ic28")}
      ${a.badge ? `<span class="app-badge">${a.badge}</span>` : ""}
    </div>
    <span class="app-tile-name">${esc(a.name)}</span>
    <span class="app-tile-sub">${esc(a.category === "Core" ? "System app" : a.category)}</span>
    ${runningIds.has(a.id) ? `<span class="app-running-dot" title="Running"></span>` : ""}
  </button>`;

  return `<main class="os-desktop" aria-label="Agentic OS Desktop Surface">
    <div class="desktop-inner">
      <div class="desktop-hero">
        <div>
          <h1 class="desktop-hero-title">Agentic Org · HQ (EU)</h1>
          <p class="desktop-hero-sub">OS within OS — modular organization apps sharing one identity, permission, budget, and agent layer.</p>
        </div>
        <div class="desktop-hero-actions">
          <button type="button" class="btn outline sm" data-act="tile-pair">${ic("splitRight", "ic14")}Try Split View</button>
          <button type="button" class="btn primary sm" data-act="open-app" data-id="catalog">${ic("plus", "ic14")}Install App</button>
        </div>
      </div>

      ${state.showWidgets ? `<section class="widget-strip" aria-label="Live organization widgets">
        <div class="os-widget">
          <div class="widget-head">
            <span class="widget-label">${ic("bell", "ic14")}Needs you (${openAsks.length})</span>
            <button type="button" class="widget-cta" data-act="open-app" data-id="hq">Open HQ</button>
          </div>
          <div class="widget-list">
            ${openAsks.slice(0, 3).map((item) => `<button type="button" class="widget-row" data-act="open-app" data-id="${esc(item.app)}">
              <span class="widget-row-t">${esc(item.title)}</span>
              <span class="widget-row-meta">${esc(item.age)}</span>
            </button>`).join("") || `<span class="pop-sub">All pending approvals cleared.</span>`}
          </div>
        </div>

        <div class="os-widget">
          <div class="widget-head">
            <span class="widget-label">${ic("server", "ic14")}Fleet & Runtimes</span>
            <button type="button" class="widget-cta" data-act="open-settings-tab" data-v="offices">Offices</button>
          </div>
          <div class="widget-kpis">
            <div class="kpi-box"><div class="kpi-val">8 active</div><div class="kpi-lbl">5 office · 3 external</div></div>
            <div class="kpi-box"><div class="kpi-val">2 / 3</div><div class="kpi-lbl">Offices connected</div></div>
          </div>
          <span class="pop-sub">Eden Lin's external hybrid lease expires in 6m</span>
        </div>

        <div class="os-widget">
          <div class="widget-head">
            <span class="widget-label">${ic("finance", "ic14")}Org Runway & Apps</span>
            <button type="button" class="widget-cta" data-act="open-app" data-id="settings">OS Settings</button>
          </div>
          <div class="widget-kpis">
            <div class="kpi-box"><div class="kpi-val">$412</div><div class="kpi-lbl">34% of $1.2k budget</div></div>
            <div class="kpi-box"><div class="kpi-val">${coreApps.length + modApps.length} apps</div><div class="kpi-lbl">${state.apps.filter((a) => !a.installed).length} available in Catalog</div></div>
          </div>
          <span class="pop-sub">Dock: ${state.dock === "bottom" ? "Bottom" : "Left Rail"} · Theme: ${state.theme}</span>
        </div>
      </section>` : ""}

      <section class="app-section">
        <div class="app-section-head">
          <span class="app-section-title">Core Organization Apps</span>
          <span class="app-section-hint">Built into Agentic OS</span>
        </div>
        <div class="app-grid">
          ${coreApps.map(tile).join("")}
          ${tile(getApp("catalog"))}
          ${tile(getApp("settings"))}
        </div>
      </section>

      <section class="app-section">
        <div class="app-section-head">
          <span class="app-section-title">Installed Workspace Apps (${modApps.length})</span>
          <span class="app-section-hint">Modular apps with scoped agent-os capability grants</span>
        </div>
        <div class="app-grid">
          ${modApps.map(tile).join("")}
          <button type="button" class="app-tile" data-act="open-app" data-id="catalog">
            <div class="app-squircle is-add">${ic("plus", "ic24")}</div>
            <span class="app-tile-name">Install App</span>
            <span class="app-tile-sub">${state.apps.filter((a) => !a.installed).length} in Catalog</span>
          </button>
        </div>
      </section>
    </div>
  </main>`;
}

/* ---------------------------------------------------------------- Floating / Tiled / Maximized Windows */
function renderWindows() {
  return `<div class="os-windows">${state.windows.filter((w) => !w.minimized).map((w) => {
    const app = getApp(w.id);
    if (!app) return "";
    const layoutCls = w.layout === "max" ? "is-maximized" : w.layout === "left" ? "is-tile-left" : w.layout === "right" ? "is-tile-right" : "";
    const focused = state.focusedId === w.id;
    return `<section class="os-win ${layoutCls} ${focused ? "is-focused" : ""}" data-win="${esc(w.id)}" style="left:${w.x}px;top:${w.y}px;width:${w.w}px;height:${w.h}px;z-index:${w.z}" aria-label="${esc(app.name)} window">
      <header class="win-titlebar" data-drag="${esc(w.id)}">
        <div class="win-title-left">
          <div class="win-lights">
            <button type="button" class="win-light close" data-act="win-close" data-id="${esc(w.id)}" title="Close" aria-label="Close ${esc(app.name)}"></button>
            <button type="button" class="win-light min" data-act="win-min" data-id="${esc(w.id)}" title="Minimize to Dock" aria-label="Minimize ${esc(app.name)}"></button>
            <button type="button" class="win-light max" data-act="win-max" data-id="${esc(w.id)}" title="Toggle Full Stage" aria-label="Maximize ${esc(app.name)}"></button>
          </div>
          <div class="win-app-id">
            <div class="app-squircle xs tint-${esc(app.tint)}">${ic(app.icon, "ic14")}</div>
            <span class="win-app-title">${esc(app.name)}</span>
            <span class="win-app-meta">· ${esc(app.publisher)}</span>
          </div>
        </div>
        <div class="win-controls">
          <button type="button" class="win-ctrl-btn ${w.layout === "left" ? "is-active" : ""}" data-act="win-tile" data-id="${esc(w.id)}" data-v="left" title="Tile Left">${ic("splitLeft", "ic14")}</button>
          <button type="button" class="win-ctrl-btn ${w.layout === "right" ? "is-active" : ""}" data-act="win-tile" data-id="${esc(w.id)}" data-v="right" title="Tile Right">${ic("splitRight", "ic14")}</button>
          <button type="button" class="win-ctrl-btn ${w.layout === "max" ? "is-active" : ""}" data-act="win-max" data-id="${esc(w.id)}" title="Maximize / Restore">${ic("maximize", "ic14")}</button>
        </div>
      </header>
      <div class="win-body">${renderWindowBody(app, state)}</div>
    </section>`;
  }).join("")}</div>`;
}

/* ---------------------------------------------------------------- Launcher Dock */
function renderDock() {
  const openIds = new Set(state.windows.map((w) => w.id));
  const corePinned = state.apps.filter((a) => a.installed && a.category === "Core");
  const modDock = state.apps.filter((a) => a.installed && a.category !== "Core" && a.category !== "System" && (a.pinned || openIds.has(a.id)));
  const utils = [getApp("catalog"), getApp("settings")];

  const dockItem = (a) => {
    const running = openIds.has(a.id);
    const focused = state.focusedId === a.id && running && !getWin(a.id)?.minimized;
    return `<button type="button" class="dock-item ${focused ? "is-focused" : ""}" data-act="dock-click" data-id="${esc(a.id)}" aria-label="${esc(a.name)}">
      <div class="app-squircle sm tint-${esc(a.tint)}">
        ${ic(a.icon, "ic20")}
        ${a.badge ? `<span class="app-badge" style="top:-4px;right:-4px;min-width:16px;height:16px;font-size:10px">${a.badge}</span>` : ""}
      </div>
      <span class="dock-tip">${esc(a.name)}</span>
      ${running ? `<span class="dock-dot"></span>` : ""}
    </button>`;
  };

  return `<div class="os-dock-wrap">
    <nav class="os-dock" aria-label="Application Launcher Dock">
      <button type="button" class="dock-item is-launcher ${!state.focusedId ? "is-focused" : ""}" data-act="show-desktop" aria-label="App Surface">
        <div class="app-squircle sm">${ic("grid", "ic20")}</div>
        <span class="dock-tip">App Surface (Desktop)</span>
      </button>
      <span class="dock-sep" aria-hidden="true"></span>
      ${corePinned.map(dockItem).join("")}
      ${modDock.length ? `<span class="dock-sep" aria-hidden="true"></span>${modDock.map(dockItem).join("")}` : ""}
      <span class="dock-sep" aria-hidden="true"></span>
      ${utils.map(dockItem).join("")}
    </nav>
  </div>`;
}

/* ---------------------------------------------------------------- Top-bar Popovers */
function renderPopover() {
  const p = state.popover;
  if (!p) return "";
  if (p === "brand") {
    return `<div class="os-popover left" role="menu">
      <div class="pop-head"><span class="pop-title">Agentic OS · v1 Concept</span><span class="pill accent">HQ (EU)</span></div>
      <div class="pop-div"></div>
      <button type="button" class="pop-item" data-act="show-desktop"><span>Show Desktop / App Surface</span><span class="pop-sub">Esc</span></button>
      <button type="button" class="pop-item" data-act="open-app" data-id="catalog"><span>App Catalog…</span><span class="pop-sub">${state.apps.filter((a) => !a.installed).length} new</span></button>
      <button type="button" class="pop-item" data-act="open-app" data-id="settings"><span>OS Settings…</span><span class="pop-sub">⌘,</span></button>
      <div class="pop-div"></div>
      <a class="pop-item" href="/v6" style="text-decoration:none"><span>Open Classic v6 Workspace</span>${ic("arrowUpRight", "ic14")}</a>
    </div>`;
  }
  if (p === "fleet") {
    return `<div class="os-popover right wide">
      <div class="pop-head"><span class="pop-title">${ic("server", "ic14")}Offices & Agent Fleet</span><button type="button" class="widget-cta" data-act="open-settings-tab" data-v="offices">Manage</button></div>
      <p class="pop-sub">Organization compute & active runtimes (replaces OS CPU/battery meters).</p>
      ${OFFICES.map((o) => `<div class="pop-card">
        <div style="display:flex;align-items:center;justify-content:space-between">
          <strong style="font-size:12.5px;display:inline-flex;align-items:center;gap:6px"><span class="status-dot ${o.status === "online" ? "ok" : "warn"}"></span>${esc(o.name)}</strong>
          <span class="pop-sub">${o.agents} agents</span>
        </div>
        <span class="pop-sub">${esc(o.load)}</span>
      </div>`).join("")}
      <div class="pop-div"></div>
      <span class="pop-sub" style="font-weight:600;text-transform:uppercase;letter-spacing:.05em">External Hybrid Sessions</span>
      ${EXTERNAL_AGENTS.map((a) => `<div style="display:flex;align-items:center;justify-content:space-between;font-size:12px">
        <span><strong>${esc(a.name)}</strong> · ${esc(a.team)}</span>
        <span class="pill ${a.state}">${esc(a.lease)}</span>
      </div>`).join("")}
    </div>`;
  }
  if (p === "budget") {
    return `<div class="os-popover right">
      <div class="pop-head"><span class="pop-title">${ic("finance", "ic14")}Compute Runway</span><button type="button" class="widget-cta" data-act="open-app" data-id="finance">Open Finance</button></div>
      <div class="pop-card">
        <div style="display:flex;justify-content:space-between;font-size:13px"><strong>$412 spent</strong><span class="pop-sub">$1,200 / mo cap</span></div>
        <div style="height:6px;border-radius:99px;background:var(--os-surface-3);overflow:hidden;margin-top:4px"><div style="width:34%;height:100%;background:var(--os-accent-solid)"></div></div>
        <span class="pop-sub" style="margin-top:4px">34% used · projected $852 this month</span>
      </div>
      <div class="pop-item" style="cursor:default"><span>Platform (Rust)</span><strong>$188</strong></div>
      <div class="pop-item" style="cursor:default"><span>App (Svelte) · capped</span><span class="pill warn">$140 / $140</span></div>
      <div class="pop-item" style="cursor:default"><span>Product & Design</span><strong>$84</strong></div>
    </div>`;
  }
  if (p === "notifs") {
    const openAsks = NEEDS_YOU.filter((x) => !state.approvedIds.has(x.id));
    return `<div class="os-popover right wide">
      <div class="pop-head"><span class="pop-title">${ic("bell", "ic14")}Notification Center</span><button type="button" class="widget-cta" data-act="open-app" data-id="hq">Open Inbox</button></div>
      <span class="pop-sub" style="font-weight:600;text-transform:uppercase;letter-spacing:.05em">Durable · Needs You (${openAsks.length})</span>
      ${openAsks.map((item) => `<button type="button" class="pop-card" style="text-align:left" data-act="open-app" data-id="${esc(item.app)}">
        <strong style="font-size:12.5px">${esc(item.title)}</strong>
        <span class="pop-sub">${esc(item.kind)} · ${esc(item.from)} · ${esc(item.age)} ago</span>
      </button>`).join("") || `<span class="pop-sub">No durable decisions waiting.</span>`}
      <div class="pop-div"></div>
      <span class="pop-sub" style="font-weight:600;text-transform:uppercase;letter-spacing:.05em">Recent Chat · Expires in 10m</span>
      ${RECENT_CHAT_PINGS.map((g) => `<button type="button" class="pop-card" style="text-align:left" data-act="open-app" data-id="chat">
        <div style="display:flex;justify-content:space-between;font-size:12.5px"><strong>${esc(g.channel)} (${g.count})</strong><span class="pill warn">${esc(g.ttl)}</span></div>
        <span class="pop-sub">${esc(g.summary)}</span>
      </button>`).join("")}
    </div>`;
  }
  if (p === "tess") {
    return `<div class="os-popover right wide">
      <div class="pop-head"><span class="pop-title">${ic("spark", "ic14")}Tess · Chief of Staff</span><span class="pill accent">OS-level assistant</span></div>
      <div style="display:flex;flex-direction:column;gap:8px;max-height:240px;overflow-y:auto">
        ${state.tessLog.map((m) => `<div class="pop-card">
          <strong style="font-size:11.5px;color:var(--os-accent)">${esc(m.who)}</strong>
          <span style="font-size:12.5px;color:var(--os-ink-2);line-height:1.45">${esc(m.text)}</span>
        </div>`).join("")}
      </div>
      <form data-form="tess-ask" style="display:flex;gap:6px">
        <input name="q" placeholder="Ask Tess across all installed apps…" autocomplete="off" style="flex:1;height:32px;padding-inline:10px;border-radius:var(--radius-sm);background:var(--os-surface-2);border:1px solid var(--os-line-2);outline:0;font-size:12.5px">
        <button class="btn primary sm" type="submit">Ask</button>
      </form>
    </div>`;
  }
  if (p === "control") {
    return `<div class="os-popover right">
      <div class="pop-head"><span class="pop-title">${ic("sliders", "ic14")}Control Center</span><button type="button" class="widget-cta" data-act="open-app" data-id="settings">All Settings</button></div>
      <div>
        <div class="pop-sub" style="margin-bottom:6px">Theme</div>
        <div class="seg" style="width:100%;justify-content:space-between">
          ${[["graphite", "Graphite"], ["ocean", "Ocean"], ["report", "Report Light"]].map(([k, lbl]) =>
            `<button type="button" style="flex:1;justify-content:center" data-act="set-theme" data-v="${k}" class="${state.theme === k ? "is-on" : ""}">${lbl}</button>`
          ).join("")}
        </div>
      </div>
      <div>
        <div class="pop-sub" style="margin-bottom:6px">Launcher Dock</div>
        <div class="seg" style="width:100%">
          <button type="button" style="flex:1;justify-content:center" data-act="set-dock" data-v="bottom" class="${state.dock === "bottom" ? "is-on" : ""}">${ic("dockBottom", "ic14")}Bottom</button>
          <button type="button" style="flex:1;justify-content:center" data-act="set-dock" data-v="left" class="${state.dock === "left" ? "is-on" : ""}">${ic("dockLeft", "ic14")}Left Rail</button>
        </div>
      </div>
      <div class="pop-item" style="padding-inline:2px">
        <span>Desktop Live Widgets</span>
        <button type="button" class="toggle ${state.showWidgets ? "is-on" : ""}" data-act="toggle-widgets" aria-label="Toggle widgets"></button>
      </div>
      <div class="pop-item" style="padding-inline:2px">
        <span>Focus Mode (DND)</span>
        <button type="button" class="toggle ${state.dnd ? "is-on" : ""}" data-act="toggle-dnd" aria-label="Toggle focus mode"></button>
      </div>
    </div>`;
  }
  return "";
}

/* ---------------------------------------------------------------- Spotlight Universal Launcher */
function renderSpotlight() {
  if (!state.spotlight) return "";
  const q = state.spotQuery.trim().toLowerCase();
  const appMatches = state.apps.filter((a) => !q || a.name.toLowerCase().includes(q) || a.tagline.toLowerCase().includes(q) || a.category.toLowerCase().includes(q));
  const agentMatches = EXTERNAL_AGENTS.filter((a) => !q || a.name.toLowerCase().includes(q) || a.team.toLowerCase().includes(q) || a.project.toLowerCase().includes(q));
  const commands = [
    { act: "tile-pair", title: "Tile Org HQ + Chat side by side", sub: "Split-view multi-app workspace" },
    { act: "set-dock", v: state.dock === "bottom" ? "left" : "bottom", title: `Switch Launcher Dock to ${state.dock === "bottom" ? "Left Rail" : "Bottom"}`, sub: "OS Settings · Desktop & Dock" },
    { act: "set-theme", v: state.theme === "graphite" ? "ocean" : state.theme === "ocean" ? "report" : "graphite", title: "Cycle OS Appearance Theme", sub: "Graphite / Ocean / Report Light" },
  ].filter((c) => !q || c.title.toLowerCase().includes(q) || c.sub.toLowerCase().includes(q));

  return `<div class="spotlight-scrim" data-act="close-spotlight">
    <div class="spotlight" role="dialog" aria-modal="true" aria-label="Agentic OS Spotlight Search">
      <div class="spot-input-row">
        ${ic("search", "ic18")}
        <input id="spot-input" class="spot-input" type="search" value="${esc(state.spotQuery)}" placeholder="Open or install apps, find agents, jump to settings, or ask Tess…" autocomplete="off">
        <kbd class="tb-kbd">Esc</kbd>
      </div>
      <div class="spot-results">
        ${appMatches.length ? `<div class="spot-grp">Applications</div>${appMatches.slice(0, 6).map((a) => `<button type="button" class="spot-row" data-act="${a.installed ? "open-app" : "install-app"}" data-id="${esc(a.id)}">
          <div class="app-squircle xs tint-${esc(a.tint)}">${ic(a.icon, "ic14")}</div>
          <div class="spot-row-main"><span class="spot-row-title">${esc(a.name)}</span><span class="spot-row-sub">${esc(a.tagline)}</span></div>
          <span class="pill ${a.installed ? "" : "accent"}">${a.installed ? "Open" : "Install"}</span>
        </button>`).join("")}` : ""}
        ${agentMatches.length ? `<div class="spot-grp">External Hybrid Agents</div>${agentMatches.map((a) => `<button type="button" class="spot-row" data-act="open-app" data-id="people">
          ${ic("external", "ic16")}
          <div class="spot-row-main"><span class="spot-row-title">${esc(a.name)} · ${esc(a.role)}</span><span class="spot-row-sub">${esc(a.team)} · ${esc(a.project)} · ${esc(a.lease)}</span></div>
          <span class="pill ${a.state}">External</span>
        </button>`).join("")}` : ""}
        ${commands.length ? `<div class="spot-grp">OS Commands</div>${commands.map((c) => `<button type="button" class="spot-row" data-act="${esc(c.act)}" ${c.v ? `data-v="${esc(c.v)}"` : ""}>
          ${ic("sliders", "ic16")}
          <div class="spot-row-main"><span class="spot-row-title">${esc(c.title)}</span><span class="spot-row-sub">${esc(c.sub)}</span></div>
        </button>`).join("")}` : ""}
        ${q ? `<div class="spot-grp">Ask Tess</div><button type="button" class="spot-row" data-act="spot-tess">
          ${ic("spark", "ic16")}
          <div class="spot-row-main"><span class="spot-row-title">Ask Tess: “${esc(state.spotQuery)}”</span><span class="spot-row-sub">Route across all installed apps & organization context</span></div>
        </button>` : ""}
      </div>
      <div class="spot-foot">
        <span>Click any item to launch, install, or run</span>
        <span>Agentic OS Universal Launcher</span>
      </div>
    </div>
  </div>`;
}

function render() {
  syncHtmlAttrs();
  root.innerHTML = `
    ${renderTopbar()}
    <div class="os-stage">
      ${renderDesktop()}
      ${renderWindows()}
    </div>
    ${renderDock()}
    ${renderPopover()}
    ${renderSpotlight()}
    ${state.toast ? `<div class="toast" role="status">${ic("check", "ic14")}<span>${esc(state.toast)}</span></div>` : ""}
  `;
  if (state.spotlight) {
    const inp = document.getElementById("spot-input");
    if (inp) { inp.focus(); inp.setSelectionRange(inp.value.length, inp.value.length); }
  }
}

/* ---------------------------------------------------------------- Interactions */
root.addEventListener("click", (e) => {
  const winEl = e.target.closest?.("[data-win]");
  const btn = e.target.closest?.("[data-act]");

  if (btn) {
    const { act, id, v } = btn.dataset;
    if (act === "close-spotlight") { if (e.target === btn) { state.spotlight = false; render(); } return; }
    if (act === "open-spotlight") { state.spotlight = true; state.spotQuery = ""; state.popover = null; render(); return; }
    if (act === "popover") { state.popover = state.popover === v ? null : v; render(); return; }
    if (act === "show-desktop") { showDesktop(); return; }
    if (act === "open-app") { openApp(id); return; }
    if (act === "open-settings-tab") { state.settingsTab = v; openApp("settings"); return; }
    if (act === "dock-click") {
      const w = getWin(id);
      if (w && !w.minimized && state.focusedId === id) minimizeWin(id);
      else openApp(id);
      return;
    }
    if (act === "win-close") { closeWin(id); return; }
    if (act === "win-min") { minimizeWin(id); return; }
    if (act === "win-max") {
      const w = getWin(id);
      if (w) { w.layout = w.layout === "max" ? "float" : "max"; focusWin(id); }
      return;
    }
    if (act === "win-tile") {
      const w = getWin(id);
      if (w) { w.layout = w.layout === v ? "float" : v; focusWin(id); }
      return;
    }
    if (act === "tile-pair") { openSplitWorkspace(); return; }
    if (act === "catalog-cat") { state.catalogCat = v; render(); return; }
    if (act === "settings-tab") { state.settingsTab = v; render(); return; }
    if (act === "set-theme") { state.theme = v; state.spotlight = false; render(); return; }
    if (act === "set-dock") { state.dock = v; state.spotlight = false; notify(`Dock moved to ${v === "bottom" ? "Bottom" : "Left Rail"}`); return; }
    if (act === "set-winmode") { state.winMode = v; render(); return; }
    if (act === "toggle-widgets") { state.showWidgets = !state.showWidgets; render(); return; }
    if (act === "toggle-dnd") { state.dnd = !state.dnd; render(); return; }
    if (act === "toggle-pin") {
      const app = getApp(id);
      if (app) { app.pinned = !app.pinned; notify(app.pinned ? `Pinned ${app.name} to Dock` : `Unpinned ${app.name} from Dock`); }
      return;
    }
    if (act === "install-app") {
      const app = getApp(id);
      if (app && !app.installed) {
        app.installed = true;
        app.pinned = true;
        state.spotlight = false;
        notify(`Installed ${app.name} — added to App Surface & Dock`);
      }
      return;
    }
    if (act === "uninstall-app") {
      const app = getApp(id);
      if (app && !app.system) {
        app.installed = false;
        app.pinned = false;
        closeWin(id);
        notify(`Removed ${app.name} from Agentic OS`);
      }
      return;
    }
    if (act === "approve-ask") {
      state.approvedIds.add(id);
      const hq = getApp("hq");
      if (hq) hq.badge = NEEDS_YOU.filter((x) => !state.approvedIds.has(x.id)).length;
      notify("Decision approved and recorded in Inbox");
      return;
    }
    if (act === "chat-select") { state.chatChannel = v; render(); return; }
    if (act === "spot-tess") {
      const q = state.spotQuery.trim();
      state.spotlight = false;
      state.popover = "tess";
      if (q) {
        state.tessLog.push({ who: "You", text: q });
        state.tessLog.push({ who: "Tess", text: `Checked across ${state.apps.filter((a) => a.installed).length} installed apps: routed “${q}” with current HQ (EU) context.` });
      }
      render();
      return;
    }
    return;
  }

  if (winEl) {
    const id = winEl.dataset.win;
    if (state.focusedId !== id) focusWin(id);
    return;
  }

  /* Clicking empty desktop dismisses topbar popovers */
  if (state.popover && !e.target.closest?.(".os-popover") && !e.target.closest?.(".os-topbar")) {
    state.popover = null;
    render();
  }
});

root.addEventListener("input", (e) => {
  if (e.target.id === "spot-input") {
    state.spotQuery = e.target.value;
    render();
  }
});

root.addEventListener("submit", (e) => {
  const form = e.target.closest?.("[data-form]");
  if (!form) return;
  e.preventDefault();
  if (form.dataset.form === "chat-send") {
    const text = form.elements.text.value.trim();
    if (!text) return;
    (state.chatMsgs[state.chatChannel] ||= []).push({ who: "You", at: clockStr(), text });
    render();
  }
  if (form.dataset.form === "tess-ask") {
    const q = form.elements.q.value.trim();
    if (!q) return;
    state.tessLog.push({ who: "You", text: q });
    state.tessLog.push({ who: "Tess", text: `Got it — checked Org HQ, Chat, and ${state.apps.filter((a) => a.installed).length} installed apps. Ready when you want me to dispatch.` });
    render();
  }
});

/* Smooth window titlebar drag */
let drag = null;
root.addEventListener("pointerdown", (e) => {
  const bar = e.target.closest?.("[data-drag]");
  if (!bar || e.target.closest?.("button")) return;
  const id = bar.dataset.drag;
  const w = getWin(id);
  if (!w) return;
  if (w.layout !== "float") {
    w.layout = "float";
    w.x = Math.max(24, e.clientX - Math.round(w.w / 2));
    w.y = 24;
  }
  focusWin(id);
  drag = { id, startX: e.clientX, startY: e.clientY, origX: w.x, origY: w.y };
});
window.addEventListener("pointermove", (e) => {
  if (!drag) return;
  const w = getWin(drag.id);
  if (!w) return;
  w.x = Math.max(0, Math.min(window.innerWidth - 180, drag.origX + (e.clientX - drag.startX)));
  w.y = Math.max(0, Math.min(window.innerHeight - 120, drag.origY + (e.clientY - drag.startY)));
  const el = root.querySelector(`[data-win="${CSS.escape(drag.id)}"]`);
  if (el) { el.style.left = `${w.x}px`; el.style.top = `${w.y}px`; }
});
window.addEventListener("pointerup", () => { drag = null; });

/* Global keyboard shortcuts: Cmd/Ctrl+K for Spotlight, Cmd/Ctrl+, for Settings, Escape to close overlays */
window.addEventListener("keydown", (e) => {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    state.spotlight = !state.spotlight;
    state.spotQuery = "";
    state.popover = null;
    render();
  } else if ((e.metaKey || e.ctrlKey) && e.key === ",") {
    e.preventDefault();
    openApp("settings");
  } else if (e.key === "Escape") {
    if (state.spotlight) { state.spotlight = false; render(); }
    else if (state.popover) { state.popover = null; render(); }
  }
});

setInterval(() => {
  const el = document.getElementById("os-clock");
  if (el) el.textContent = clockStr();
}, 15000);

render();
