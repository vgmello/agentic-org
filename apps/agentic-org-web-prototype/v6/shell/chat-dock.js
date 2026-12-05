/* Permanent right-hand Chat side tab: pinned from the Chat sidebar row, visible across every non-Chat page. */
import { CH } from "../data.js";
import { bindChatDock, chatSurfaceButton, dockComposerHtml, streamHtml } from "../pages/chat.js";
import { syncPersonPanelMode } from "../pages/person-panel.js";
import { closeProcPanel, syncProcPanelMode } from "../pages/proc-panel.js";
import { syncWorkPanelMode } from "../pages/work.js";
import { needsCount, unreadDot } from "../pages/chat-list.js";
import { DEFAULT_CHAT, chatTitle, findConversations, openAsks, openDirectMessage, shownConversations } from "../pages/chat-model.js";
import { S, saveChatDock } from "../state.js";
import { esc, ic, toast } from "../ui.js";
import { route } from "./router.js";
import { renderNav } from "./sidebar.js";

const DOCK_W_STORE = "agentic-org.v6.chatDockW";
const DOCK_W_MIN = 360;
const DOCK_W_MAX = () => Math.min(760, Math.round(window.innerWidth * 0.55));
const clampDockW = (px) => Math.max(DOCK_W_MIN, Math.min(DOCK_W_MAX(), Math.round(px)));
function applySavedDockWidth() {
  try {
    const raw = Number(localStorage.getItem(DOCK_W_STORE));
    if (Number.isFinite(raw) && raw >= DOCK_W_MIN) {
      document.documentElement.style.setProperty("--chat-dock-w", `${clampDockW(raw)}px`);
      return;
    }
  } catch (e) {}
  document.documentElement.style.removeProperty("--chat-dock-w");
}
applySavedDockWidth();

function bindDockResize(dock) {
  const handle = dock.querySelector(".chat-dock-resize");
  if (!handle) return;
  handle.addEventListener("dblclick", () => {
    try { localStorage.removeItem(DOCK_W_STORE); } catch (e) {}
    document.documentElement.style.removeProperty("--chat-dock-w");
    window.dispatchEvent(new Event("resize"));
  });
  handle.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    handle.setPointerCapture(e.pointerId);
    document.body.classList.add("is-chat-dock-resizing");
    const onMove = (ev) => {
      const next = clampDockW(window.innerWidth - ev.clientX);
      document.documentElement.style.setProperty("--chat-dock-w", `${next}px`);
    };
    const onUp = (ev) => {
      document.body.classList.remove("is-chat-dock-resizing");
      handle.removeEventListener("pointermove", onMove);
      handle.removeEventListener("pointerup", onUp);
      handle.removeEventListener("pointercancel", onUp);
      const finalW = clampDockW(window.innerWidth - ev.clientX);
      try { localStorage.setItem(DOCK_W_STORE, String(finalW)); } catch (err) {}
      window.dispatchEvent(new Event("resize"));
    };
    handle.addEventListener("pointermove", onMove);
    handle.addEventListener("pointerup", onUp);
    handle.addEventListener("pointercancel", onUp);
  });
}

let focusDockCompose = false;

function syncAllSidePanels() {
  syncWorkPanelMode();
  syncProcPanelMode();
  syncPersonPanelMode();
}

function closeOpenWorkPanel() {
  const wp = document.getElementById("work-panel");
  if (!wp?.open) return false;
  wp.close();
  const [path, query = ""] = location.hash.split("?");
  const params = new URLSearchParams(query);
  if (params.has("item")) {
    params.delete("item");
    const next = params.toString();
    location.hash = next ? `${path}?${next}` : path;
    return true;
  }
  return false;
}

function dockChannelId() {
  if (S.chatDockCh && CH[S.chatDockCh]) return S.chatDockCh;
  const shown = shownConversations();
  const fallback = CH[DEFAULT_CHAT] ? DEFAULT_CHAT : shown[0] || Object.keys(CH)[0];
  S.chatDockCh = fallback;
  return fallback;
}

