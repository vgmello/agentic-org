/* Interactive window content renderers for each built-in, pre-installed, and catalog app in Agentic OS. */
import { EXTERNAL_AGENTS, NEEDS_YOU, OFFICES, esc, ic } from "./data.js";

function renderAppCatalog(state) {
  const cats = ["All", "Available", "Installed", "Engineering", "Operations", "Revenue", "Governance", "People"];
  const cat = state.catalogCat || "All";
  const list = state.apps
    .filter((a) => {
      if (a.category === "System") return false;
      if (cat === "All") return true;
      if (cat === "Available") return !a.installed;
      if (cat === "Installed") return a.installed;
      return a.category === cat;
    })
    /* Show installable apps first so users immediately see what they can add to Agentic OS */
    .sort((a, b) => Number(a.installed) - Number(b.installed));
  const installedCount = state.apps.filter((a) => a.installed && a.category !== "System").length;
  return `<div class="app-pad">
    <div style="display:flex;align-items:flex-end;justify-content:space-between;gap:12px;flex-wrap:wrap">
      <div>
        <h2 style="font-family:var(--font-display);font-size:19px;font-weight:700">App Catalog</h2>
        <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Install modular applications onto your Agentic OS surface. Every app declares its org capability grants before install.</p>
      </div>
      <span class="pill accent">${installedCount} workspace apps installed</span>
    </div>
    <div class="seg" role="tablist" aria-label="App categories">
      ${cats.map((c) => `<button type="button" data-act="catalog-cat" data-v="${esc(c)}" class="${cat === c ? "is-on" : ""}">${esc(c)}</button>`).join("")}
    </div>
    <div class="card-grid-2">
      ${list.map((a) => `<div class="card">
        <div style="display:flex;align-items:flex-start;justify-content:space-between;gap:10px">
          <div style="display:flex;align-items:center;gap:11px;min-width:0">
            <div class="app-squircle sm tint-${esc(a.tint)}">${ic(a.icon, "ic20")}</div>
            <div style="min-width:0">
              <div style="font-size:14px;font-weight:650;color:var(--os-ink);display:flex;align-items:center;gap:6px">
                ${esc(a.name)}
                ${a.system ? `<span class="pill">Core</span>` : `<span class="pill">${esc(a.category)}</span>`}
              </div>
              <div style="font-size:11.5px;color:var(--os-muted);margin-top:1px">${esc(a.publisher)} · v${esc(a.version)}</div>
            </div>
          </div>
          <div style="display:flex;gap:6px;flex:none">
            ${a.installed
              ? `<button class="btn outline sm" type="button" data-act="open-app" data-id="${esc(a.id)}">Open</button>${!a.system ? `<button class="btn ghost sm" type="button" data-act="uninstall-app" data-id="${esc(a.id)}">Remove</button>` : ""}`
              : `<button class="btn primary sm" type="button" data-act="install-app" data-id="${esc(a.id)}">${ic("plus", "ic14")}Install</button>`}
          </div>
        </div>
        <p style="font-size:12.5px;color:var(--os-ink-2);line-height:1.45">${esc(a.tagline)}</p>
        <div style="display:flex;flex-direction:column;gap:5px;margin-top:2px">
          <span style="font-size:11px;font-weight:600;color:var(--os-muted);text-transform:uppercase;letter-spacing:.04em">Capability Grants</span>
          <div class="perm-chips">${a.permissions.map((p) => `<span class="perm-chip">${esc(p)}</span>`).join("")}</div>
        </div>
        <div style="font-size:11.5px;color:var(--os-muted);margin-top:2px">Agents: <span style="color:var(--os-ink-2)">${esc(a.agents.join(", "))}</span></div>
      </div>`).join("")}
    </div>
  </div>`;
}

