/* Chat conversation list: sections, "Find a conversation" filtering inside the list (so the narrow
   drawer stays the one overlay), and "New message" with a recipient picker. */
import { CH, M } from "../data.js";
import { S } from "../state.js";
import { av, esc, ic, isRemoteMember, kindWord, plural, presence, remoteTipAttr } from "../ui.js";
import { chatTitle, findConversations, isClosedDm, matchReason, openAsks, openDirectMessage, recipients, shownConversations } from "./chat-model.js";
import { closeButton, closeConversation, neighbourFocus } from "./chat-dm-close.js";
import { openNewChannel } from "./chat-channel-new.js";
import { viewLinks } from "./chat-views.js";

/* Agents' conversations are not listed here: the owner reads them from an agent's page ("Conversations with other
   agents"); a link to one still opens it in Chat, read-only. */
const GROUPS = [["channel", "Channels"], ["dm", "Direct messages"]];
const PRESENCE_WORD = { needs: "Waiting on you", withyou: "With you", working: "Working", paused: "Paused", available: "Available", asleep: "Asleep", offline: "Offline" };
const list = { q: "", findOpen: false, picker: false, to: "", focusAfter: "" };

/* "Needs you" is an amber bell count; unread is a dot plus bold name. Neither relies on the theme's badge style. */
const needsCount = (n, text = "waiting on you") => `<span class="chat-attn">${ic("bell", "ic14")}${n}<span class="sr-only"> ${text}</span></span>`;
const unreadDot = '<span class="chat-unread" aria-hidden="true"></span>';

function rowLead(ch) {
  if (ch.kind === "channel") return ic(ch.private ? "lock" : "hash", "ic16");
  return ch.kind === "dm" ? av(ch.with, 24) : ic("eye", "ic16");
}
/* A DM's presence word, under or beside the name; a row with requests shows its count instead. */
function rowWord(ch) {
  if (ch.kind !== "dm" || openAsks(ch).length) return "";
  const word = M[ch.with].kind === "person" ? "Person" : PRESENCE_WORD[presence(ch.with)];
  return word ? `<span class="chat-row-word">${word}</span>` : "";
}
/* The row's end: its last-active time, then two fixed slots (the request count, the unread dot), so dots and counts
   line up from row to row whichever of them a row has. */
