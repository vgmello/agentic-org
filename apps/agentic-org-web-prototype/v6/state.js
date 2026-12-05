/* ---------------------------------------------------------------- state */
const S = { theme: "ocean", fontStyle: "inter", homeState: "filled", inboxKind: "all", inboxProj: "all", inboxTeam: "all", inboxQuery: "", inboxUrgent: false, inboxOrder: "priority", replying: null, replyMode: null, workLayout: "list", workBoardStages: "unified", workBoardAllDone: false, focusAfter: null,
  scopedWorkView: "all", scopedWorkLayout: "list", scopedWorkStatus: "all", scopedWorkProject: "all", scopedWorkTeam: "all", scopedWorkGroup: "status", scopedWorkSubgroup: "none", scopedWorkSort: "default", scopedWorkOrder: "asc",
  actView: "assembly", actProject: "all", actFilter: "all", actPanel: null,
  projectActView: "assembly", projectActFilter: "all", openRuns: {}, people: "all", thread: null, showArchived: false, answered: {}, lastRoute: null, consoleAgent: "ada",
  consoleScope: "all", consoleTools: false, agentFocusTools: false, agentNeedsIdx: {}, openTraces: {}, openKnow: {}, openIdeation: {}, v4Open: { "nav-favs": true, "nav-org": false }, favProjs: ["agency-v1", "look-feel"], navCollapsed: false, spotIdx: 0, askQ: "", askAns: null, briefLens: "today", briefView: "highlights", searchOpen: {}, projectQuery: "", pjDecision: null, calDate: null, calView: "week", calEvent: null, calPicker: false, calPickerMonth: null, navWorkspace: ["work", "chat", "activity", "insights", "projects"], briefExpanded: false, confirmDeny: null, briefCopied: false };
