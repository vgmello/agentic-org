/* Organization › Development processes: Concept A Catalogue Cards + Full-Width Package Explorer
   with 4-stage horizontal Swiss stepper, Roles & Skills split panes, and starting folders. */
import { P } from "../data.js";
import { DEV_PROCESSES, copyDevProcess, getDevProcess, projectsFollowing } from "../devproc-data.js";
import { closeSheet, openDialog, setSheetReturn } from "../shell/dialogs.js";
import { render } from "../shell/router.js";
import { S, qs } from "../state.js";
import { esc, hdr, ic, pill, toast } from "../ui.js";

Object.assign(S, { devView: "current", devOpenId: null, devExpTab: "overview", devRoleKey: null, devSkillKey: null });
const VIEWS = [["current", "Current"], ["draft", "Drafts"], ["deprecated", "Deprecated"]];
const ordered = () => [...DEV_PROCESSES].sort((a, b) => (a.origin === b.origin ? 0 : a.origin === "built_in" ? -1 : 1));
const statusPill = (d) => (d.status === "current" ? pill("Current", "green", "check-circle") : d.status === "draft" ? pill("Draft", "gray", "pencil") : pill("Deprecated", "outline", "archive"));

function renderExplorer(d) {
  const curRole = d.roles.find((r) => r.key === S.devRoleKey) || d.roles[0];
  const curSkill = d.skills.find((s) => s.key === S.devSkillKey) || d.skills[0];
  let pane = "";

  if (S.devExpTab === "overview") {
    pane = `<div class="kw-dev-canvas">
      <p class="kw-dev-summary">${esc(d.summary)}</p>
      <div class="kw-grp-label" style="padding-inline:0">Workflow stages (${d.stages.length})</div>
      <div class="kw-stepper">
        ${d.stages.map((s, idx) => `<div class="kw-step-card">
          <div class="kw-step-hd"><span class="kw-step-num num">${idx + 1}</span>${idx < d.stages.length - 1 ? `<span class="kw-step-line" aria-hidden="true"></span>` : ""}</div>
          <h4>${esc(s.title)}</h4>
          <p>${esc(s.summary)}</p>
          <div class="kw-step-lead">Lead: <b>${esc(d.roles.find((r) => r.key === s.lead)?.name || "Anyone")}</b></div>
        </div>`).join("")}
      </div>
      <div class="kw-dev-grid2">
        <div class="kw-card">
          <div class="kw-insp-h">Top-level doc folders</div>
          ${d.folders.map(([p, t]) => `<div class="kw-folder-spec"><b>${esc(t)}</b> <code>docs/${esc(p)}/</code></div>`).join("")}
        </div>
        <div class="kw-card">
          <div class="kw-insp-h">Projects following</div>
          <div class="kw-applies-list">${projectsFollowing(d.id).length
            ? projectsFollowing(d.id).map((pid) => `<a class="kw-badge is-accent" href="#/projects/${esc(pid)}/docs">${esc(P[pid].name)}</a>`).join("")
            : `<span class="kw-insp-note">No projects yet</span>`}</div>
        </div>
      </div>
    </div>`;
  } else if (S.devExpTab === "roles") {
    pane = `<div class="kw-workspace kw-rules-split">
      <aside class="kw-tree-pane">
        <div class="kw-grp-label">Declared roles (${d.roles.length})</div>
        ${d.roles.map((r) => `<button class="kw-rule-row${curRole.key === r.key ? " is-active" : ""}" type="button" data-dev-act="sel-role" data-id="${esc(r.key)}">
          <div class="kw-rule-top"><span class="kw-rule-title"><span>${esc(r.name)}</span></span>${r.seed ? `<span class="kw-badge is-ok">Seed</span>` : ""}</div>
          <div class="kw-rule-sum"><code>${esc(r.key)}</code></div>
        </button>`).join("")}
      </aside>
      <div class="kw-canvas-col"><div class="kw-canvas-scroll"><div class="kw-doc-max">
        <h2 class="kw-rule-heading">${esc(curRole.name)}</h2>
        <p class="kw-rule-meta"><code>roles/${esc(curRole.key)}.md</code>${curRole.hats?.length ? ` · Covers: ${esc(curRole.hats.join(", "))}` : ""}</p>
        <p class="kw-dev-summary">${curRole.seed ? "Seed role created automatically when a project adopts this development process." : "Optional specialist role staffed as project scope grows."}</p>
      </div></div></div>
    </div>`;
  } else {
    pane = `<div class="kw-workspace kw-rules-split">
      <aside class="kw-tree-pane">
        <div class="kw-grp-label">Bundled skills (${d.skills.length})</div>
        ${d.skills.map((s) => `<button class="kw-rule-row${curSkill?.key === s.key ? " is-active" : ""}" type="button" data-dev-act="sel-skill" data-id="${esc(s.key)}">
          <div class="kw-rule-top"><span class="kw-rule-title"><span>${esc(s.title)}</span></span></div>
          <div class="kw-rule-sum">${esc(s.description)}</div>
        </button>`).join("")}
      </aside>
      <div class="kw-canvas-col"><div class="kw-canvas-scroll"><div class="kw-doc-max">
        ${curSkill ? `<h2 class="kw-rule-heading">${esc(curSkill.title)}</h2>
        <p class="kw-rule-meta"><code>skills/${esc(curSkill.key)}.md</code> · For ${esc(curSkill.roles.map((k) => d.roles.find((r) => r.key === k)?.name || k).join(", ") || "every role")}</p>
        <p class="kw-dev-summary">${esc(curSkill.description)}</p>` : ""}
      </div></div></div>
    </div>`;
  }

  return `<div class="kw-status-bar">
    <button class="btn outline sm" type="button" data-dev-act="close">${ic("chev-left", "ic14")}All blueprints</button>
    <b style="color:var(--white)">${esc(d.name)}</b>
    ${d.version_label ? `<span class="kw-badge is-muted num">${esc(d.version_label)}</span>` : ""}
    <div class="kw-seg" role="tablist" aria-label="Blueprint sections">
      <button type="button" class="${S.devExpTab === "overview" ? "is-active" : ""}" data-dev-act="exp-tab" data-id="overview">Overview &amp; Stages</button>
      <button type="button" class="${S.devExpTab === "roles" ? "is-active" : ""}" data-dev-act="exp-tab" data-id="roles">Roles <span class="num">${d.roles.length}</span></button>
      <button type="button" class="${S.devExpTab === "skills" ? "is-active" : ""}" data-dev-act="exp-tab" data-id="skills">Skills <span class="num">${d.skills.length}</span></button>
    </div>
    <div class="kw-bar-end">
      <button class="btn outline sm" type="button" data-dev-act="download" data-id="${esc(d.id)}">${ic("download", "ic14")}Download</button>
      <button class="btn primary sm" type="button" data-dev-act="copy" data-id="${esc(d.id)}">${ic("copy", "ic14")}Copy to customize</button>
    </div>
  </div>${pane}`;
}