function rowTrail(ch, unread) {
  const needs = openAsks(ch).length;
  return `<span class="chat-row-attn">${needs ? needsCount(needs) : ""}</span><span class="chat-row-dot">${unread ? unreadDot : ""}</span>`;
}
/* `why`: while finding, what matched when the name doesn't show it (a project, a task id, a message's words). */
/* A DM row (outside Find) carries its Close control after the link: a sibling, as a button cannot sit in a link. */
function chatLinkHtml(k, activeId, why = "", closable = false) {
  const ch = CH[k], unread = ch.unread && k !== activeId, close = closable && ch.kind === "dm" && !isClosedDm(k);
  const attrs = (k === activeId ? ' aria-current="page"' : "") + (unread ? ' class="is-unread"' : "");
  const nameTip = ch.kind === "dm" ? remoteTipAttr(ch.with) : "";
  const unreadText = unread ? `<span class="sr-only">, ${plural(ch.unread, "unread message", "unread messages")}</span>` : "";
  const remoteSr = ch.kind === "dm" && isRemoteMember(ch.with) ? `<span class="sr-only">, External hybrid harness</span>` : "";
  const reason = why ? `<span class="chat-row-why"><span class="sr-only">, </span>${esc(why)}</span>` : "";
  return `<li${close ? ' class="chat-dm-row"' : ""}><a href="#/chat/${k}"${attrs}>${rowLead(ch)}<span class="chat-row-main"><span class="chat-row-name"${nameTip}>${esc(ch.kind === "channel" ? ch.name : chatTitle(ch))}${reason}</span>${rowWord(ch)}</span>${remoteSr}${unreadText}${rowTrail(ch, unread)}</a>${close ? closeButton(k) : ""}</li>`;
}
/* Collapsible Channels and Direct messages sections, persisted per browser. */
const CHAT_SEC_STORE = "agentic-org.v6.chatSecClosed";
const sectionsClosed = new Set();
try {
  const saved = JSON.parse(localStorage.getItem(CHAT_SEC_STORE) || "[]");
  if (Array.isArray(saved)) saved.forEach((k) => { if (k === "channel" || k === "dm") sectionsClosed.add(k); });
} catch (e) {}
function saveSectionsClosed() {
  try { localStorage.setItem(CHAT_SEC_STORE, JSON.stringify([...sectionsClosed])); } catch (e) {}
}
function sectionCollapsedTrail(rows, activeId) {
  const needs = rows.reduce((sum, k) => sum + openAsks(CH[k]).length, 0);
  const unread = rows.some((k) => CH[k].unread && k !== activeId);
  return `${needs ? needsCount(needs) : ""}${unread ? unreadDot : ""}`;
}
/* Outside Find, both Channels and Direct messages collapse/expand; Channels also carries New channel. */
function groupHead(kind, label, q, open, rows, activeId) {
  if (q) return `<h2>${label}</h2>`;
  const trail = open ? "" : sectionCollapsedTrail(rows, activeId);
  const toggle = `<button class="chat-sec-toggle" type="button" data-act="chat-sec-fold" data-id="${kind}" aria-expanded="${open}" aria-controls="chat-sec-${kind}">${ic("chev-right", "ic14 chat-sec-chev")}<span>${label}</span>${trail ? `<span class="chat-sec-trail">${trail}</span>` : ""}</button>`;
  const add = kind === "channel" ? `<button class="btn ghost icon chat-group-add" type="button" data-act="chat-channel-new" aria-label="New channel" title="New channel">${ic("plus", "ic16")}</button>` : "";
  return `<div class="chat-group-head"><h2>${toggle}</h2>${add}</div>`;
}
/* A channel whose name extends another channel's name ("agentic-org-v1-tech" after "agentic-org-v1") nests under it,
   one level only (owner): its parent is the shortest channel name it extends. The parent row keeps its link and gets
   a fold toggle; children show the rest of their name. */
