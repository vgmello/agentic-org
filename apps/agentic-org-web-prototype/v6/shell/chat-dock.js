/* Permanent right-hand Chat side tab: pinned from the Chat sidebar row, visible across every non-Chat page. */
import { CH } from "../data.js";
import { bindChatDock, chatSurfaceButton, dockComposerHtml, streamHtml } from "../pages/chat.js";
import { needsCount, unreadDot } from "../pages/chat-list.js";
import { DEFAULT_CHAT, chatTitle, openAsks, shownConversations } from "../pages/chat-model.js";
import { S, saveChatDock } from "../state.js";
import { av, esc, ic, toast } from "../ui.js";
import { route } from "./router.js";
import { renderNav } from "./sidebar.js";

function dockChannelId() {
  if (S.chatDockCh && CH[S.chatDockCh]) return S.chatDockCh;
  const shown = shownConversations();
  const fallback = CH[DEFAULT_CHAT] ? DEFAULT_CHAT : shown[0] || Object.keys(CH)[0];
  S.chatDockCh = fallback;
  return fallback;
}

function dockRowLead(ch) {
  if (ch.kind === "channel") return ic(ch.private ? "lock" : "hash", "ic14");
  if (ch.kind === "dm") return av(ch.with, 20);
  return ic("eye", "ic14");
}

function switcherGroupHtml(label, keys, activeId) {
  if (!keys.length) return "";
  const items = keys.map((k) => {
    const ch = CH[k];
    const needs = openAsks(ch).length;
    const unread = ch.unread && k !== activeId;
    const active = k === activeId;
    return `<button class="chat-dock-opt${active ? " is-cur" : ""}${unread ? " is-unread" : ""}" type="button" role="menuitemradio" aria-checked="${active}" data-act="chat-dock-ch" data-id="${esc(k)}">
      <span class="chat-dock-opt-lead">${dockRowLead(ch)}</span>
      <span class="chat-dock-opt-name">${esc(ch.kind === "channel" ? ch.name : chatTitle(ch))}</span>
      ${needs ? needsCount(needs) : ""}${unread ? unreadDot : ""}
    </button>`;
  }).join("");
  return `<div class="chat-dock-grp"><span class="chat-dock-grp-lbl">${esc(label)}</span>${items}</div>`;
}

function dockSwitcherHtml(id) {
  const ch = CH[id];
  const keys = shownConversations();
  const channels = keys.filter((k) => CH[k].kind === "channel");
  const dms = keys.filter((k) => CH[k].kind === "dm");
  const label = ch.kind === "channel" ? ch.name : chatTitle(ch);
  const needs = openAsks(ch).length;
  return `<div class="menu-wrap chat-dock-sw-wrap">
    <button class="chat-dock-sw" type="button" data-act="menu" data-id="chat-dock-switch" aria-haspopup="menu" aria-expanded="false" aria-controls="menu-chat-dock-switch" title="Switch conversation">
      <span class="chat-dock-sw-lead">${dockRowLead(ch)}</span>
      <span class="chat-dock-sw-title">${esc(label)}</span>
      ${needs ? needsCount(needs) : ""}
      ${ic("chev-down", "ic14 chat-dock-sw-chev")}
    </button>
    <div class="menu chat-dock-menu" id="menu-chat-dock-switch" role="menu" aria-label="Switch Chat conversation" hidden>
      ${switcherGroupHtml("Channels", channels, id)}
      ${switcherGroupHtml("Direct messages", dms, id)}
    </div>
  </div>`;
}

function renderChatDock(currentRoute = route()) {
  const dock = document.getElementById("chat-dock");
  if (!dock) return;
  const active = Boolean(S.chatDock && currentRoute[0] !== "chat");
  document.body.classList.toggle("has-chat-dock", active);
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
  dock.innerHTML = `<div class="chat is-dock" data-ch="${esc(id)}" data-chat-surface="${surface}">
    <header class="chhead chat-dock-head">
      ${dockSwitcherHtml(id)}
      <div class="chat-dock-acts">
        ${chatSurfaceButton()}
        <a class="btn ghost icon" href="#/chat/${esc(id)}" aria-label="Open full Chat" title="Open full Chat">${ic("open", "ic16")}</a>
        <button class="btn ghost icon" type="button" data-act="chat-dock-toggle" aria-label="Unpin Chat side tab" title="Unpin Chat side tab">${ic("x", "ic16")}</button>
      </div>
    </header>
    <section class="chmain" aria-label="${esc(title)} messages">
      <div class="msgs" aria-label="Messages" data-ch="${esc(id)}">${streamHtml(id)}</div>
      ${dockComposerHtml(id, title)}
    </section>
  </div>`;
  const root = dock.querySelector(".chat");
  bindChatDock(root);
  const stream = dock.querySelector(".msgs[data-ch]");
  if (stream) {
    if (sameCh && !wasAtBottom && prevScroll !== null) stream.scrollTop = prevScroll;
    else stream.scrollTop = stream.scrollHeight;
  }
}

function toggleChatDock() {
  const r = route();
  S.chatDock = !S.chatDock;
  saveChatDock();
  if (S.chatDock && r[0] === "chat") {
    const dest = S.lastNonChatRoute && !/^#\/?chat(\/|$)/.test(S.lastNonChatRoute) ? S.lastNonChatRoute : "#/home";
    location.hash = dest;
    toast("Chat pinned as a side tab on every page.", "check-circle");
    return;
  }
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

export {
  renderChatDock,
  selectChatDockChannel,
  toggleChatDock,
};