function renderSettings(state) {
  const tab = state.settingsTab || "desktop";
  const tabs = [
    ["desktop", "Desktop & Dock", "dockBottom"],
    ["apps", "Installed Apps", "store"],
    ["offices", "Offices & Runtimes", "server"],
    ["security", "Permissions & Trust", "shield"],
    ["budgets", "Budgets & Quotas", "finance"],
    ["focus", "Notifications & Focus", "bell"],
  ];

  let body = "";
  if (tab === "desktop") {
    body = `
      <div>
        <h2 style="font-family:var(--font-display);font-size:18px;font-weight:700">Desktop & Dock</h2>
        <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Configure how Agentic OS arranges your launcher, windows, and visual theme inside your host browser or desktop app.</p>
      </div>
      <div class="list-row">
        <div>
          <div class="list-row-t">Appearance theme</div>
          <div class="list-row-d">Shared token palette across the OS shell and every installed app.</div>
        </div>
        <div class="seg">
          ${[["graphite", "Graphite"], ["ocean", "Ocean"], ["report", "Report Light"]].map(([k, lbl]) =>
            `<button type="button" data-act="set-theme" data-v="${k}" class="${state.theme === k ? "is-on" : ""}">${lbl}</button>`
          ).join("")}
        </div>
      </div>
      <div class="list-row">
        <div>
          <div class="list-row-t">Launcher dock position</div>
          <div class="list-row-d">Compare macOS-style floating Bottom Dock against an Arc-style Left Rail Dock.</div>
        </div>
        <div class="seg">
          <button type="button" data-act="set-dock" data-v="bottom" class="${state.dock === "bottom" ? "is-on" : ""}">${ic("dockBottom", "ic14")}Bottom</button>
          <button type="button" data-act="set-dock" data-v="left" class="${state.dock === "left" ? "is-on" : ""}">${ic("dockLeft", "ic14")}Left Rail</button>
        </div>
      </div>
      <div class="list-row">
        <div>
          <div class="list-row-t">Live desktop widgets</div>
          <div class="list-row-d">Show Needs You, Fleet Heartbeat, and Delivery glanceables above the App Surface.</div>
        </div>
        <button type="button" class="toggle ${state.showWidgets ? "is-on" : ""}" data-act="toggle-widgets" aria-label="Toggle live desktop widgets"></button>
      </div>
      <div class="list-row">
        <div>
          <div class="list-row-t">Default window opening mode</div>
          <div class="list-row-d">Open apps as floating/tileable windows or full-bleed inside the stage below the status bar.</div>
        </div>
        <div class="seg">
          <button type="button" data-act="set-winmode" data-v="windowed" class="${state.winMode === "windowed" ? "is-on" : ""}">Windowed</button>
          <button type="button" data-act="set-winmode" data-v="maximized" class="${state.winMode === "maximized" ? "is-on" : ""}">Full Stage</button>
        </div>
      </div>`;
  } else if (tab === "apps") {
    const installed = state.apps.filter((a) => a.installed && a.category !== "System");
    body = `
      <div style="display:flex;align-items:center;justify-content:space-between;gap:12px">
        <div>
          <h2 style="font-family:var(--font-display);font-size:18px;font-weight:700">Installed Applications (${installed.length})</h2>
          <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Pin apps to the Dock, audit their org capability grants, or uninstall modular add-ons.</p>
        </div>
        <button class="btn primary sm" type="button" data-act="open-app" data-id="catalog">${ic("plus", "ic14")}Browse Catalog</button>
      </div>
      ${installed.map((a) => `<div class="list-row">
        <div class="list-row-l">
          <div class="app-squircle xs tint-${esc(a.tint)}">${ic(a.icon, "ic14")}</div>
          <div>
            <div class="list-row-t">${esc(a.name)} <span style="font-weight:400;color:var(--os-muted)">v${esc(a.version)}</span></div>
            <div class="list-row-d">${esc(a.permissions.join(" · "))}</div>
          </div>
        </div>
        <div style="display:flex;align-items:center;gap:6px">
          <button class="btn outline sm" type="button" data-act="toggle-pin" data-id="${esc(a.id)}">${a.pinned ? "Unpin Dock" : "Pin to Dock"}</button>
          ${a.system ? `<span class="pill">System</span>` : `<button class="btn danger sm" type="button" data-act="uninstall-app" data-id="${esc(a.id)}">Remove</button>`}
        </div>
      </div>`).join("")}`;
  } else if (tab === "offices") {
    body = `
      <div>
        <h2 style="font-family:var(--font-display);font-size:18px;font-weight:700">Offices & Runtimes</h2>
        <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Your organization's compute layer (replaces CPU/hardware settings). Offices host managed agents; external hybrids connect via leased CLI bindings.</p>
      </div>
      <div style="display:flex;flex-direction:column;gap:8px">
        ${OFFICES.map((o) => `<div class="list-row">
          <div class="list-row-l">
            <span class="status-dot ${o.status === "online" ? "ok" : "warn"}"></span>
            <div>
              <div class="list-row-t">${esc(o.name)} <span style="font-weight:400;color:var(--os-muted)">· ${esc(o.kind)}</span></div>
              <div class="list-row-d">${esc(o.load)} · ${o.agents} managed agents · ${esc(o.region)}</div>
            </div>
          </div>
          <span class="pill ${o.status === "online" ? "ok" : "warn"}">${o.status === "online" ? "Connected" : "Standby"}</span>
        </div>`).join("")}
      </div>
      <div style="font-size:12px;font-weight:600;text-transform:uppercase;letter-spacing:.05em;color:var(--os-muted);margin-top:4px">External Hybrid Harnesses</div>
      <div style="display:flex;flex-direction:column;gap:8px">
        ${EXTERNAL_AGENTS.map((a) => `<div class="list-row">
          <div class="list-row-l">
            ${ic("external", "ic16")}
            <div>
              <div class="list-row-t">${esc(a.name)} <span style="font-weight:400;color:var(--os-muted)">· ${esc(a.team)} · ${esc(a.project)}</span></div>
              <div class="list-row-d">External · ${esc(a.harness)} · Connected to ${esc(a.office)}</div>
            </div>
          </div>
          <span class="pill ${a.state}">${esc(a.lease)}</span>
        </div>`).join("")}
      </div>`;
  } else if (tab === "security") {
    body = `
      <div>
        <h2 style="font-family:var(--font-display);font-size:18px;font-weight:700">Permissions & Trust Boundaries</h2>
        <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Every installed app runs sandboxed to its declared org scopes; high-impact mutations route to your Inbox.</p>
      </div>
      <div class="list-row">
        <div><div class="list-row-t">Tier A mutations (releases, budget caps, new app installs)</div><div class="list-row-d">Always require explicit owner sign-off in Inbox or App Catalog.</div></div>
        <span class="pill ok">Enforced</span>
      </div>
      <div class="list-row">
        <div><div class="list-row-t">Third-party app sandboxing</div><div class="list-row-d">Apps can only call agent-os endpoints matching their approved capability grants.</div></div>
        <span class="pill ok">Fail-closed</span>
      </div>
      <div class="list-row">
        <div><div class="list-row-t">External hybrid lease expiry</div><div class="list-row-d">Require explicit renewal when an external agent session exceeds 60 minutes.</div></div>
        <span class="pill accent">60m TTL</span>
      </div>`;
  } else if (tab === "budgets") {
    body = `
      <div>
        <h2 style="font-family:var(--font-display);font-size:18px;font-weight:700">Budgets & Compute Runway</h2>
        <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Replaces battery/power controls in the top status bar with real organization token & runtime spend.</p>
      </div>
      <div class="card-grid-3">
        <div class="card"><span class="pop-sub">Monthly spend</span><span style="font-family:var(--font-display);font-size:22px;font-weight:700">$412</span><span class="pop-sub">34% of $1,200 cap</span></div>
        <div class="card"><span class="pop-sub">Daily burn rate</span><span style="font-family:var(--font-display);font-size:22px;font-weight:700">$28.40</span><span class="pop-sub">Projected $852 / mo</span></div>
        <div class="card"><span class="pop-sub">Active holds</span><span style="font-family:var(--font-display);font-size:22px;font-weight:700">1</span><span class="pop-sub">Jules (App team cap)</span></div>
      </div>`;
  } else {
    body = `
      <div>
        <h2 style="font-family:var(--font-display);font-size:18px;font-weight:700">Notifications & Focus</h2>
        <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Blocking decisions stay in Org HQ; durable FYIs (Announcements, explicit @mentions, alerts) live in Notifications. Plain chat stays strictly in Chat.</p>
      </div>
      <div class="list-row">
        <div><div class="list-row-t">Focus Mode (Do Not Disturb)</div><div class="list-row-d">Quiet non-blocking FYIs while keeping Tier A approvals visible in Org HQ.</div></div>
        <button type="button" class="toggle ${state.dnd ? "is-on" : ""}" data-act="toggle-dnd" aria-label="Toggle focus mode"></button>
      </div>
      <div class="list-row">
        <div><div class="list-row-t">Explicit channel @mentions</div><div class="list-row-d">Auto-clear from Notifications as soon as you read the message in Chat (no timer).</div></div>
        <span class="pill ok">Auto-clear</span>
      </div>`;
  }

  return `<div class="app-split">
    <nav class="app-sidebar" aria-label="OS Settings sections">
      ${tabs.map(([k, lbl, icon]) => `<button type="button" class="app-nav-btn ${tab === k ? "is-on" : ""}" data-act="settings-tab" data-v="${k}">${ic(icon, "ic16")}<span>${lbl}</span></button>`).join("")}
    </nav>
    <div class="app-main">${body}</div>
  </div>`;
}