const foldsClosed = new Set();
function parentOf(k, rows) {
  const name = CH[k].name;
  const cands = rows.filter((x) => x !== k && name.startsWith(CH[x].name + "-"));
  return cands.sort((a, b) => CH[a].name.length - CH[b].name.length)[0] || null;
}
function channelTree(rows) {
  const parent = new Map(rows.map((k) => [k, parentOf(k, rows)]));
  return rows.filter((k) => !parent.get(k)).map((k) => ({ k, kids: rows.filter((x) => parent.get(x) === k) }));
}
function foldToggle(k, n, open) {
  return `<button class="btn ghost icon chat-fold" type="button" data-act="chat-fold" data-id="${esc(k)}" aria-expanded="${open}" aria-controls="chat-fold-${esc(k)}" aria-label="${open ? "Collapse" : "Expand"} ${n} channels under #${esc(CH[k].name)}">${ic("chev-right", "ic14")}</button>`;
}
function channelNode({ k, kids }, activeId) {
  if (!kids.length) return chatLinkHtml(k, activeId, "", true);
  const open = !foldsClosed.has(k) || kids.includes(activeId);
  const row = chatLinkHtml(k, activeId, "", true).replace(/^<li/, `<li class="chat-has-kids"`).replace(/<\/li>$/, `${foldToggle(k, kids.length, open)}</li>`);
  const pre = CH[k].name + "-";
  const list = open ? `<li class="chat-kids-wrap"><ul class="chat-kids" id="chat-fold-${esc(k)}">${kids.map((x) => chatLinkHtml(x, activeId, "", true).replace(`>${esc(CH[x].name)}<`, `>${esc(CH[x].name.slice(pre.length))}<`)).join("")}</ul></li>` : "";
  return row + list;
}
function groupHtml(kind, label, rows, activeId, q) {
  if (!rows.length) return "";
  const open = Boolean(q) || !sectionsClosed.has(kind);
  const head = groupHead(kind, label, q, open, rows, activeId);
  if (!open) return head;
  const html = kind === "channel" && !q ? channelTree(rows).map((n) => channelNode(n, activeId)).join("")
    : rows.map((k) => chatLinkHtml(k, activeId, q ? matchReason(CH[k], q) : "", !q)).join("");
  return `${head}<ul id="chat-sec-${kind}">${html}</ul>`;
}
function toggleSectionFold(root, kind) {
  if (sectionsClosed.has(kind)) sectionsClosed.delete(kind); else sectionsClosed.add(kind);
  saveSectionsClosed();
  root.querySelector("#chat-nav").innerHTML = navInner(root.dataset.ch);
  root.querySelector(`[data-act="chat-sec-fold"][data-id="${CSS.escape(kind)}"]`)?.focus();
  return "handled";
}
function toggleFold(root, id) {
  if (foldsClosed.has(id)) foldsClosed.delete(id); else foldsClosed.add(id);
  root.querySelector("#chat-nav").innerHTML = navInner(root.dataset.ch);
  root.querySelector(`[data-act="chat-fold"][data-id="${CSS.escape(id)}"]`)?.focus();
  return "handled";
}
function recipientButton(k, act = "chat-to") {
  return `<li><button class="chat-person" type="button" data-act="${act}" data-id="${esc(k)}">${av(k, 24)}<span class="chat-row-name"${remoteTipAttr(k)}>${esc(M[k].name)}</span><span class="chat-row-word">${esc(kindWord(k))}</span></button></li>`;
}
/* With no conversation match, people and agents matching the text can be messaged straight away. */
function noConversation(q) {
  const people = recipients(q).slice(0, 4);
  const start = people.length ? `<h2>Start a conversation</h2><ul>${people.map((k) => recipientButton(k)).join("")}</ul>` : "";
  return `<p class="chat-find-empty">No conversations match “${esc(list.q.trim())}”.</p>${start}`;
}
function navInner(activeId) {
  const q = list.q.trim().toLowerCase();
  const keys = q ? findConversations(q) : shownConversations();
  if (!keys.length) return noConversation(q);
  return (q ? "" : viewLinks(activeId)) + GROUPS.map(([kind, label]) => groupHtml(kind, label, keys.filter((k) => CH[k].kind === kind), activeId, q)).join("");
}
const findStatus = () => (list.q.trim() ? plural(findConversations(list.q.trim().toLowerCase()).length, "conversation", "conversations") : "");

function findHtml() {
  const expanded = list.findOpen || Boolean(list.q);
  if (!expanded) {
    return `<div class="chlist-tools">
      <div class="chat-rail-bar">
        <span class="chat-rail-title">Chat</span>
        <div class="chat-rail-acts">
          <button class="btn ghost icon chat-find-toggle" id="chat-find-toggle" type="button" data-act="chat-find-open" aria-label="Find a conversation" title="Find a conversation${S.singleKey ? " (#)" : ""}"${S.singleKey ? ' aria-keyshortcuts="#"' : ""}>${ic("search", "ic16")}</button>
          <button class="btn ghost icon chat-new" id="chat-new" type="button" data-act="chat-new" aria-label="New message" title="New message">${ic("compose", "ic16")}</button>
        </div>
      </div>
      <p class="sr-only" id="chat-find-status" role="status">${findStatus()}</p>
    </div>`;
  }
  return `<div class="chlist-tools">
      <div class="chat-find-row">
        <div class="chat-find">${ic("search", "ic16")}<label class="sr-only" for="chat-find">Find a conversation</label>
          <input class="field" id="chat-find" type="search" placeholder="Find…" title="Find a conversation${S.singleKey ? " (#)" : ""}" value="${esc(list.q)}" autocomplete="off" aria-controls="chat-nav" aria-describedby="chat-find-status"${S.singleKey ? ' aria-keyshortcuts="#"' : ""}>
          <button class="btn ghost icon chat-find-close" id="chat-find-close" type="button" data-act="chat-find-close" aria-label="Close find" title="Close find (Esc)">${ic("x", "ic14")}</button></div>
      </div>
      <p class="sr-only" id="chat-find-status" role="status">${findStatus()}</p>
    </div>`;
}
function pickerList() {
  const people = recipients(list.to.trim().toLowerCase());
  return people.length ? people.map((k) => recipientButton(k)).join("") : `<li class="chat-find-empty">No one matches “${esc(list.to.trim())}”.</li>`;
}
function pickerHtml() {
  return `<section class="chat-picker" id="chat-picker" aria-labelledby="chat-picker-title">
      <div class="chat-picker-head"><h2 id="chat-picker-title">New message</h2>
        <button class="btn ghost sm" type="button" data-act="chat-new-cancel">Cancel</button></div>
      <button class="chat-person chat-create-channel" type="button" data-act="chat-channel-new"><span class="chat-create-ic">${ic("hash", "ic16")}</span><span class="chat-row-name">Create a channel</span></button>
      <label class="chat-picker-to" for="chat-to">To</label>
      <input class="field" id="chat-to" type="search" placeholder="Name or role" value="${esc(list.to)}" autocomplete="off" aria-controls="chat-to-list">
      <ul id="chat-to-list" aria-label="People and agents">${pickerList()}</ul>
    </section>`;
}
function chatListHtml(id, open) {
  const dialog = open ? ' role="dialog" aria-modal="true" aria-labelledby="chat-list-title"' : "";
  const body = list.picker ? pickerHtml() : `${findHtml()}<nav id="chat-nav" aria-label="Conversations">${navInner(id)}</nav>`;
  return `<div class="chlist" id="chat-list"${dialog}>
      <div class="chlist-head"><h2 id="chat-list-title">Conversations</h2><button class="btn ghost icon" type="button" data-act="chat-list" data-id="${id}" aria-label="Close conversations">${ic("x", "ic20")}</button></div>
      ${body}
    </div>`;
}

