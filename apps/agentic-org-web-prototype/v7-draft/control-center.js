/* iPhone / iPadOS-inspired Control Center & Notification Center for v6.
   Shares the single durable FYI Notifications store (TASK-437) and v6 theme/font state. */
import { M } from "../data.js";
import { FONT_OPTIONS, S, THEME_OPTIONS, applyFontStyle, applyTheme } from "../state.js";
import {
  clearReadNotifications,
  dismissNotification,
  getNotifications,
  markAllNotificationsRead,
  markNotificationRead,
  openTessPanel,
  unreadNotificationsCount,
} from "./topbar-utils.js";
import { av, esc, ic, toast, unhandled } from "../ui.js";

const CC = {
  open: false,
  tab: "control", /* 'control' | 'notifications' */
  focusMode: false,
  fleetPaused: false,
  concurrencyCap: 12,
  offices: [
    { id: "hq", label: "HQ (EU)", on: true },
    { id: "studio", label: "Mac Studio", on: true },
    { id: "linux", label: "Linux Box", on: false },
  ],
};

function currentThemeLabel() {
  return THEME_OPTIONS.find(([v]) => v === S.theme)?.[1] || S.theme;
}
function currentFontLabel() {
  return FONT_OPTIONS.find(([v]) => v === S.fontStyle)?.[1] || S.fontStyle;
}

function syncControlCenterChrome() {
  const unread = unreadNotificationsCount();
  const badge = document.getElementById("cc-notif-badge");
  const notifBtn = document.getElementById("cc-notif-btn");
  const ctrlBtn = document.getElementById("cc-ctrl-btn");
  const ctrlDot = document.getElementById("cc-ctrl-dot");
  if (badge) {
    badge.textContent = String(unread);
    badge.hidden = unread === 0;
  }
  if (notifBtn) {
    notifBtn.setAttribute("aria-expanded", String(CC.open && CC.tab === "notifications"));
    notifBtn.setAttribute("aria-label", unread ? `Notifications, ${unread} unread FYIs` : "Notifications");
  }
  if (ctrlBtn) {
    ctrlBtn.setAttribute("aria-expanded", String(CC.open && CC.tab === "control"));
  }
  if (ctrlDot) {
    ctrlDot.classList.toggle("is-dnd", CC.focusMode || CC.fleetPaused);
  }
}

