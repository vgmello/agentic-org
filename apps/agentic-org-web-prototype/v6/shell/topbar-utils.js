import {
  COMP,
  clearCompanionHistory,
  closeCompanion,
  dismissCompanionContext,
  handleCompanionEscape,
  handleCompanionInput,
  isCompanionModal,
  openCompanion,
  registerCompanionHooks,
  renderCompanion,
  sendCompanionMessage,
  syncCompanionRoute,
  toggleCompanion,
  toggleExpandCompanion,
} from "./companion.js";

/* ---------------------------------------------------------------- Inbox Notifications store + Tess coordination */

const CHAT_NOTIF_TTL_MS = 10 * 60 * 1000; /* 10-minute auto-expiry for transient grouped plain-chat notifications (TASK-437) */
const nowMs = Date.now();
const runningJobs = [];
const notifications = [
  /* Transient grouped plain-chat notifications (coalesced by conversationId, 10m TTL, cleared immediately on Chat read) */
  {
    id: "chat-grp:design",
    kind: "chat_group",
    conversationId: "design",
    conversationKind: "channel",
    channelName: "design",
    senderId: "emery",
    senderName: "Emery Park",
    count: 3,
    title: "3 new messages in #design",
    summary: "Emery Park: Draft 4.2 folds in Eden's presence set and the plainer empty-state copy.",
    messages: [
      { who: "avery", time: "09:20", text: "Picked up the contrast tokens from design system v2 for the sidebar." },
      { who: "maya", time: "09:31", text: "Reminder for Saturday's design polish walkthrough at 14:00." },
      { who: "emery", time: "09:48", text: "Draft 4.2 folds in Eden's presence set and the plainer empty-state copy." },
    ],
    time: "2m ago",
    latestAt: nowMs - 2 * 60 * 1000,
    expiresAt: nowMs + 8 * 60 * 1000,
    href: "#/chat/design",
    hrefLabel: "Open #design in Chat",
    icon: "hash",
    tone: "accent",
    source: "Chat · #design",
    read: false,
  },
  {
    id: "chat-grp:agency-v1-tech",
    kind: "chat_group",
    conversationId: "agency-v1-tech",
    conversationKind: "channel",
    channelName: "agentic-org-v1-tech",
    senderId: "jules",
    senderName: "Jules",
    count: 2,
    title: "2 new messages in #agentic-org-v1-tech",
    summary: "Jules: CSP gate suite needs a local permission to reach the gateway.",
    messages: [
      { who: "kai", time: "09:05", text: "Codec split 2a.3.2b is in review. The wire format stays versioned." },
      { who: "jules", time: "09:30", text: "CSP gate suite needs a local permission to reach the gateway." },
    ],
    time: "5m ago",
    latestAt: nowMs - 5 * 60 * 1000,
    expiresAt: nowMs + 5 * 60 * 1000,
    href: "#/chat/agency-v1-tech",
    hrefLabel: "Open #agentic-org-v1-tech in Chat",
    icon: "hash",
    tone: "accent",
    source: "Chat · #agentic-org-v1-tech",
    read: false,
  },
  {
    id: "chat-grp:dm-eden",
    kind: "chat_group",
    conversationId: "dm-eden",
    conversationKind: "dm",
    senderId: "eden",
    senderName: "Eden Lin",
    count: 2,
    title: "2 new messages from Eden Lin",
    summary: "Eden Lin: Shared the updated presence badges for Ocean and Report Light.",
    messages: [
      { who: "eden", time: "09:06", text: "Quick question below on the org chart." },
      { who: "eden", time: "09:11", text: "Shared the updated presence badges for Ocean and Report Light." },
    ],
    time: "8m ago",
    latestAt: nowMs - 8 * 60 * 1000,
    expiresAt: nowMs + 2 * 60 * 1000,
    href: "#/chat/dm-eden",
    hrefLabel: "Open DM with Eden Lin",
    icon: "chat",
    tone: "accent",
    source: "Direct message · Eden Lin",
    read: false,
  },
  /* Durable announcements & explicit notifications (never auto-expire after 10m) */
  {
    id: "n-ann-1",
    kind: "announcement",
    title: "Release freeze starts Friday 16:00 UTC",
    summary: "Only P0/P1 sign-offs and notarization fixes merge after freeze. Posted by Maya Chen.",
    time: "12m ago",
    expiresAt: null,
    href: "#/projects/agency-v1/releases",
    hrefLabel: "View v1.0 release plan",
    icon: "bell",
    tone: "warn",
    source: "Announcement · Operations",
    read: false,
  },
  {
    id: "n-1",
    kind: "explicit",
    title: "Kai finished T-A121",
    summary: "Sync lockfile race test passed on macOS.",
    time: "14m ago",
    expiresAt: null,
    href: "#/work?item=T-A121",
    hrefLabel: "Open T-A121 in Work",
    icon: "check-circle",
    tone: "ok",
    source: "Work · Agentic Org v1.0",
    read: false,
  },
  {
    id: "n-2",
    kind: "explicit",
    title: "412 CI checks green",
    summary: "v1.0 release pipeline passed with zero regressions.",
    time: "38m ago",
    expiresAt: null,
    href: "#/activity",
    hrefLabel: "Open Activity",
    icon: "signal",
    tone: "ok",
    source: "CI Pipeline · Agentic Org v1.0",
    read: false,
  },
  {
    id: "n-3",
    kind: "explicit",
    title: "HQ office synced",
    summary: "This Mac office heartbeats healthy · 7 agents active.",
    time: "1h ago",
    expiresAt: null,
    href: "#/organization/offices",
    hrefLabel: "Open Offices",
    icon: "office",
    tone: "accent",
    source: "Offices · HQ",
    read: true,
  },
  {
    id: "n-4",
    kind: "explicit",
    title: "Ada updated v1.0 release notes",
    summary: "Ready for review in Projects · Agentic Org v1.0.",
    time: "2h ago",
    expiresAt: null,
    href: "#/projects/agency-v1",
    hrefLabel: "Open Agentic Org v1.0",
    icon: "doc-check",
    tone: "accent",
    source: "Projects · Agentic Org v1.0",
    read: true,
  },
];