function findDev(idOrKey) {
  return getDevProcess(idOrKey) || DEV_PROCESSES.find((d) => d.key === idOrKey) || null;
}

function pageDevProcesses() {
  const openParam = qs().get("open");
  const fromParam = openParam ? findDev(openParam) : null;
  if (fromParam && S.devOpenId !== fromParam.id) S.devOpenId = fromParam.id;
  const opened = S.devOpenId ? findDev(S.devOpenId) : null;
  const header = hdr("Development processes", "How a project builds software");
  if (opened) return { header, body: renderExplorer(opened) };

  const view = VIEWS.some(([v]) => v === S.devView) ? S.devView : "current";
  const rows = ordered().filter((d) => d.status === view);
  const body = `<div class="kw-status-bar">
    <div class="kw-seg" role="group" aria-label="Blueprint status">
      ${VIEWS.map(([v, l]) => `<button type="button" class="${v === view ? "is-active" : ""}" data-act="set" data-k="devView" data-v="${v}">${l} <span class="num">${DEV_PROCESSES.filter((d) => d.status === v).length}</span></button>`).join("")}
    </div>
    <div class="kw-bar-end">
      <button class="btn outline sm" type="button" data-dev-act="import">${ic("download", "ic14")}Import file</button>
      <button class="btn primary sm" type="button" data-dev-act="copy-pick">${ic("copy", "ic14")}Copy one</button>
    </div>
  </div>
  <div class="kw-cards-2">
    ${rows.length ? rows.map((d) => {
      const used = projectsFollowing(d.id);
      return `<article class="kw-card">
        <div class="kw-card-hd">
          <div class="kw-card-title">${esc(d.name)}${d.version_label ? ` <span class="kw-badge is-muted num">${esc(d.version_label)}</span>` : ""}</div>
          <div style="display:flex;gap:6px">${d.origin === "built_in" ? `<span class="kw-badge">Built in</span>` : ""}${statusPill(d)}</div>
        </div>
        <p class="kw-card-desc">${esc(d.summary)}</p>
        <div class="kw-applies-list">
          <span class="kw-badge is-muted num">${d.roles.length} roles (${d.roles.filter((r) => r.seed).length} seed)</span>
          <span class="kw-badge is-muted num">${d.stages.length} stages</span>
          <span class="kw-badge is-muted num">${d.skills.length} skills</span>
          <span class="kw-badge is-muted">Folders: ${esc(d.folders.map((f) => f[1]).join(", "))}</span>
        </div>
        <div class="kw-card-foot">
          <span>Used by <b>${used.length ? used.map((p) => esc(P[p].name)).join(", ") : "No project yet"}</b></span>
          <div style="display:flex;gap:6px">
            <button class="btn outline sm" type="button" data-dev-act="copy" data-id="${esc(d.id)}">Copy</button>
            <button class="btn primary sm" type="button" data-dev-act="open" data-id="${esc(d.id)}">Open explorer${ic("chev-right", "ic14")}</button>
          </div>
        </div>
      </article>`;
    }).join("") : `<p class="empty-row">No ${view} development processes.</p>`}
  </div>`;
  return { header, body };
}

