import { M, officeName } from "../data.js";
import { agentSetupFields } from "./teams.js";
import { searchResults } from "../shell/cmdk.js";
import { ARCHIVE_DAY_OPTIONS, CHAT_SEND_SHORTCUTS, CHAT_SURFACE_OPTIONS, FONT_OPTIONS, S, THEME_OPTIONS, getOrgName } from "../state.js";
import { agentSelection, availableModels, findRuntime } from "../model-setup-data.js";
import { agentSetupTabs, modelSetupPage } from "./model-setup.js";
import { SEP, av, crumbs, empty, esc, hdr, ic, pill, plural, presPill, seg } from "../ui.js";

const SET = [["general", "General", "cog"], ["agents", "Agents", "chip"], ["roles", "Roles", "id"], ["access", "Members and access", "key"], ["appearance", "Appearance", "adjustments"]];
const settingsPath = "#/settings";
const settingsSectionPath = (key) => key === "general" ? settingsPath : settingsPath + "/" + key;
function health(id) {
  const agent = M[id];
  if (agent.offboarded) return "Offboarded";
  if (agent.setup.needs) return "Needs setup: " + agent.setup.needs;
  const { runtimeId, modelId } = agentSelection(id);
  if (modelId && !availableModels(runtimeId, agent.setup.office).has(modelId)) return "Needs setup: no ready connection";
  return agent.paused ? "Paused" : "Ready";
}
const healthMark = (a) => { const h = health(a); const [icon, tone] = h === "Ready" ? ["check-circle", "green"] : (h === "Paused" || h === "Offboarded") ? ["pause", "gray"] : ["wrench", "amber"]; return pill(h, tone, icon); };
function settingsFrame(active, header, content, trail = []) {
  const breadcrumb = [["#/organization", "Organization"], [trail.length ? settingsPath : null, "Settings"], ...trail];
  return `<div class="settings">
    <div class="settings-header">${crumbs(breadcrumb)}${header}</div>
    <nav class="subnav" aria-label="Organization settings">${SET.map(([key, label, icon]) =>
      `<a href="${settingsSectionPath(key)}"${active === key ? ' aria-current="page"' : ""}>${ic(icon, "ic20")}${label}</a>`).join("")}</nav>
    <div class="settings-picker">
      <label for="settings-section">Settings section</label>
      <select class="field" id="settings-section">${SET.map(([key, label]) =>
        `<option value="${settingsSectionPath(key)}"${active === key ? " selected" : ""}>${label}</option>`).join("")}</select>
    </div>
    <div class="settings-body">${content}</div>
  </div>`;
}
function pageSettings(sec = "general", sub, item) {
  if (sec === "appearance") return pagePreferences();
  const label = SET.find(([key]) => key === sec)[1];
  const section = [settingsSectionPath(sec), label];
  let header = hdr(label, "Organization settings"), body;
  let trail = sec === "general" ? [] : [[null, label]];
  const agents = Object.keys(M).filter((k) => M[k].kind === "agent");
  if (sec === "general") body = `<form class="form" data-form="org-settings"><div><label for="o-name">Organization name</label><input class="field" id="o-name" name="name" value="${esc(getOrgName())}" required maxlength="80" aria-describedby="org-name-help"><p class="help" id="org-name-help">Shown in this prototype’s sidebar.</p></div>
    <div><label for="o-archive-days">Auto-archive closed tasks</label><select class="field" id="o-archive-days" name="archiveDays" aria-describedby="org-archive-help">${ARCHIVE_DAY_OPTIONS.map(([days, txt]) => `<option value="${days}"${S.archiveAfterDays === days ? " selected" : ""}>${esc(txt)}</option>`).join("")}</select><p class="help" id="org-archive-help">Closed tasks stay visible for recent context, then archive automatically across Work, Projects, Teams, and Agent Tasks. To inspect them, turn on “Show archived” in the list’s Display menu, or choose “Include archived” in a board’s Done history.</p></div>
    <div><label for="o-owner">Owner</label><input class="field" id="o-owner" value="You" disabled></div><div><label for="o-data">Data location</label><input class="field" id="o-data" value="This Mac · HQ office" disabled><p class="help">Change where things run in <a class="link" href="#/organization/offices">Offices</a>.</p></div>
    <div><button class="btn primary" type="submit">Save changes</button></div></form>`;
  else if (sec === "agents" && ["connections", "runtimes", "profiles"].includes(sub)) {
    const page = modelSetupPage(sub, item);
    if (!page) return notFound();
    ({ header, body } = page);
    trail = [section, ...page.trail];
  } else if (sec === "agents" && M[sub]?.kind === "agent") {
    const agent = M[sub];
    trail = [section, [null, agent.name]];
    header = hdr(agent.name, esc(agent.role) + " · Agent setup", `<a class="btn outline" href="#/members/${sub}/activity">${ic("bolt", "ic20")}Activity</a><a class="btn outline" href="#/members/${sub}">${ic("user", "ic20")}View profile</a>`);
    body = `<div class="section" style="padding-bottom:0">${healthMark(sub)} ${presPill(sub, true)}</div>` + agentSetupFields(sub);
  } else if (sec === "agents") {
    const needsSetup = agents.filter((id) => health(id).startsWith("Needs setup")).length;
    const paused = agents.filter((id) => health(id) === "Paused").length;
    header = hdr(label, [plural(agents.length, "agent", "agents"), needsSetup + " need setup", paused + " paused"].join(" · "), `<button class="btn outline" type="button" data-act="proto" data-v="Hire an agent">${ic("user-plus", "ic20")}Hire an agent</button>`);
    body = agentSetupTabs() + `<div class="only-wide" style="overflow-x:auto;margin-top:12px"><table class="tbl"><thead><tr><th scope="col">Agent</th><th scope="col">Runtime</th><th scope="col">Model</th><th scope="col">How it runs</th><th scope="col">Office</th><th scope="col">Health</th></tr></thead><tbody>${agents.map((a) => {
      const s = M[a].setup;
      const runtime = findRuntime(agentSelection(a).runtimeId);
      return `<tr><td><a class="nm" href="#/settings/agents/${a}">${av(a, 24)}${esc(M[a].name)}</a><span class="muted" style="display:block;font-size:12px;padding-left:34px">${esc(M[a].role)}</span></td><td>${esc(runtime?.name || s.runtime)}</td><td>${esc(s.model)}</td><td>${esc(s.how)}</td><td>${esc(officeName(s.office))}</td><td>${healthMark(a)}</td></tr>`;
    }).join("")}</tbody></table></div>
    <ul class="rows only-sm settings-rows" role="list" style="margin-top:8px">${agents.map((a) => {
      const s = M[a].setup, runtime = findRuntime(agentSelection(a).runtimeId);
      return `<li class="linked">${av(a, 32)}<div class="grow"><p class="rt"><a class="stretch" href="#/settings/agents/${a}">${esc(M[a].name)}</a><span class="sec">${esc(M[a].role)}</span></p><div class="meta"><span>${esc(runtime?.name || s.runtime)} · ${esc(s.model)}</span>${SEP}<span>${esc(s.how)}</span>${SEP}<span>${esc(officeName(s.office))}</span></div></div>${healthMark(a)}${ic("chev-right", "ic20 chev")}</li>`;
    }).join("")}</ul>`;
  } else {
    const [icon, description] = {
      roles: ["id", "Roles define what each agent does."],
      access: ["key", "Members and access manages who can use this organization."],
    }[sec];
    body = empty(icon, "Not available in this prototype", description);
  }
  return settingsFrame(sec, header, body, trail);
}
function pagePreferences() {
  const title = "Your preferences";
  const fontOpts = FONT_OPTIONS.map(([v, label]) => `<option value="${esc(v)}"${S.fontStyle === v ? " selected" : ""}>${esc(label)}</option>`).join("");
  return settingsFrame("appearance", hdr(title, ""), `<section class="section" aria-labelledby="h-theme"><div class="sec-h"><h2 id="h-theme">Appearance</h2></div>
    <div class="pref theme-pref">${seg("theme", THEME_OPTIONS, "Theme")}
      <div class="pref theme-contrast">
        <div><label class="lbl" for="pref-font-select">Typography</label><p class="muted help">Choose the typeface used across headings and body text.</p></div>
        <select class="field" id="pref-font-select" data-font-select>${fontOpts}</select>
      </div>
      <div class="pref theme-contrast">
        <div><p class="lbl" id="chat-surface-label">Chat background</p><p class="muted help">Keep Chat in crisp Light mode even when using a dark app theme.</p></div>
        <div class="seg" role="group" aria-labelledby="chat-surface-label">${CHAT_SURFACE_OPTIONS.map(([v, lbl]) => `<button type="button" style="white-space:nowrap" data-act="set" data-k="chatSurface" data-v="${v}" aria-pressed="${S.chatSurface === v}">${esc(lbl)}</button>`).join("")}</div>
      </div>
      ${S.theme === "cozy" ? `<div class="pref theme-contrast">
        <div><p class="lbl" id="cozy-contrast-label">AA Contrast</p><p class="muted help" id="cozy-contrast-help">Makes glass surfaces more opaque and text easier to read.</p></div>
        <button class="switch" type="button" role="switch" data-act="cozy-contrast" aria-checked="${S.cozyContrast}" aria-labelledby="cozy-contrast-label" aria-describedby="cozy-contrast-help"></button>
      </div>` : ""}
    </div></section>
    <section class="section" aria-labelledby="h-keys"><div class="sec-h"><h2 id="h-keys">Keyboard</h2></div>
    <div class="pref"><div><p class="lbl" id="sk-l">Single-key shortcuts</p><p class="muted" id="sk-d" style="font-size:13px">Outside text fields, N opens New task and / focuses Search. Press S for the sidebar or M for the Inbox menu, then type an item's first letter. Repeat the letter to select the next match.</p></div>
    <button class="switch" type="button" role="switch" aria-checked="${S.singleKey}" aria-labelledby="sk-l" aria-describedby="sk-d" data-act="single-key"></button></div>
    <div class="pref chat-send-pref">
      <div><label class="lbl" for="chat-send-shortcut">Chat send shortcut</label>
        <p class="muted" id="chat-send-shortcut-help">Enter adds a new line.</p></div>
      <select class="field" id="chat-send-shortcut" aria-describedby="chat-send-shortcut-help">
        ${Object.entries(CHAT_SEND_SHORTCUTS).map(([value, { label }]) =>
          `<option value="${value}"${S.chatSend === value ? " selected" : ""}>${label}</option>`).join("")}
      </select>
    </div></section>`, [[null, title]]);
}
function pageSearch(q) {
  const groups = q.trim() ? searchResults(q.trim(), Infinity) : [];
  const n = groups.reduce((a, g) => a + g[1].length, 0);
  return hdr("Search", q.trim() ? `${plural(n, "result", "results")} for “${esc(q.trim())}”` : "") +
    (n ? groups.map(([g, items]) => `<h2 class="grp-h">${esc(g)} <span class="muted">(${items.length})</span></h2><ul class="rows" role="list">${items.map((it) => `<li class="linked">${it.av ? av(it.av, 32) : ic(it.icon, "ic20 chev")}<div class="grow"><p class="rt"><a class="stretch" href="${esc(it.href)}">${esc(it.label)}</a></p><p class="meta">${esc(it.sub)}</p></div>${ic("chev-right", "ic20 chev")}</li>`).join("")}</ul>`).join("")
      : `<p class="empty-row">${q.trim() ? `Nothing matches “${esc(q.trim())}”.` : "Type in Search to find projects, work and members."}</p>`);
}
function notFound() { return hdr("Not found", "") + empty("question", "This page doesn't exist", "The link may be from an older version of the prototype."); }

export {
  SET,
  healthMark,
  notFound,
  pagePreferences,
  pageSearch,
  pageSettings,
};