function renderOrgHq(state) {
  const openAsks = NEEDS_YOU.filter((x) => !state.approvedIds.has(x.id));
  return `<div class="app-pad">
    <div style="display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap">
      <div>
        <h2 style="font-family:var(--font-display);font-size:19px;font-weight:700">Org HQ · Executive Brief</h2>
        <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Core Agentic Org operations running as a first-class window inside Agentic OS.</p>
      </div>
      <a class="btn outline sm" href="/v6" style="text-decoration:none">${ic("arrowUpRight", "ic14")}Open full v6 workspace</a>
    </div>
    <div class="card-grid-3">
      <div class="card"><span class="pop-sub">Needs you</span><span style="font-family:var(--font-display);font-size:22px;font-weight:700">${openAsks.length}</span><span class="pop-sub">Durable Inbox decisions</span></div>
      <div class="card"><span class="pop-sub">Active projects</span><span style="font-family:var(--font-display);font-size:22px;font-weight:700">3</span><span class="pop-sub">1 on track · 2 need sign-off</span></div>
      <div class="card"><span class="pop-sub">Agents running</span><span style="font-family:var(--font-display);font-size:22px;font-weight:700">8</span><span class="pop-sub">5 office · 3 external hybrid</span></div>
    </div>
    <div style="font-size:12px;font-weight:600;text-transform:uppercase;letter-spacing:.05em;color:var(--os-muted)">Waiting on your decision</div>
    <div style="display:flex;flex-direction:column;gap:8px">
      ${openAsks.length ? openAsks.map((item) => `<div class="list-row">
        <div>
          <div class="list-row-t">${esc(item.title)}</div>
          <div class="list-row-d">${esc(item.kind)} · from ${esc(item.from)} · ${esc(item.project)} · ${esc(item.age)} ago</div>
        </div>
        <button class="btn primary sm" type="button" data-act="approve-ask" data-id="${esc(item.id)}">${ic("check", "ic14")}Approve</button>
      </div>`).join("") : `<div class="card"><div class="list-row-t">All caught up</div><div class="list-row-d">No pending owner approvals in Org HQ.</div></div>`}
    </div>
  </div>`;
}