/* ---------------------------------------------------------------- behaviour (delegated from the Chat root) */
function rerenderList(root, focusId) {
  const el = root.querySelector(".chlist");
  const open = root.classList.contains("list-open");
  el.outerHTML = chatListHtml(root.dataset.ch, open);
  document.getElementById(focusId)?.focus();
}
/* While the recipient picker is open, the message has no destination yet: the conversation behind it steps back
   (inert, its composer suspended) and the main pane says "Choose a recipient" until a choice or Cancel. */
function syncPicking(root) {
  const main = root.querySelector(".chmain");
  if (!main) return;
  const on = list.picker && Boolean(CH[root.dataset.ch]);
  root.classList.toggle("is-picking", on);
  main.querySelector(":scope > .chat-picking")?.remove();
  for (const el of main.children) el.inert = on;
  if (!on) return;
  const from = chatTitle(CH[root.dataset.ch]);
  main.insertAdjacentHTML("afterbegin", `<div class="chat-picking" role="status">
      <span class="chat-picking-ic">${ic("compose", "ic20")}</span>
      <h2 class="chat-picking-t">Choose a recipient</h2>
      <p class="chat-picking-p">Pick a person or agent under <b>To</b> to start a direct message. Messages to ${esc(from)} are paused until you choose or cancel.</p>
      <button class="btn ghost sm" type="button" data-act="chat-new-cancel">Cancel new message</button>
    </div>`);
}
function setFindOpen(root, on) {
  Object.assign(list, { findOpen: on, q: on ? list.q : "" });
  rerenderList(root, on ? "chat-find" : "chat-find-toggle");
  return "handled";
}
function setPicker(root, on) {
  Object.assign(list, { picker: on, findOpen: false, to: "" });
  rerenderList(root, on ? "chat-to" : "chat-new");
  syncPicking(root);
}
/* Opens the DM with the composer focused. When that DM is already open the hash would not change, so the
   caller closes the picker and drawer in place ("same-conversation"). */