function pruneExpiredChatNotifications(now = Date.now()) {
  let removed = 0;
  for (let i = notifications.length - 1; i >= 0; i -= 1) {
    const n = notifications[i];
    if (n.kind === "chat_group" && typeof n.expiresAt === "number" && now >= n.expiresAt) {
      notifications.splice(i, 1);
      removed += 1;
    }
  }
  return removed;
}

function formatNotifTtl(n, now = Date.now()) {
  if (n.kind !== "chat_group" || typeof n.expiresAt !== "number") return "";
  const rem = n.expiresAt - now;
  if (rem <= 0) return "Expiring";
  const mins = Math.ceil(rem / 60000);
  return mins <= 1 ? "<1m left" : `${mins}m left`;
}

function recordChatNotification({ conversationId, conversationKind, channelName = "", senderId, senderName, preview, now = Date.now() }) {
  pruneExpiredChatNotifications(now);
  const id = `chat-grp:${conversationId}`;
  const idx = notifications.findIndex((n) => n.id === id);
  const existing = idx >= 0 ? notifications[idx] : null;
  const count = (existing?.count || 0) + 1;
  const msgWord = count === 1 ? "new message" : "new messages";
  const title = conversationKind === "dm" ? `${count} ${msgWord} from ${senderName}` : `${count} ${msgWord} in #${channelName}`;
  const messages = [...(existing?.messages || []), { who: senderId, time: "Just now", text: preview }].slice(-4);
  const entry = {
    id,
    kind: "chat_group",
    conversationId,
    conversationKind,
    channelName,
    senderId,
    senderName,
    count,
    title,
    summary: `${senderName}: ${preview}`,
    messages,
    time: "Just now",
    latestAt: now,
    expiresAt: now + CHAT_NOTIF_TTL_MS,
    href: `#/chat/${conversationId}`,
    hrefLabel: conversationKind === "dm" ? `Open DM with ${senderName}` : `Open #${channelName} in Chat`,
    icon: conversationKind === "dm" ? "chat" : "hash",
    tone: "accent",
    source: conversationKind === "dm" ? `Direct message · ${senderName}` : `Chat · #${channelName}`,
    read: false,
  };
  if (idx >= 0) notifications.splice(idx, 1);
  notifications.unshift(entry);
  notifChangeListener();
  return entry;
}

