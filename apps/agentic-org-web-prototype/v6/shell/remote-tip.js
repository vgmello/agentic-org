/* Accessible hover + keyboard-focus member card tooltip across the app.
   Triggers when hovering or focusing any member's name (carrying data-remote-tip="<id>").
   Shows member identity, role, status, team/projects/focus, and office or external-hybrid session details.
   Mounted once on document.body (position: fixed) so it never clips in rails or zoomed Org Chart canvases. */
import { M, OFFICES, P, TEAMS } from "../data.js";
import { PRES, esc, ic, isRemoteMember, kindWord, presence } from "../ui.js";

let tipEl = null, activeAnchor = null, showTimer = 0, hideTimer = 0, hadKeyboard = false, suppressUntil = 0;

function ensureTip() {
  if (tipEl?.isConnected) return tipEl;
  tipEl = document.createElement("div");
  tipEl.id = "remote-tip-pop";
  tipEl.className = "remote-tip";
  tipEl.setAttribute("role", "tooltip");
  tipEl.hidden = true;
  tipEl.addEventListener("pointerenter", () => clearTimeout(hideTimer));
  tipEl.addEventListener("pointerleave", () => scheduleHide());
  document.body.append(tipEl);
  return tipEl;
}

function allocatedProjects(id, m) {
  const teams = new Set(m.teams || []);
  const ids = Object.keys(P).filter((pid) => {
    const p = P[pid];
    return !p.archived && (p.lead === id || m.proj === pid || (p.teams || []).some((t) => teams.has(t)));
  });
  if (m.proj && ids.includes(m.proj)) {
    ids.splice(ids.indexOf(m.proj), 1);
    ids.unshift(m.proj);
  }
  return ids.map((pid) => P[pid].name);
}

function renderTipContent(id) {
  const m = M[id];
  if (!m) return "";
  const isRemote = isRemoteMember(id);
  const p = presence(id);
  const presInfo = m.kind === "agent" && p && PRES[p] ? PRES[p] : null;
  const teamNames = (m.teams || []).map((t) => TEAMS[t]?.name).filter(Boolean);
  const projNames = allocatedProjects(id, m);
  const mgrName = m.mgr && M[m.mgr] ? M[m.mgr].name : "";
  const statusBadge = presInfo
    ? `<span class="remote-tip-pres t-${presInfo.tone}">${esc(presInfo.label)}</span>`
    : "";
  const personStatusRow = !presInfo && m.last ? `<dt>Status</dt><dd>${esc(m.last)}</dd>` : "";

  let connSection = "";
  if (isRemote) {
    const ext = m.external_session;
    const leaseCls = ext.lease_state === "expiring" ? "is-warn" : ext.lease_state === "expired" ? "is-bad" : "is-ok";
    connSection = `<div class="remote-tip-ext">
      <div class="remote-tip-ext-hd">${ic("remote", "ic14")}<span>External hybrid</span></div>
      <dl class="remote-tip-dl">
        <dt>Harness</dt><dd>${esc(ext.harness)}</dd>
        <dt>Office</dt><dd>Connected to ${esc(ext.connected_office)}</dd>
        <dt>Lease</dt><dd><span class="remote-lease ${leaseCls}">${esc(ext.lease_detail)}</span></dd>
      </dl>
    </div>`;
  } else if (m.kind === "agent") {
    const officeName = m.setup?.office && OFFICES[m.setup.office] ? OFFICES[m.setup.office].name : "Unplaced";
    const modeLabel = m.builtin ? "Built-in agent" : "Office-managed";
    connSection = `<dl class="remote-tip-dl remote-tip-dl-sub">
      <dt>Office</dt><dd>${esc(officeName)}</dd>
      <dt>Mode</dt><dd>${esc(modeLabel)}</dd>
    </dl>`;
  }

  return `<div class="remote-tip-hd">
      <div class="remote-tip-who">
        <span class="remote-tip-title"><b>${esc(m.name)}</b><span class="remote-tip-kind">${esc(kindWord(id))}</span></span>
        ${m.role ? `<span class="remote-tip-role">${esc(m.role)}</span>` : ""}
      </div>
      ${statusBadge}
    </div>
    <dl class="remote-tip-dl">
      ${teamNames.length ? `<dt>${teamNames.length > 1 ? "Teams" : "Team"}</dt><dd>${esc(teamNames.join(", "))}</dd>` : ""}
      ${projNames.length ? `<dt>${projNames.length > 1 ? "Projects" : "Project"}</dt><dd>${esc(projNames.join(", "))}</dd>` : ""}
      ${m.task ? `<dt>Focus</dt><dd>${esc(m.task)}</dd>` : ""}
      ${mgrName ? `<dt>Reports to</dt><dd>${esc(mgrName)}</dd>` : ""}
      ${personStatusRow}
    </dl>${connSection}`;
}