function startMessage(root, who) {
  Object.assign(list, { picker: false, findOpen: false, to: "", q: "", focusAfter: "compose" });
  const hash = openDirectMessage(who);
  if (hash === "#/chat/" + root.dataset.ch) return "same-conversation";
  S.chatList = null;
  location.hash = hash;
  return "";
}
/* A new channel opens with its composer focused; the picker and drawer close. */
function openCreatedChannel(id) {
  Object.assign(list, { picker: false, findOpen: false, to: "", q: "", focusAfter: "compose" });
  S.chatList = null;
  location.hash = "#/chat/" + id;
}
const queueListFocus = (target) => { list.focusAfter = target; };
const LIST_CLICKS = {
  "chat-fold": (root, id) => toggleFold(root, id),
  "chat-sec-fold": (root, id) => toggleSectionFold(root, id),
  "chat-find-open": (root) => setFindOpen(root, true),
  "chat-find-close": (root) => setFindOpen(root, false),
  "chat-new": (root) => setPicker(root, true),
  "chat-channel-new": (_root, _id, t) => { openNewChannel(t, openCreatedChannel); return "handled"; },
  /* From a row (focus moves to the neighbouring row) or from the open DM's header menu (to the next conversation's
     heading). */
  "chat-dm-close": (_root, id, t) => { closeConversation(id, neighbourFocus(t), queueListFocus); return "handled"; },
  "chat-new-cancel": (root) => setPicker(root, false),
  "chat-to": (root, id) => startMessage(root, id),
};
/* Choosing any conversation closes the drawer. Choosing the one already open changes no URL, so the caller
   closes the drawer in place and focuses the conversation's heading ("same-conversation"). */
function chooseConversation(e, link) {
  list.q = "";
  list.findOpen = false;
  S.chatList = null;
  if (link.getAttribute("href") !== location.hash) return "";
  e.preventDefault();
  e.stopPropagation();
  return "same-conversation";
}
function onListClick(e, root) {
  const link = e.target.closest("#chat-nav a");
  if (link) return chooseConversation(e, link);
  const t = e.target.closest("[data-act]");
  const fn = t && LIST_CLICKS[t.dataset.act];
  return fn ? fn(root, t.dataset.id, t) : "";
}
function onListInput(e, root) {
  const t = e.target;
  if (t.id === "chat-find") {
    list.q = t.value;
    root.querySelector("#chat-nav").innerHTML = navInner(root.dataset.ch);
    root.querySelector("#chat-find-status").textContent = findStatus();
  } else if (t.id === "chat-to") {
    list.to = t.value;
    root.querySelector("#chat-to-list").innerHTML = pickerList();
  }
}
/* Escape clears the filter, then closes the picker; only an empty list field lets Escape close the drawer. */
function onListKeydown(e, root) {
  const t = e.target;
  if (e.key === "Escape" && t.id === "chat-to") { e.preventDefault(); e.stopPropagation(); setPicker(root, false); return; }
  if (e.key === "Escape" && t.id === "chat-find") {
    e.preventDefault();
    e.stopPropagation();
    if (list.q) { list.q = ""; rerenderList(root, "chat-find"); }
    else setFindOpen(root, false);
    return;
  }
  if (e.key === "Enter" && (t.id === "chat-find" || t.id === "chat-to")) {
    e.preventDefault();
    root.querySelector(t.id === "chat-find" ? "#chat-nav a, #chat-nav button" : "#chat-to-list button")?.click();
  }
}
/* After a navigation started here (picker, "#", New message command), the intended field takes focus. */
/* `focusAfter` is an id or a selector; a target the layout hides (a row of the closed drawer) falls back to the
   conversation's heading. */
function takeListFocus() {
  const want = list.focusAfter;
  list.focusAfter = "";
  const el = want ? document.getElementById(want) || document.querySelector(want) : null;
  const target = el && !el.getClientRects().length ? document.getElementById("ch-title") : el;
  target?.focus();
  return Boolean(target);
}
/* Prepares the list for the next render: the recipient picker, or the conversation filter. */
function prepareList(mode) {
  Object.assign(list, mode === "new" ? { picker: true, findOpen: false, to: "", focusAfter: "chat-to" } : { picker: false, findOpen: true, focusAfter: "chat-find" });
}

export {
  PRESENCE_WORD,
  chatListHtml,
  needsCount,
  onListClick,
  onListInput,
  onListKeydown,
  prepareList,
  queueListFocus,
  syncPicking,
  takeListFocus,
  unreadDot,
};