function renderControlTab() {
  const waiting = unhandled().length;
  const activeAgents = CC.fleetPaused ? 0 : 8;
  const externalWarn = Object.values(M).some((m) => m.external_session?.lease_state === "expiring");
  return `
    <div class="cc-bento-top">
      <section class="cc-tile" aria-label="Offices and External Hybrid Fleet">
        <div class="cc-quad">
          ${CC.offices.map((o) => `<button type="button" class="cc-orb-btn" data-cc-act="office-toggle" data-id="${esc(o.id)}" aria-pressed="${o.on}" title="${esc(o.label)}: ${o.on ? "Online" : "Standby"} (click to toggle)">
            <span class="cc-orb ${o.on ? "is-ok" : ""}">${ic("office", "ic18")}</span>
            <span class="cc-orb-lbl">${esc(o.label)}</span>
          </button>`).join("")}
          <button type="button" class="cc-orb-btn" data-cc-act="go" data-v="#/organization/offices" title="3 External hybrid sessions · 1 lease expiring in 6m">
            <span class="cc-orb is-accent">${ic("remote", "ic18")}${externalWarn ? '<span class="cc-orb-warn-dot" aria-hidden="true"></span>' : ""}</span>
            <span class="cc-orb-lbl">External (3)</span>
          </button>
        </div>
      </section>

      <section class="cc-tile cc-now" aria-label="Now Running Fleet">
        <div class="cc-now-top">
          <span class="cc-now-eyebrow">Now running</span>
          <span class="cc-now-pill ${CC.fleetPaused ? "is-paused" : ""}">${CC.fleetPaused ? "Paused" : `${activeAgents} active`}</span>
        </div>
        <div>
          <div class="cc-now-title">${CC.fleetPaused ? "Agent fleet paused" : "Kai · Split codec 2a.3.2b"}</div>
          <div class="cc-now-sub">${CC.fleetPaused ? "Scheduled runs & wakeups held" : "3 tasks in flight · HQ (EU)"}</div>
        </div>
        <div class="cc-now-controls">
          <button type="button" class="cc-now-btn" data-cc-act="fleet-toggle">
            ${ic(CC.fleetPaused ? "bolt" : "clock", "ic14")}<span>${CC.fleetPaused ? "Resume" : "Pause"}</span>
          </button>
          <button type="button" class="cc-now-btn" data-cc-act="go" data-v="#/activity" title="Open Activity">
            ${ic("signal", "ic14")}<span>Live</span>
          </button>
        </div>
      </section>
    </div>

    <button type="button" class="cc-focus-pill ${CC.focusMode ? "is-on" : ""}" data-cc-act="focus-toggle" aria-pressed="${CC.focusMode}">
      <span class="cc-focus-ic">${ic("bell", "ic18")}</span>
      <span>
        <div class="cc-focus-t">Focus Mode</div>
        <div class="cc-focus-d">${CC.focusMode ? "Non-blocking FYIs quieted · Tier A stays live" : "All durable FYIs & @mentions active"}</div>
      </span>
      <span class="cc-focus-state">${CC.focusMode ? "On" : "Off"}</span>
    </button>

    <div class="cc-quick-grid" role="group" aria-label="Quick controls">
      <button type="button" class="cc-sq" data-cc-act="cycle-theme" title="Switch appearance theme">
        ${ic("adjustments", "ic18")}
        <span class="cc-sq-lbl">Theme</span>
        <span class="cc-sq-sub">${esc(currentThemeLabel())}</span>
      </button>
      <button type="button" class="cc-sq" data-cc-act="cycle-font" title="Toggle Inter / Manrope typography">
        ${ic("doc-check", "ic18")}
        <span class="cc-sq-lbl">Type</span>
        <span class="cc-sq-sub">${esc(currentFontLabel())}</span>
      </button>
      <button type="button" class="cc-sq" data-cc-act="ask-tess" title="Open Tess Chief of Staff">
        ${ic("sparkle", "ic18")}
        <span class="cc-sq-lbl">Tess</span>
        <span class="cc-sq-sub">Chief of Staff</span>
      </button>
      <button type="button" class="cc-sq" data-cc-act="go" data-v="#/inbox" title="Open blocking Inbox decisions">
        ${ic("inbox", "ic18")}
        <span class="cc-sq-lbl">Inbox</span>
        <span class="cc-sq-sub">${waiting} waiting</span>
      </button>
    </div>

    <div class="cc-meter-stack">
      <div class="cc-meter">
        <div class="cc-meter-hd">
          <span>Agent concurrency cap</span>
          <span class="cc-meter-val">${activeAgents} / ${CC.concurrencyCap} slots</span>
        </div>
        <input class="cc-range" type="range" min="4" max="16" step="1" value="${CC.concurrencyCap}" data-cc-input="concurrency" aria-label="Agent concurrency cap">
      </div>

      <button type="button" class="cc-meter" data-cc-act="go" data-v="#/organization/budgets" style="border:0;text-align:left;cursor:pointer">
        <div class="cc-meter-hd">
          <span>Monthly budget runway</span>
          <span class="cc-meter-val">$412 / $1,200 · 34%</span>
        </div>
        <div class="cc-bar-track" aria-hidden="true"><div class="cc-bar-fill" style="width:34%"></div></div>
      </button>
    </div>
  `;
}