function dockRowLead(ch) {
  if (ch.kind === "channel") return ic(ch.private ? "lock" : "hash", "ic14");
  if (ch.kind === "a2a") return ic("eye", "ic14");
  return "";
}

function switcherGroupHtml(label, keys, activeId) {
  if (!keys.length) return "";
  const items = keys.map((k) => {
    const ch = CH[k];
    const needs = openAsks(ch).length;
    const unread = ch.unread && k !== activeId;
    const active = k === activeId;
    const lead = dockRowLead(ch);
    return `<button class="chat-dock-opt${active ? " is-cur" : ""}${unread ? " is-unread" : ""}" type="button" role="menuitemradio" aria-checked="${active}" data-act="chat-dock-ch" data-id="${esc(k)}">
      ${lead ? `<span class="chat-dock-opt-lead">${lead}</span>` : ""}
      <span class="chat-dock-opt-name">${esc(ch.kind === "channel" ? ch.name : chatTitle(ch))}</span>
      ${needs ? needsCount(needs) : ""}${unread ? unreadDot : ""}
    </button>`;
  }).join("");
  return `<div class="chat-dock-grp"><span class="chat-dock-grp-lbl">${esc(label)}</span>${items}</div>`;
}

function switcherListHtml(activeId, query = "") {
  const q = query.trim().toLowerCase();
  const keys = q ? findConversations(q) : shownConversations();
  const channels = keys.filter((k) => CH[k].kind === "channel");
  const dms = keys.filter((k) => CH[k].kind === "dm");
  if (!channels.length && !dms.length) {
    return `<p class="chat-dock-empty">No conversations match “${esc(query.trim())}”.</p>`;
  }
  return switcherGroupHtml("Channels", channels, activeId) + switcherGroupHtml("Direct messages", dms, activeId);
}

function dockSwitcherHtml(id) {
  const ch = CH[id];
  const label = ch.kind === "channel" ? ch.name : chatTitle(ch);
  const lead = dockRowLead(ch);
  const needs = openAsks(ch).length;
  return `<div class="menu-wrap chat-dock-sw-wrap">
    <button class="chat-dock-sw" type="button" data-act="menu" data-id="chat-dock-switch" aria-haspopup="menu" aria-expanded="false" aria-controls="menu-chat-dock-switch" title="Switch conversation">
      ${lead ? `<span class="chat-dock-sw-lead">${lead}</span>` : ""}
      <span class="chat-dock-sw-title">${esc(label)}</span>
      ${needs ? needsCount(needs) : ""}
      ${ic("chev-down", "ic14 chat-dock-sw-chev")}
    </button>
    <div class="menu chat-dock-menu" id="menu-chat-dock-switch" role="menu" aria-label="Switch Chat conversation" hidden>
      <div class="chat-dock-search">
        ${ic("search", "ic14")}
        <input id="chat-dock-find" type="search" placeholder="Find channel or person…" autocomplete="off" aria-label="Find channel or person">
      </div>
      <div class="chat-dock-sw-list" id="chat-dock-sw-list">${switcherListHtml(id)}</div>
    </div>
  </div>`;
}

function bindDockSwitcherSearch(dock, activeId) {
  const input = dock.querySelector("#chat-dock-find");
  const listEl = dock.querySelector("#chat-dock-sw-list");
  if (!input || !listEl) return;
  input.addEventListener("input", () => {
    listEl.innerHTML = switcherListHtml(activeId, input.value);
  });
}