function renderChatApp(state) {
  const ch = state.chatChannel || "agentic-org-v1";
  const channels = [
    ["agentic-org-v1", "# agentic-org-v1", "2"],
    ["platform", "# platform", "1"],
    ["design", "# design", ""],
    ["dm-ada", "Ada · External", "1"],
    ["dm-rowan", "Rowan · External", ""],
  ];
  const msgs = state.chatMsgs[ch] || [];
  return `<div class="app-split">
    <nav class="app-sidebar" aria-label="Conversations">
      <div style="font-size:11px;font-weight:600;text-transform:uppercase;letter-spacing:.05em;color:var(--os-muted);padding:6px 10px">Channels & DMs</div>
      ${channels.map(([id, label, badge]) => `<button type="button" class="app-nav-btn ${ch === id ? "is-on" : ""}" data-act="chat-select" data-v="${id}" style="justify-content:space-between">
        <span>${esc(label)}</span>${badge ? `<span class="pill warn">${badge}</span>` : ""}
      </button>`).join("")}
    </nav>
    <div style="display:flex;flex-direction:column;min-height:0;flex:1">
      <div style="padding:12px 18px;border-bottom:1px solid var(--os-line);display:flex;align-items:center;justify-content:space-between;gap:12px">
        <strong style="font-size:14px;white-space:nowrap">${esc(channels.find((c) => c[0] === ch)?.[1] || ch)}</strong>
        <span class="pop-sub" style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">Split-view ready</span>
      </div>
      <div style="flex:1;overflow-y:auto;padding:16px 18px;display:flex;flex-direction:column;gap:12px">
        ${msgs.map((m) => `<div class="card" style="padding:10px 12px">
          <div style="display:flex;align-items:center;justify-content:space-between;font-size:12px">
            <strong>${esc(m.who)}</strong><span style="color:var(--os-muted)">${esc(m.at)}</span>
          </div>
          <p style="font-size:13px;color:var(--os-ink-2);line-height:1.45">${esc(m.text)}</p>
        </div>`).join("")}
      </div>
      <form data-form="chat-send" style="padding:10px 14px;border-top:1px solid var(--os-line);display:flex;gap:8px">
        <input name="text" placeholder="Message ${esc(ch)}…" autocomplete="off" style="flex:1;height:34px;padding-inline:12px;border-radius:var(--radius-sm);background:var(--os-surface-2);border:1px solid var(--os-line-2);outline:0">
        <button class="btn primary" type="submit">Send</button>
      </form>
    </div>
  </div>`;
}