function placeTip(anchor, el) {
  const r = anchor.getBoundingClientRect();
  const pad = 10, gap = 8;
  el.style.left = "0px";
  el.style.top = "0px";
  const tw = el.offsetWidth, th = el.offsetHeight;
  let left = r.left;
  if (left + tw > window.innerWidth - pad) left = window.innerWidth - tw - pad;
  left = Math.max(pad, left);
  let top = r.bottom + gap;
  if (top + th > window.innerHeight - pad && r.top - th - gap >= pad) top = r.top - th - gap;
  el.style.left = `${Math.round(left)}px`;
  el.style.top = `${Math.round(top)}px`;
}

function clearAria(anchor) {
  if (anchor && anchor.getAttribute("aria-describedby") === "remote-tip-pop") {
    anchor.removeAttribute("aria-describedby");
  }
}

function showTip(anchor, id) {
  if (!M[id]) return;
  clearTimeout(showTimer);
  clearTimeout(hideTimer);
  const el = ensureTip();
  if (activeAnchor && activeAnchor !== anchor) clearAria(activeAnchor);
  activeAnchor = anchor;
  el.innerHTML = renderTipContent(id);
  el.hidden = false;
  anchor.setAttribute("aria-describedby", el.id);
  placeTip(anchor, el);
}

function hideTip() {
  clearTimeout(showTimer);
  clearTimeout(hideTimer);
  if (tipEl) tipEl.hidden = true;
  clearAria(activeAnchor);
  activeAnchor = null;
}

function scheduleHide() {
  clearTimeout(showTimer);
  clearTimeout(hideTimer);
  hideTimer = setTimeout(hideTip, 120);
}

document.addEventListener("pointerover", (e) => {
  if (Date.now() < suppressUntil || document.body.classList.contains("agent-focus-open")) return;
  const trig = e.target.closest?.("[data-remote-tip]");
  if (!trig) return;
  clearTimeout(hideTimer);
  clearTimeout(showTimer);
  const id = trig.dataset.remoteTip;
  if (activeAnchor === trig && tipEl && !tipEl.hidden) return;
  showTimer = setTimeout(() => {
    if (Date.now() < suppressUntil || document.body.classList.contains("agent-focus-open")) return;
    showTip(trig, id);
  }, 120);
});

document.addEventListener("pointerout", (e) => {
  const trig = e.target.closest?.("[data-remote-tip]");
  if (!trig || trig.contains(e.relatedTarget)) return;
  clearTimeout(showTimer);
  if (trig === activeAnchor) scheduleHide();
});

document.addEventListener("focusin", (e) => {
  if (!hadKeyboard) return;
  const trig = e.target.closest?.("[data-remote-tip]");
  if (!trig || !e.target.matches?.(":focus-visible")) return;
  showTip(trig, trig.dataset.remoteTip);
});

document.addEventListener("pointerdown", () => {
  hadKeyboard = false;
  suppressUntil = Date.now() + 400;
  hideTip();
});

document.addEventListener("focusout", (e) => {
  if (!activeAnchor) return;
  if (e.target.closest?.("[data-remote-tip]")) hideTip();
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Tab" || e.key.startsWith("Arrow")) hadKeyboard = true;
  if (e.key === "Escape" && activeAnchor) {
    e.stopPropagation();
    hideTip();
  }
});

window.addEventListener("scroll", () => { if (activeAnchor) hideTip(); }, { capture: true, passive: true });
window.addEventListener("hashchange", () => { hadKeyboard = false; hideTip(); });