function renderNotifCard(n) {
  const kindTag = n.kind === "announcement"
    ? `<span class="notif-ann-badge">Announcement</span>`
    : n.kind === "mention"
      ? `<span class="notif-mention-badge">@Mention</span>`
      : "";
  const lead = n.kind === "mention" && n.senderId && M[n.senderId]
    ? av(n.senderId, 20)
    : `<span class="notif-row-ic tone-${esc(n.tone || "accent")}" aria-hidden="true">${ic(n.icon || "check-circle", "ic14")}</span>`;
  return `<div class="cc-nc-card ${n.read ? "" : "is-unread"}" data-cc-card="${esc(n.id)}">
    <a href="${esc(n.href || "#/inbox/notifications")}" data-cc-act="notif-open" data-id="${esc(n.id)}" style="text-decoration:none;color:inherit;display:flex;flex-direction:column;gap:4px">
      <div class="cc-nc-top">
        ${lead}
        <span class="cc-nc-src">${esc(n.source || "System")}</span>
        ${kindTag}
        <time class="cc-nc-time">${esc(n.time)}</time>
      </div>
      <div class="cc-nc-title">${esc(n.title)}</div>
      <div class="cc-nc-sum">${esc(n.summary)}</div>
    </a>
    <button type="button" class="cc-nc-dismiss" data-cc-act="notif-dismiss" data-id="${esc(n.id)}" aria-label="Dismiss notification" title="Dismiss">${ic("x", "ic14")}</button>
  </div>`;
}

function renderNotificationsTab() {
  const list = getNotifications();
  const unread = list.filter((n) => !n.read);
  const read = list.filter((n) => n.read);
  return `
    <div class="cc-nc-bar">
      <span class="cc-nc-note">Durable FYIs · Plain chat stays in Chat</span>
      <div class="cc-nc-acts">
        ${unread.length ? `<button type="button" class="btn ghost sm" data-cc-act="notif-mark-all">Read all</button>` : ""}
        ${read.length ? `<button type="button" class="btn ghost sm" data-cc-act="notif-clear-read">Clear read</button>` : ""}
      </div>
    </div>
    ${!list.length ? `<div class="cc-nc-empty">${ic("bell", "ic20")}<strong>All caught up</strong><span>Announcements, explicit @mentions, and system alerts appear here.</span></div>` : `
      <div class="cc-nc-list">
        ${unread.length ? `<div class="cc-nc-grp">Unread (${unread.length})</div>${unread.map(renderNotifCard).join("")}` : ""}
        ${read.length ? `<div class="cc-nc-grp">Earlier</div>${read.map(renderNotifCard).join("")}` : ""}
      </div>
    `}
    <div class="cc-nc-foot">
      <span class="cc-nc-note">${unhandled().length} blocking decisions in Inbox</span>
      <a class="btn ghost sm" href="#/inbox/notifications" data-cc-act="close-only">Open in Inbox</a>
    </div>
  `;
}

function renderControlCenter() {
  syncControlCenterChrome();
  const scrim = document.getElementById("cc-scrim");
  const sheet = document.getElementById("cc-sheet");
  if (!scrim || !sheet) return;
  scrim.hidden = !CC.open;
  sheet.hidden = !CC.open;
  if (!CC.open) return;

  const unread = unreadNotificationsCount();
  sheet.innerHTML = `
    <header class="cc-head">
      <div class="cc-seg" role="tablist" aria-label="Control Center and Notifications">
        <button type="button" class="cc-seg-btn" role="tab" aria-selected="${CC.tab === "control"}" data-cc-act="tab" data-v="control">
          ${ic("adjustments", "ic14")}<span>Control Center</span>
        </button>
        <button type="button" class="cc-seg-btn" role="tab" aria-selected="${CC.tab === "notifications"}" data-cc-act="tab" data-v="notifications">
          ${ic("bell", "ic14")}<span>Notifications</span>${unread ? `<span class="cc-seg-cnt">${unread}</span>` : ""}
        </button>
      </div>
      <button type="button" class="cc-close" data-cc-act="close" aria-label="Close panel" title="Close (Esc)">${ic("x", "ic16")}</button>
    </header>
    <div class="cc-body">
      ${CC.tab === "control" ? renderControlTab() : renderNotificationsTab()}
    </div>
  `;
}