function renderCodeApp() {
  return `<div class="app-pad">
    <div style="display:flex;align-items:center;justify-content:space-between">
      <div>
        <h2 style="font-family:var(--font-display);font-size:19px;font-weight:700">Code & Reviews</h2>
        <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Installed Engineering app · connected to Platform worktrees and reviewer gates.</p>
      </div>
      <span class="pill ok">All local checks green</span>
    </div>
    <div class="list-row">
      <div><div class="list-row-t">PR #418 · Split codec 2a.3.2b encoders & decoders</div><div class="list-row-d">Author: Kai · Reviewer: Tomas · Verdict: READY · T-A121</div></div>
      <span class="pill ok">READY</span>
    </div>
    <div class="list-row">
      <div><div class="list-row-t">PR #421 · Custody lock fix after satellite reconnect</div><div class="list-row-d">Author: Sage · Reviewer: Rowan · Waiting on owner ruling · T-A118</div></div>
      <span class="pill warn">Waiting</span>
    </div>
    <div class="list-row">
      <div><div class="list-row-t">Branch v1-poc · Full-height Chat rail + Agentic OS concept</div><div class="list-row-d">Author: Vega · Prototype smoke suite passing</div></div>
      <span class="pill accent">Prototype</span>
    </div>
  </div>`;
}

function renderPeopleApp() {
  return `<div class="app-pad">
    <div>
      <h2 style="font-family:var(--font-display);font-size:19px;font-weight:700">Org & People</h2>
      <p style="font-size:12.5px;color:var(--os-muted);margin-top:2px">Teams, directory, HR hiring, and external hybrid agent connections.</p>
    </div>
    <div style="display:flex;flex-direction:column;gap:8px">
      ${EXTERNAL_AGENTS.map((a) => `<div class="list-row">
        <div class="list-row-l">
          ${ic("external", "ic16")}
          <div>
            <div class="list-row-t">${esc(a.name)} <span style="font-weight:400;color:var(--os-muted)">· ${esc(a.role)}</span></div>
            <div class="list-row-d">Team: ${esc(a.team)} · Project: ${esc(a.project)} · External (${esc(a.harness)})</div>
          </div>
        </div>
        <span class="pill ${a.state}">${esc(a.lease)}</span>
      </div>`).join("")}
    </div>
  </div>`;
}

function renderGenericApp(app) {
  return `<div class="app-pad">
    <div style="display:flex;align-items:center;justify-content:space-between;gap:12px">
      <div style="display:flex;align-items:center;gap:12px">
        <div class="app-squircle sm tint-${esc(app.tint)}">${ic(app.icon, "ic20")}</div>
        <div>
          <h2 style="font-family:var(--font-display);font-size:19px;font-weight:700">${esc(app.name)}</h2>
          <p style="font-size:12.5px;color:var(--os-muted);margin-top:1px">${esc(app.tagline)}</p>
        </div>
      </div>
      <span class="pill accent">v${esc(app.version)} · ${esc(app.category)}</span>
    </div>
    <div class="card-grid-2">
      <div class="card">
        <span class="pop-sub">Assigned Agents</span>
        <div style="font-size:14px;font-weight:600">${esc(app.agents.join(", "))}</div>
        <p style="font-size:12px;color:var(--os-muted)">Connected directly through agent-os scoped credentials.</p>
      </div>
      <div class="card">
        <span class="pop-sub">Active Capability Grants</span>
        <div class="perm-chips">${app.permissions.map((p) => `<span class="perm-chip">${esc(p)}</span>`).join("")}</div>
      </div>
    </div>
    <div class="card">
      <div class="list-row-t">Live Modular App Surface</div>
      <p style="font-size:12.5px;color:var(--os-ink-2);line-height:1.5">This app runs inside Agentic OS's shared identity, permission, budget, and notification layer — inheriting your active theme, Spotlight search index, and Tess Chief of Staff context automatically.</p>
    </div>
  </div>`;
}

export function renderWindowBody(app, state) {
  if (app.id === "catalog") return renderAppCatalog(state);
  if (app.id === "settings") return renderSettings(state);
  if (app.id === "hq") return renderOrgHq(state);
  if (app.id === "chat") return renderChatApp(state);
  if (app.id === "code") return renderCodeApp();
  if (app.id === "people") return renderPeopleApp();
  return renderGenericApp(app);
}