function clearChatNotification(conversationId) {
  const idx = notifications.findIndex((n) => n.kind === "chat_group" && n.conversationId === conversationId);
  if (idx < 0) return false;
  notifications.splice(idx, 1);
  notifChangeListener();
  return true;
}

function dismissNotification(id) {
  const idx = notifications.findIndex((n) => n.id === id);
  if (idx < 0) return false;
  notifications.splice(idx, 1);
  notifChangeListener();
  return true;
}

let notifChangeListener = () => {};

function registerNotifChangeListener(fn) {
  notifChangeListener = typeof fn === "function" ? fn : () => {};
}

function announceNotif(text) {
  const live = document.getElementById("notif-live");
  if (!live) return;
  live.textContent = "";
  requestAnimationFrame(() => { live.textContent = text; });
}

function unreadNotificationsCount() {
  pruneExpiredChatNotifications();
  return notifications.reduce((acc, n) => acc + (n.read ? 0 : 1), 0);
}

function getNotifications() {
  pruneExpiredChatNotifications();
  return notifications;
}

function getRunningJobs() {
  return runningJobs;
}

function activeTessJobs() {
  return runningJobs.filter((j) => j.source === "tess");
}

function markNotificationRead(id) {
  const item = notifications.find((n) => n.id === id);
  if (item && !item.read) {
    item.read = true;
    notifChangeListener();
  }
}

function toggleNotificationRead(id) {
  const item = notifications.find((n) => n.id === id);
  if (!item) return;
  item.read = !item.read;
  notifChangeListener();
}

function markAllNotificationsRead() {
  notifications.forEach((n) => { n.read = true; });
  notifChangeListener();
}

function clearReadNotifications() {
  for (let i = notifications.length - 1; i >= 0; i -= 1) {
    if (notifications[i].read) notifications.splice(i, 1);
  }
  notifChangeListener();
}

function startBackgroundJob({ id, title, step = "Tess refining & routing…", source = "tess" }) {
  const idx = runningJobs.findIndex((j) => j.id === id);
  const entry = { id, title, step, source, startedAt: Date.now() };
  if (idx >= 0) runningJobs[idx] = entry;
  else runningJobs.unshift(entry);
  syncTopbarUtils();
  notifChangeListener();
  announceNotif(`Started: ${title}`);
}

function finishBackgroundJob(id, { title, summary, href = "#/work", hrefLabel = "Open item", source = "Tess", icon = "check-circle", tone = "ok" }) {
  const idx = runningJobs.findIndex((j) => j.id === id);
  if (idx >= 0) runningJobs.splice(idx, 1);
  const entry = {
    id: `n-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
    title,
    summary,
    time: "Just now",
    href,
    hrefLabel,
    source,
    icon,
    tone,
    read: false,
  };
  notifications.unshift(entry);
  syncTopbarUtils();
  notifChangeListener();
  announceNotif(`Completed: ${title}`);
  return entry;
}

function syncTopbarUtils(r = null) {
  syncCompanionRoute(r);
}

registerCompanionHooks({
  activeJobs: activeTessJobs,
});

window.addEventListener("resize", () => {
  renderCompanion();
});

setInterval(() => {
  if (pruneExpiredChatNotifications() > 0) notifChangeListener();
}, 15000);

export {
  CHAT_NOTIF_TTL_MS,
  COMP,
  clearChatNotification,
  clearCompanionHistory,
  clearReadNotifications,
  closeCompanion,
  dismissCompanionContext,
  dismissNotification,
  finishBackgroundJob,
  formatNotifTtl,
  getNotifications,
  getRunningJobs,
  handleCompanionEscape,
  handleCompanionInput,
  isCompanionModal,
  markAllNotificationsRead,
  markNotificationRead,
  openCompanion as openTessPanel,
  pruneExpiredChatNotifications,
  recordChatNotification,
  registerNotifChangeListener,
  sendCompanionMessage as askTessInPanel,
  startBackgroundJob,
  syncTopbarUtils,
  toggleCompanion as toggleTessPanel,
  toggleExpandCompanion,
  toggleNotificationRead,
  unreadNotificationsCount,
};