const ORG_NAME_STORE = "agentic-org.v6.organizationName";
let orgName = "Agentic Org";
try { orgName = localStorage.getItem(ORG_NAME_STORE)?.trim().slice(0, 80) || orgName; } catch (e) {}
function getOrgName() { return orgName; }
function setOrgName(next) { orgName = next; }
function showOrgName() {
  const logo = document.querySelector(".sidebar .logo"), name = logo.querySelector(".name");
  name.textContent = orgName;
  name.title = orgName;
  logo.title = `${orgName} home`;
  logo.setAttribute("aria-label", logo.title);
}
showOrgName();
const THEME_STORE = "agentic-org.v6.theme";
const COZY_CONTRAST_STORE = "agentic-org.v6.cozyContrast";
S.cozyContrast = false;
try { S.cozyContrast = localStorage.getItem(COZY_CONTRAST_STORE) === "1"; } catch (e) {}
const CHAT_SURFACE_STORE = "agentic-org.v6.chatSurface";
const CHAT_SURFACE_OPTIONS = [["auto", "Match theme"], ["light", "Light"]];
S.chatSurface = "auto";
try {
  const savedChatSurface = localStorage.getItem(CHAT_SURFACE_STORE);
  if (savedChatSurface === "light" || savedChatSurface === "auto") S.chatSurface = savedChatSurface;
} catch (e) {}
function saveChatSurface() {
  try { localStorage.setItem(CHAT_SURFACE_STORE, S.chatSurface === "light" ? "light" : "auto"); } catch (e) {}
}
const CHAT_DOCK_STORE = "agentic-org.v6.chatDock";
const CHAT_DOCK_CH_STORE = "agentic-org.v6.chatDockCh";
S.chatDock = false;
S.chatDockCh = "c-v1";
S.lastNonChatRoute = "#/home";
try { S.chatDock = localStorage.getItem(CHAT_DOCK_STORE) === "1"; } catch (e) {}
try {
  const savedDockCh = localStorage.getItem(CHAT_DOCK_CH_STORE);
  if (savedDockCh) S.chatDockCh = savedDockCh;
} catch (e) {}
function saveChatDock() {
  try {
    localStorage.setItem(CHAT_DOCK_STORE, S.chatDock ? "1" : "0");
    if (S.chatDockCh) localStorage.setItem(CHAT_DOCK_CH_STORE, S.chatDockCh);
  } catch (e) {}
}
const THEME_OPTIONS = [
  ["ocean", "Ocean"], ["classic", "Classic"], ["report", "Report"],
  ["report-dark", "Report Night"], ["graphite", "Graphite"], ["cozy", "Cozy Glass"]
];
const VALID_THEMES = new Set(THEME_OPTIONS.map(([value]) => value));
const normalizeTheme = (t) => (t === "light" ? "report" : t);
const urlTheme = normalizeTheme(new URLSearchParams(location.search).get("theme"));
if (VALID_THEMES.has(urlTheme)) {
  S.theme = urlTheme;
} else {
  try {
    const savedTheme = normalizeTheme(localStorage.getItem(THEME_STORE));
    if (VALID_THEMES.has(savedTheme)) S.theme = savedTheme;
  } catch (e) {}
}
function applyCozyContrast() {
  document.body.classList.toggle("a11y-mode", S.theme === "cozy" && S.cozyContrast);
}
function applyTheme(remember = false) {
  const t = VALID_THEMES.has(normalizeTheme(S.theme)) ? normalizeTheme(S.theme) : "ocean";
  S.theme = t;
  const isLight = t === "report";
  document.documentElement.dataset.theme = t;
  document.documentElement.classList.toggle("dark", !isLight);
  document.documentElement.classList.toggle("light", isLight);
  applyCozyContrast();
  if (!remember) return;
  try { localStorage.setItem(THEME_STORE, t); } catch (e) {}
  const url = new URL(location.href);
  if (url.searchParams.has("theme")) {
    url.searchParams.delete("theme");
    history.replaceState(history.state, "", url);
  }
}
applyTheme();
const NAV_WS_STORE = "agentic-org.v6.navWorkspace.v2";
const NAV_GROUPS_STORE = "agentic-org.v6.navGroups";
const PERSISTED_NAV_GROUPS = ["nav-org", "nav-favs", "nav-more"];
try { const saved = JSON.parse(localStorage.getItem(NAV_WS_STORE) || "null"); if (Array.isArray(saved)) S.navWorkspace = saved; } catch (e) {}
try { const favs = JSON.parse(localStorage.getItem("agentic-org.v6.favProjs") || "null"); if (Array.isArray(favs)) S.favProjs = favs.filter((x) => typeof x === "string"); } catch (e) {}
try {
  const groups = JSON.parse(localStorage.getItem(NAV_GROUPS_STORE) || "null");
  if (groups && typeof groups === "object") {
    for (const key of PERSISTED_NAV_GROUPS) if (typeof groups[key] === "boolean") S.v4Open[key] = groups[key];
  }
} catch (e) {}
function saveNavWorkspace() { try { localStorage.setItem(NAV_WS_STORE, JSON.stringify(S.navWorkspace)); } catch (e) {} }
function saveNavGroups() {
  const payload = Object.fromEntries(PERSISTED_NAV_GROUPS.filter((k) => typeof S.v4Open[k] === "boolean").map((k) => [k, S.v4Open[k]]));
  try { localStorage.setItem(NAV_GROUPS_STORE, JSON.stringify(payload)); } catch (e) {}
}
const FONT_STORE = "agentic-org.v6.fontStyle.v5";
const FONT_OPTIONS = [
  ["inter", "Inter"],
  ["manrope", "Manrope"],
];
const VALID_FONTS = new Set(FONT_OPTIONS.map(([value]) => value));
const urlFont = new URLSearchParams(location.search).get("font");
if (VALID_FONTS.has(urlFont)) {
  S.fontStyle = urlFont;
} else {
  try {
    const savedFont = localStorage.getItem(FONT_STORE);
    if (VALID_FONTS.has(savedFont)) S.fontStyle = savedFont;
  } catch (e) {}
}
function applyFontStyle(remember = false) {
  const f = VALID_FONTS.has(S.fontStyle) ? S.fontStyle : "inter";
  S.fontStyle = f;
  document.documentElement.dataset.font = f;
  if (!remember) return;
  try { localStorage.setItem(FONT_STORE, f); } catch (e) {}
  const url = new URL(location.href);
  if (url.searchParams.has("font")) {
    url.searchParams.delete("font");
    history.replaceState(history.state, "", url);
  }
}
applyFontStyle();
const INBOX_DIVIDERS_STORE = "agentic-org.v6.inboxDividers";
S.inboxDividers = false;
try { S.inboxDividers = localStorage.getItem(INBOX_DIVIDERS_STORE) === "1"; } catch (e) {}
document.documentElement.toggleAttribute("data-inbox-dividers", S.inboxDividers);
const WORK_DIVIDERS_STORE = "agentic-org.v6.workDividers";
const WORK_SUBTASKS_STORE = "agentic-org.v6.workSubtasks";
const WORK_ARCHIVED_STORE = "agentic-org.v6.workShowArchived";
const ARCHIVE_AFTER_DAYS_STORE = "agentic-org.v6.archiveAfterDays";
const ARCHIVE_DAY_OPTIONS = [
  [0, "Off (never auto-archive)"],
  [3, "3 days after closed"],
  [7, "7 days after closed"],
  [10, "10 days after closed"],
  [14, "14 days after closed"],
  [30, "30 days after closed"],
];
S.workDividers = false;
S.workSubtasks = true;
S.workShowArchived = false;
S.archiveAfterDays = 10;
try { S.workDividers = localStorage.getItem(WORK_DIVIDERS_STORE) === "1"; } catch (e) {}
try { S.workSubtasks = localStorage.getItem(WORK_SUBTASKS_STORE) !== "0"; } catch (e) {}
try { S.workShowArchived = sessionStorage.getItem(WORK_ARCHIVED_STORE) === "1"; } catch (e) {}
try {
  const rawDays = localStorage.getItem(ARCHIVE_AFTER_DAYS_STORE);
  if (rawDays !== null) {
    const savedDays = Number(rawDays);
    if (ARCHIVE_DAY_OPTIONS.some(([d]) => d === savedDays)) S.archiveAfterDays = savedDays;
  }
} catch (e) {}
document.documentElement.toggleAttribute("data-work-dividers", S.workDividers);
const ASSEMBLY_DIVIDERS_STORE = "agentic-org.v6.assemblyDividers";
S.assemblyDividers = false;
try { S.assemblyDividers = localStorage.getItem(ASSEMBLY_DIVIDERS_STORE) === "1"; } catch (e) {}
document.documentElement.toggleAttribute("data-assembly-dividers", S.assemblyDividers);
document.documentElement.toggleAttribute("data-hide-work-subtasks", !S.workSubtasks);
const NAV_PIN_STORE = "agentic-org.v6.navPinned";
S.navPinned = false;
S.navHover = false;
try { if (localStorage.getItem(NAV_PIN_STORE) === "1") S.navPinned = true; } catch (e) {}
function sidebarHasOpenMenu() {
  const m = document.getElementById("menu-acct");
  return !!(m && !m.hidden);
}
function applyNavCollapsed() {
  const sidebar = document.getElementById("sidebar");
  const kbdInside = !!(sidebar && document.activeElement && sidebar.contains(document.activeElement) && document.activeElement.matches(":focus-visible"));
  const collapsed = !S.navPinned && !S.navHover && !sidebarHasOpenMenu() && !kbdInside;
  S.navCollapsed = collapsed;
  document.body.classList.toggle("nav-collapsed", collapsed);
  const b = document.getElementById("nav-collapse-btn");
  if (b) {
    b.setAttribute("aria-pressed", String(!!S.navPinned));
    b.setAttribute("aria-label", S.navPinned ? "Auto-hide sidebar" : "Pin sidebar open");
    b.title = S.navPinned ? "Auto-hide sidebar" : "Pin sidebar open";
  }
}
function toggleNavPinned() {
  S.navPinned = !S.navPinned;
  if (!S.navPinned) S.navHover = false;
  try { localStorage.setItem(NAV_PIN_STORE, S.navPinned ? "1" : "0"); } catch (e) {}
  applyNavCollapsed();
  window.dispatchEvent(new Event("resize"));
}
const SR = { q: "", open: false, active: 0, flat: [] };
const KEYS_STORE = "agentic-org.singleKeyShortcuts";
const TESS_PILL_STORE = "agentic-org.v6.showTessPill";
function readSingleKey() { try { return localStorage.getItem(KEYS_STORE) !== "0"; } catch (e) { return true; } }
function writeSingleKey(on) { try { localStorage.setItem(KEYS_STORE, on ? "1" : "0"); } catch (e) {} }
S.singleKey = readSingleKey();
S.showTessPill = true;
try { S.showTessPill = localStorage.getItem(TESS_PILL_STORE) !== "0"; } catch (e) {}
const CHAT_SEND_STORE = "agentic-org.v6.chatSendShortcut";
const CHAT_SEND_SHORTCUTS = {
  either: { label: "Ctrl or Command + Enter", keys: "Control+Enter Meta+Enter" },
  control: { label: "Ctrl + Enter", keys: "Control+Enter" },
  command: { label: "Command + Enter", keys: "Meta+Enter" },
};
S.chatSend = "either";
try {
  const shortcut = localStorage.getItem(CHAT_SEND_STORE);
  if (Object.hasOwn(CHAT_SEND_SHORTCUTS, shortcut)) S.chatSend = shortcut;
} catch (e) {}
function applyShortcuts() {
  const on = S.singleKey, phone = !!(window.matchMedia && window.matchMedia("(max-width: 639px)").matches);
  document.body.classList.toggle("nokeys", !on);
  const q = document.getElementById("q"), nb = document.getElementById("new-btn");
  const nav = document.getElementById("nav");
  if (q) { if (on && !phone) q.setAttribute("aria-keyshortcuts", "/"); else q.removeAttribute("aria-keyshortcuts"); }
  if (nb) {
    if (on) { nb.setAttribute("aria-keyshortcuts", "N"); nb.dataset.tip = "New task · N"; nb.removeAttribute("title"); }
    else { nb.removeAttribute("aria-keyshortcuts"); delete nb.dataset.tip; nb.title = "New task"; }
  }
  const navBtn = document.getElementById("nav-collapse-btn");
  if (navBtn) {
    if (on) navBtn.dataset.tip = `${S.navPinned ? "Auto-hide sidebar" : "Pin sidebar"} · S`;
    else delete navBtn.dataset.tip;
  }
  if (on) nav.setAttribute("aria-keyshortcuts", "S"); else nav.removeAttribute("aria-keyshortcuts");
}
const inTextField = (el) => !!el && (["input", "textarea", "select"].includes((el.tagName || "").toLowerCase()) || !!el.isContentEditable);
const overlayOpen = () => !!(document.querySelector(".sheet, dialog[open]:not(.work-panel.is-docked), .menu:not([hidden]), .af-shell, #tess-panel.is-expanded:not([hidden])") || document.body.classList.contains("drawer"));
const qs = () => new URLSearchParams((location.hash.split("?")[1]) || "");

export {
  saveNavGroups,
  saveNavWorkspace,
  ARCHIVE_AFTER_DAYS_STORE,
  ARCHIVE_DAY_OPTIONS,
  ASSEMBLY_DIVIDERS_STORE,
  CHAT_SEND_SHORTCUTS,
  CHAT_SEND_STORE,
  CHAT_SURFACE_OPTIONS,
  CHAT_SURFACE_STORE,
  COZY_CONTRAST_STORE,
  FONT_OPTIONS,
  INBOX_DIVIDERS_STORE,
  ORG_NAME_STORE,
  S,
  SR,
  TESS_PILL_STORE,
  THEME_OPTIONS,
  WORK_ARCHIVED_STORE,
  WORK_DIVIDERS_STORE,
  WORK_SUBTASKS_STORE,
  applyCozyContrast,
  applyFontStyle,
  applyNavCollapsed,
  applyShortcuts,
  applyTheme,
  getOrgName,
  inTextField,
  overlayOpen,
  qs,
  saveChatDock,
  saveChatSurface,
  setOrgName,
  showOrgName,
  sidebarHasOpenMenu,
  toggleNavPinned,
  writeSingleKey,
};
