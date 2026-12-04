/* Accessible hover + keyboard-focus tooltip for remote/external hybrid harness members (TASK-436).
   Mounted once on document.body (position: fixed) so it is never clipped by scrolling rails,
   overflow: hidden rows, or zoomed Org Chart canvases. */
import { M } from "../data.js";
import { PRES, esc, ic, isRemoteMember, presence } from "../ui.js";

let tipEl = null, activeAnchor = null, hideTimer = 0;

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

function renderTipContent(id) {
  const m = M[id];
  if (!m || !isRemoteMember(id)) return "";
  const ext = m.external_session;
  const p = presence(id);
  const presInfo = p && PRES[p] ? PRES[p] : { label: "Connected", tone: "green" };
  const leaseCls = ext.lease_state === "expiring" ? "is-warn" : ext.lease_state === "expired" ? "is-bad" : "is-ok";
  return `<div class="remote-tip-hd">
      <span class="remote-tip-title">${ic("remote", "ic14")}<b>External harness</b></span>
      <span class="remote-tip-pres t-${presInfo.tone}">${esc(presInfo.label)}</span>
    </div>
    <dl class="remote-tip-dl">
      <dt>Mode</dt><dd>External hybrid · ${esc(ext.harness)}</dd>
      <dt>Host</dt><dd>${esc(ext.host_label)}</dd>
      <dt>Workspace</dt><dd><code>${esc(ext.workspace_label)}</code></dd>
      <dt>Office</dt><dd>Connected to ${esc(ext.connected_office)}</dd>
      <dt>Lease</dt><dd><span class="remote-lease ${leaseCls}">${esc(ext.lease_detail)}</span></dd>
    </dl>`;
}

function placeTip(anchor, el) {
  const r = anchor.getBoundingClientRect();
  const pad = 10, gap = 8;
  el.style.left = "0px";
  el.style.top = "0px";
  const tw = el.offsetWidth, th = el.offsetHeight;
  let left = r.left + r.width / 2 - tw / 2;
  left = Math.max(pad, Math.min(window.innerWidth - tw - pad, left));
  let top = r.bottom + gap;
  if (top + th > window.innerHeight - pad && r.top - th - gap >= pad) top = r.top - th - gap;
  el.style.left = `${Math.round(left)}px`;
  el.style.top = `${Math.round(top)}px`;
}

function showTip(anchor, id) {
  if (!isRemoteMember(id)) return;
  clearTimeout(hideTimer);
  const el = ensureTip();
  if (activeAnchor && activeAnchor !== anchor) clearAria(activeAnchor);
  activeAnchor = anchor;
  el.innerHTML = renderTipContent(id);
  el.hidden = false;
  anchor.setAttribute("aria-describedby", el.id);
  if (anchor.matches("button[data-remote-tip]")) anchor.setAttribute("aria-expanded", "true");
  placeTip(anchor, el);
}

function clearAria(anchor) {
  if (!anchor) return;
  if (anchor.getAttribute("aria-describedby") === "remote-tip-pop") anchor.removeAttribute("aria-describedby");
  if (anchor.matches("button[data-remote-tip]")) anchor.setAttribute("aria-expanded", "false");
}

function hideTip() {
  clearTimeout(hideTimer);
  if (tipEl) tipEl.hidden = true;
  clearAria(activeAnchor);
  activeAnchor = null;
}

function scheduleHide() {
  clearTimeout(hideTimer);
  hideTimer = setTimeout(hideTip, 130);
}

document.addEventListener("pointerover", (e) => {
  const trig = e.target.closest?.("[data-remote-tip]");
  if (trig) showTip(trig, trig.dataset.remoteTip);
});

document.addEventListener("pointerout", (e) => {
  const trig = e.target.closest?.("[data-remote-tip]");
  if (trig && trig === activeAnchor && !trig.contains(e.relatedTarget)) scheduleHide();
});

document.addEventListener("focusin", (e) => {
  const trig = e.target.closest?.("[data-remote-tip]");
  if (trig) { showTip(trig, trig.dataset.remoteTip); return; }
  const row = e.target.closest?.("[data-remote-tip-row]");
  if (row) {
    const ind = row.querySelector("[data-remote-tip]") || row;
    showTip(ind, row.dataset.remoteTipRow);
  }
});

document.addEventListener("focusout", (e) => {
  if (!activeAnchor) return;
  const leaving = e.target.closest?.("[data-remote-tip], [data-remote-tip-row]");
  if (leaving) hideTip();
});

document.addEventListener("click", (e) => {
  const btn = e.target.closest?.("button[data-remote-tip]");
  if (btn) {
    e.preventDefault();
    e.stopPropagation();
    if (activeAnchor === btn && tipEl && !tipEl.hidden) hideTip();
    else showTip(btn, btn.dataset.remoteTip);
    return;
  }
  if (activeAnchor && tipEl && !tipEl.contains(e.target)) hideTip();
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && activeAnchor) {
    e.stopPropagation();
    hideTip();
  }
});

window.addEventListener("scroll", () => { if (activeAnchor) hideTip(); }, { capture: true, passive: true });
window.addEventListener("hashchange", hideTip);