/* Copy dialog */
const cancelBtn = '<button class="btn outline" type="button" data-act="close-sheet">Cancel</button>';
function openCopy(trigger, id) {
  const src = id ? getDevProcess(id) : null;
  const pick = src ? `<input type="hidden" name="source" value="${esc(src.id)}">` : `<label>Copy<select class="field" name="source">${ordered().filter((d) => d.status === "current").map((d) => `<option value="${esc(d.id)}">${esc(d.name)}</option>`).join("")}</select></label>`;
  openDialog(trigger, src ? `Copy ${src.name}` : "Copy a development process", "Starts as a draft organization blueprint.",
    `<form class="work-task-form plan-form" id="dev-form" data-dev-form="copy" novalidate>${pick}<label>Name<input class="field" name="name" value="${esc(src ? `Copy of ${src.name}` : "")}" required autocomplete="off"></label><label>Key<input class="field" name="key" required autocomplete="off" placeholder="custom-process"></label></form>`,
    cancelBtn + `<button class="btn primary" type="submit" form="dev-form">Copy as draft</button>`);
  document.querySelector(".sheet")?.classList.add("plan-dialog");
}
function submitCopy(form) {
  const name = form.elements.name.value.trim(), key = form.elements.key.value.trim();
  if (!name || !/^[a-z0-9][a-z0-9-]{0,63}$/.test(key)) { toast("Enter a valid name and lowercase key.", "warn"); return; }
  const copy = copyDevProcess(form.elements.source.value, name, key);
  S.devView = "draft"; S.devOpenId = copy.id; setSheetReturn(null); closeSheet(); render(false);
  toast(`${copy.name} added as a draft.`, "check-circle");
}

function openDev(id) { S.devOpenId = id; S.devExpTab = "overview"; render(false); }
const CLICK = {
  open: (id) => openDev(id),
  close: () => { S.devOpenId = null; history.replaceState(null, "", "#/organization/development-processes"); render(false); },
  "exp-tab": (tab) => { S.devExpTab = tab; render(false); },
  "sel-role": (k) => { S.devRoleKey = k; render(false); },
  "sel-skill": (k) => { S.devSkillKey = k; render(false); },
  copy: (id, t) => openCopy(t, id),
  "copy-pick": (_id, t) => openCopy(t, null),
};
document.addEventListener("click", (e) => {
  const t = e.target.closest?.("[data-dev-act]");
  if (!t || !Object.hasOwn(CLICK, t.dataset.devAct)) return;
  CLICK[t.dataset.devAct](t.dataset.id, t);
});
document.addEventListener("submit", (e) => {
  const form = e.target.closest?.("form[data-dev-form]");
  if (!form) return;
  e.preventDefault();
  if (form.dataset.devForm === "copy") submitCopy(form);
});
function mountDevProcesses() {
  const id = qs().get("open");
  if (id && getDevProcess(id) && location.hash.split("?")[0] === "#/organization/development-processes") {
    S.devOpenId = id;
  }
}

export { mountDevProcesses, openDev, pageDevProcesses };