function renderChatDock(currentRoute = route()) {
  const dock = document.getElementById("chat-dock");
  if (!dock) return;
  const active = Boolean(S.chatDock && currentRoute[0] !== "chat");
  document.body.classList.toggle("has-chat-dock", active);
  syncAllSidePanels();
  if (!active) {
    dock.hidden = true;
    dock.innerHTML = "";
    return;
  }
  const id = dockChannelId();
  const ch = CH[id];
  const prevStream = dock.querySelector(".msgs[data-ch]");
  const sameCh = prevStream?.dataset.ch === id;
  const prevScroll = sameCh ? prevStream.scrollTop : null;
  const wasAtBottom = sameCh && prevStream ? (prevStream.scrollHeight - prevStream.scrollTop - prevStream.clientHeight < 28) : true;
  const surface = S.chatSurface === "light" ? "light" : "auto";
  const title = chatTitle(ch);
  dock.hidden = false;
  dock.innerHTML = `<div class="chat-dock-resize" title="Drag to resize · Double-click to reset" aria-hidden="true"></div>
  <div class="chat is-dock" data-ch="${esc(id)}" data-chat-surface="${surface}">
    <header class="chhead chat-dock-head">
      ${dockSwitcherHtml(id)}
      <div class="chat-dock-acts">
        ${chatSurfaceButton()}
        <a class="btn ghost icon" href="#/chat/${esc(id)}" aria-label="Maximize to full Chat" title="Maximize to full Chat">${ic("maximize", "ic16")}</a>
        <button class="btn ghost icon" type="button" data-act="chat-dock-toggle" aria-label="Close Chat side tab" title="Close Chat side tab">${ic("x", "ic16")}</button>
      </div>
    </header>
    <section class="chmain" aria-label="${esc(title)} messages">
      <div class="msgs" aria-label="Messages" data-ch="${esc(id)}">${streamHtml(id)}</div>
      ${dockComposerHtml(id, title)}
    </section>
  </div>`;
  const root = dock.querySelector(".chat");
  bindDockResize(dock);
  bindDockSwitcherSearch(dock, id);
  bindChatDock(root);
  const stream = dock.querySelector(".msgs[data-ch]");
  if (stream) {
    if (sameCh && !wasAtBottom && prevScroll !== null) stream.scrollTop = prevScroll;
    else stream.scrollTop = stream.scrollHeight;
  }
  if (focusDockCompose) {
    focusDockCompose = false;
    document.getElementById("dock-compose")?.focus({ preventScroll: true });
  }
}

function minimizeChatToDock() {
  S.chatDock = true;
  saveChatDock();
  const dest = S.lastNonChatRoute && !/^#\/?chat(\/|$)/.test(S.lastNonChatRoute) ? S.lastNonChatRoute : "#/home";
  location.hash = dest;
}

function toggleChatDock() {
  const r = route();
  if (!S.chatDock && r[0] === "chat") {
    minimizeChatToDock();
    toast("Chat pinned as a side tab on every page.", "check-circle");
    return;
  }
  S.chatDock = !S.chatDock;
  saveChatDock();
  renderNav(r);
  renderChatDock(r);
  window.dispatchEvent(new Event("resize"));
  toast(S.chatDock ? "Chat pinned as a side tab on every page." : "Chat side tab unpinned.", "check-circle");
}

function selectChatDockChannel(id) {
  if (!id || !CH[id]) return;
  S.chatDockCh = id;
  saveChatDock();
  renderChatDock(route());
}

function openChatDockDm(memberId, src) {
  const hash = openDirectMessage(memberId, src);
  const r = route();
  if (r[0] === "chat") {
    location.hash = hash;
    return;
  }
  const chId = hash.replace(/^#\/?chat\//, "");
  S.chatDock = true;
  S.chatDockCh = chId;
  saveChatDock();
  focusDockCompose = true;
  /* On narrow viewports (< 1080px) where side-by-side doesn't fit, close modal side panels so Chat isn't covered. */
  if (!matchMedia("(min-width: 1080px)").matches) {
    closeProcPanel(false);
    if (closeOpenWorkPanel()) return;
  }
  renderNav(r);
  renderChatDock(r);
  window.dispatchEvent(new Event("resize"));
}

export {
  minimizeChatToDock,
  openChatDockDm,
  renderChatDock,
  selectChatDockChannel,
  toggleChatDock,
};