function openControlCenter(tab = "control") {
  if (CC.open && CC.tab === tab) {
    closeControlCenter();
    return;
  }
  CC.open = true;
  CC.tab = tab;
  renderControlCenter();
}

function closeControlCenter() {
  if (!CC.open) return;
  CC.open = false;
  renderControlCenter();
}

function mountControlCenter() {
  document.addEventListener("click", (e) => {
    const trigger = e.target.closest?.("[data-cc-open]");
    if (trigger) {
      e.preventDefault();
      openControlCenter(trigger.dataset.ccOpen);
      return;
    }
    if (e.target.id === "cc-scrim") {
      closeControlCenter();
      return;
    }
    const actEl = e.target.closest?.("[data-cc-act]");
    if (!actEl) return;
    const { ccAct: act, id, v } = actEl.dataset;
    if (act === "close") { closeControlCenter(); return; }
    if (act === "close-only") { closeControlCenter(); return; }
    if (act === "tab") { CC.tab = v === "notifications" ? "notifications" : "control"; renderControlCenter(); return; }
    if (act === "office-toggle") {
      const o = CC.offices.find((x) => x.id === id);
      if (o) {
        o.on = !o.on;
        toast(`${o.label} ${o.on ? "connected" : "put in standby"}`);
        renderControlCenter();
      }
      return;
    }
    if (act === "fleet-toggle") {
      CC.fleetPaused = !CC.fleetPaused;
      toast(CC.fleetPaused ? "Agent fleet paused" : "Agent fleet resumed");
      renderControlCenter();
      return;
    }
    if (act === "focus-toggle") {
      CC.focusMode = !CC.focusMode;
      toast(CC.focusMode ? "Focus Mode on — non-blocking FYIs quieted" : "Focus Mode off");
      renderControlCenter();
      return;
    }
    if (act === "cycle-theme") {
      const idx = THEME_OPTIONS.findIndex(([k]) => k === S.theme);
      S.theme = THEME_OPTIONS[(idx + 1) % THEME_OPTIONS.length][0];
      applyTheme(true);
      toast(`Theme: ${currentThemeLabel()}`);
      renderControlCenter();
      return;
    }
    if (act === "cycle-font") {
      const idx = FONT_OPTIONS.findIndex(([k]) => k === S.fontStyle);
      S.fontStyle = FONT_OPTIONS[(idx + 1) % FONT_OPTIONS.length][0];
      applyFontStyle(true);
      toast(`Typography: ${currentFontLabel()}`);
      renderControlCenter();
      return;
    }
    if (act === "ask-tess") {
      closeControlCenter();
      openTessPanel();
      return;
    }
    if (act === "go") {
      closeControlCenter();
      if (v) location.hash = v;
      return;
    }
    if (act === "notif-open") {
      markNotificationRead(id);
      closeControlCenter();
      return;
    }
    if (act === "notif-dismiss") {
      e.preventDefault();
      e.stopPropagation();
      dismissNotification(id);
      renderControlCenter();
      return;
    }
    if (act === "notif-mark-all") {
      markAllNotificationsRead();
      renderControlCenter();
      return;
    }
    if (act === "notif-clear-read") {
      clearReadNotifications();
      renderControlCenter();
      return;
    }
  });

  document.addEventListener("input", (e) => {
    if (e.target.dataset?.ccInput === "concurrency") {
      CC.concurrencyCap = Number(e.target.value) || 12;
      renderControlCenter();
    }
  });

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && CC.open) {
      e.stopPropagation();
      closeControlCenter();
    } else if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === "c") {
      e.preventDefault();
      openControlCenter("control");
    } else if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === "n") {
      e.preventDefault();
      openControlCenter("notifications");
    }
  });

  syncControlCenterChrome();
}

export { mountControlCenter, openControlCenter, renderControlCenter, syncControlCenterChrome };
