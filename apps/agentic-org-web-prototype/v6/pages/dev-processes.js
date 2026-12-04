/* Organization › Development processes: Catalogue Cards, Full Live Process Editor
   (stages, top-level folders, document kinds, roles, skills, lifecycle), and Package / Import workflow. */
import { P } from "../data.js";
import {
  DEV_PROCESSES, copyDevProcess, createDevProcess, getDevProcess,
  projectsFollowing, saveDevProcess, setDevProcessStatus, toKebabSlug, toSnakeSlug,
} from "../devproc-data.js";
import { closeSheet, openDialog, setSheetReturn } from "../shell/dialogs.js";
import { render } from "../shell/router.js";
import { S, qs } from "../state.js";
import { esc, hdr, ic, pill, toast } from "../ui.js";

Object.assign(S, {
  devView: "current",
  devOpenId: null,
  devExpTab: "overview",
  devRoleKey: null,
  devSkillKey: null,
  devEditor: { id: null, draft: null, dirty: false, tessNote: "" },
});

const VIEWS = [["current", "Current"], ["draft", "Drafts"], ["deprecated", "Deprecated"]];
const ordered = () => [...DEV_PROCESSES].sort((a, b) => (a.origin === b.origin ? 0 : a.origin === "built_in" ? -1 : 1));
const statusPill = (d) => (d.status === "current" ? pill("Current", "green", "check-circle") : d.status === "draft" ? pill("Draft", "gray", "pencil") : pill("Deprecated", "outline", "archive"));
const cancelBtn = '<button class="btn outline" type="button" data-act="close-sheet">Cancel</button>';

const roleBodyDefault = (r) => r.body || (r.seed
  ? `Seed role created automatically when a project adopts this development process.${r.hats?.length ? `\n\nCovers: ${r.hats.join(", ")}.` : ""}`
  : `Specialist role staffed as project scope grows.${r.hats?.length ? `\n\nCovers: ${r.hats.join(", ")}.` : ""}`);
const skillBodyDefault = (s) => s.body || `${s.description}\n\n1. Read the current project docs and standards before acting.\n2. Produce the smallest complete output that meets acceptance criteria.\n3. Hand off clearly with evidence.`;

function loadDevDraft(d) {
  if (!d) return;
  const ed = S.devEditor;
  if (ed.id === d.id && ed.draft) return;
  ed.id = d.id;
  ed.draft = structuredClone({
    name: d.name,
    version_label: d.version_label || "",
    summary: d.summary || "",
    roles: (d.roles || []).map((r) => ({ ...r, hats: [...(r.hats || [])], body: roleBodyDefault(r) })),
    kinds: (d.kinds || []).map((k) => ({ ...k })),
    folders: (d.folders || []).map((f) => [...f]),
    tabs: (d.tabs || []).map((t) => ({ ...t })),
    stages: (d.stages || []).map((s) => ({ ...s })),
    skills: (d.skills || []).map((s) => ({ ...s, roles: [...(s.roles || [])], body: skillBodyDefault(s) })),
  });
  ed.dirty = false;
  ed.tessNote = "";
}

function summarizeDevDiff(orig, draft) {
  const normRoles = (list) => (list || []).map((r) => ({ ...r, hats: [...(r.hats || [])], body: roleBodyDefault(r) }));
  const normSkills = (list) => (list || []).map((s) => ({ ...s, roles: [...(s.roles || [])], body: skillBodyDefault(s) }));
  const parts = [];
  if (orig.name !== draft.name || (orig.version_label || "") !== (draft.version_label || "")) parts.push("metadata");
  if ((orig.summary || "") !== (draft.summary || "")) parts.push("summary");
  if (JSON.stringify(orig.stages) !== JSON.stringify(draft.stages)) parts.push(`stages (${draft.stages.length})`);
  if (JSON.stringify(orig.folders) !== JSON.stringify(draft.folders)) parts.push(`folders (${draft.folders.length})`);
  if (JSON.stringify(orig.kinds) !== JSON.stringify(draft.kinds)) parts.push(`kinds (${draft.kinds.length})`);
  if (JSON.stringify(normRoles(orig.roles)) !== JSON.stringify(draft.roles)) parts.push(`roles (${draft.roles.length})`);
  if (JSON.stringify(normSkills(orig.skills)) !== JSON.stringify(draft.skills)) parts.push(`skills (${draft.skills.length})`);
  return parts.length ? `Updated ${parts.join(", ")} in ${draft.name}` : `Updated ${draft.name}`;
}

function syncDevDirty(d) {
  const ed = S.devEditor;
  if (!d || !ed.draft || d.origin === "built_in") return;
  ed.dirty = true;
  ed.tessNote = summarizeDevDiff(d, ed.draft);
}

function mountDevSaveBar(d) {
  if (!d || d.origin === "built_in" || !S.devEditor.dirty) return;
  const host = document.querySelector(".kw-dev-shell");
  if (!host) return;
  const existing = host.querySelector(".kw-tess-savebar");
  if (existing) {
    const inp = existing.querySelector("[data-dev-tess-note]");
    if (inp && document.activeElement !== inp) inp.value = S.devEditor.tessNote;
    return;
  }
  const bar = document.createElement("div");
  bar.className = "kw-tess-savebar";
  bar.innerHTML = `<span class="kw-tess-pill is-static">${ic("sparkle", "ic12")}Tess auto-note</span>
    <input class="kw-tess-input" value="${esc(S.devEditor.tessNote)}" data-dev-tess-note="1" aria-label="Auto-generated revision note">
    <div class="kw-save-acts">
      <button class="btn outline sm" type="button" data-dev-act="discard" data-id="${esc(d.id)}">Discard</button>
      <button class="btn primary sm" type="button" data-dev-act="save" data-id="${esc(d.id)}">Save rev ${(d.revision || 1) + 1}</button>
    </div>`;
  host.appendChild(bar);
}

function activeData(d) {
  if (d.origin === "built_in") return d;
  loadDevDraft(d);
  return { ...d, ...S.devEditor.draft };
}

function renderOverviewTab(d, view, editable) {
  const leadOptions = (sel) => `<option value="">Anyone</option>${view.roles.map((r) => `<option value="${esc(r.key)}"${r.key === sel ? " selected" : ""}>${esc(r.name)}</option>`).join("")}`;
  const used = projectsFollowing(d.id);

  return `<div class="kw-dev-canvas">
    ${!editable ? `<div class="kw-dev-readonly-banner">
      <div><strong>Built-in blueprint (read-only)</strong> — copy it to your organization to edit stages, folders, roles, or skills, or package it as-is.</div>
      <button class="btn primary sm" type="button" data-dev-act="copy" data-id="${esc(d.id)}">${ic("copy", "ic14")}Copy to customize</button>
    </div>` : `
      <div class="kw-dev-meta-edit">
        <div class="kw-dev-meta-row">
          <input class="bn-title kw-dev-title-inp" value="${esc(view.name)}" placeholder="Development process name" data-dev-field="name" aria-label="Process name">
          <label class="kw-dev-ver-wrap"><span>Version</span><input class="field kw-dev-ver-inp" value="${esc(view.version_label || "")}" placeholder="e.g. 1.1 draft" data-dev-field="version_label" aria-label="Version label"></label>
        </div>
        <textarea class="kw-dev-summary-inp" rows="2" placeholder="Summarize how projects build and ship using this process…" data-dev-field="summary" aria-label="Process summary">${esc(view.summary || "")}</textarea>
      </div>
    `}
    ${!editable ? `<p class="kw-dev-summary">${esc(view.summary)}</p>` : ""}

    <div class="kw-dev-sec-head">
      <div class="kw-grp-label" style="padding:0">Workflow stages (${view.stages.length})</div>
      ${editable ? `<button class="btn outline sm" type="button" data-dev-act="add-stage" data-id="${esc(d.id)}">${ic("plus", "ic14")}Add stage</button>` : ""}
    </div>
    <div class="kw-stepper">
      ${view.stages.map((s, idx) => `<div class="kw-step-card${editable ? " is-editable" : ""}">
        <div class="kw-step-hd">
          <span class="kw-step-num num">${idx + 1}</span>
          ${idx < view.stages.length - 1 ? `<span class="kw-step-line" aria-hidden="true"></span>` : `<span style="flex:1"></span>`}
          ${editable ? `<span class="kw-step-tools">
            ${idx > 0 ? `<button class="btn ghost icon sm" type="button" title="Move left" aria-label="Move stage left" data-dev-act="stage-move" data-idx="${idx}" data-dir="-1">${ic("chev-left", "ic12")}</button>` : ""}
            ${idx < view.stages.length - 1 ? `<button class="btn ghost icon sm" type="button" title="Move right" aria-label="Move stage right" data-dev-act="stage-move" data-idx="${idx}" data-dir="1">${ic("chev-right", "ic12")}</button>` : ""}
            ${view.stages.length > 1 ? `<button class="btn ghost icon sm" type="button" title="Remove stage" aria-label="Remove stage" data-dev-act="stage-del" data-idx="${idx}">${ic("x", "ic12")}</button>` : ""}
          </span>` : ""}
        </div>
        ${editable ? `
          <input class="kw-step-inp-title" value="${esc(s.title)}" placeholder="Stage title" data-dev-stage="title" data-idx="${idx}" aria-label="Stage ${idx + 1} title">
          <textarea class="kw-step-inp-sum" rows="3" placeholder="What happens in this stage…" data-dev-stage="summary" data-idx="${idx}" aria-label="Stage ${idx + 1} summary">${esc(s.summary || "")}</textarea>
          <label class="kw-step-lead-edit"><span>Lead</span><select class="field" data-dev-stage="lead" data-idx="${idx}" aria-label="Stage ${idx + 1} lead">${leadOptions(s.lead)}</select></label>
        ` : `
          <h4>${esc(s.title)}</h4>
          <p>${esc(s.summary)}</p>
          <div class="kw-step-lead">Lead: <b>${esc(view.roles.find((r) => r.key === s.lead)?.name || "Anyone")}</b></div>
        `}
      </div>`).join("")}
    </div>

    <div class="kw-dev-grid2">
      <div class="kw-card">
        <div class="kw-insp-h"><span>Top-level doc folders (${view.folders.length})</span><span class="kw-path-code">docs/&lt;slug&gt;/</span></div>
        <div class="kw-dev-list">
          ${view.folders.map(([slug, title], idx) => `<div class="kw-folder-spec">
            ${editable
              ? `<input class="field kw-inline-field" value="${esc(title)}" data-dev-folder="${idx}" aria-label="Folder ${idx + 1} label">
                 <code class="kw-path-code">docs/${esc(slug)}/</code>
                 <button class="btn ghost icon sm" type="button" title="Remove folder" aria-label="Remove folder ${esc(title)}" data-dev-act="folder-del" data-idx="${idx}">${ic("x", "ic14")}</button>`
              : `<b>${esc(title)}</b> <code class="kw-path-code">docs/${esc(slug)}/</code>`}
          </div>`).join("")}
          ${!view.folders.length ? `<span class="kw-insp-note">No starting folders declared.</span>` : ""}
        </div>
        ${editable ? `<form class="kw-dev-inline-add" data-dev-form="add-folder" data-id="${esc(d.id)}">
          <input class="field" name="label" placeholder="New folder name (e.g. Runbooks)…" autocomplete="off" aria-label="New folder name">
          <button class="btn outline sm" type="submit">${ic("plus", "ic14")}Add</button>
        </form>` : ""}
      </div>

      <div class="kw-card">
        <div class="kw-insp-h"><span>Document kinds (${view.kinds.length})</span><span>Versioned specs</span></div>
        <div class="kw-dev-list">
          ${view.kinds.map((k, idx) => `<div class="kw-folder-spec">
            <div><b>${esc(k.title)}</b> <code class="kw-path-code">${esc(k.key)}</code></div>
            <div style="display:flex;align-items:center;gap:6px">
              ${editable
                ? `<label class="kw-dev-chk"><input type="checkbox" data-dev-kind-ver="${idx}"${k.versioned ? " checked" : ""}> Versioned</label>
                   <button class="btn ghost icon sm" type="button" title="Remove kind" aria-label="Remove kind ${esc(k.title)}" data-dev-act="kind-del" data-idx="${idx}">${ic("x", "ic14")}</button>`
                : `<span class="kw-badge ${k.versioned ? "is-accent" : "is-muted"}">${k.versioned ? "Versioned" : "Unversioned"}</span>`}
            </div>
          </div>`).join("")}
          ${!view.kinds.length ? `<span class="kw-insp-note">Uses built-in kinds only (Decision, Design, Report).</span>` : ""}
        </div>
        ${editable ? `<form class="kw-dev-inline-add" data-dev-form="add-kind" data-id="${esc(d.id)}">
          <input class="field" name="title" placeholder="Custom kind (e.g. Runbook)…" autocomplete="off" aria-label="New document kind">
          <button class="btn outline sm" type="submit">${ic("plus", "ic14")}Add</button>
        </form>` : ""}
      </div>

      <div class="kw-card">
        <div class="kw-insp-h">Projects following (${used.length})</div>
        <div class="kw-applies-list">${used.length
          ? used.map((pid) => `<a class="kw-badge is-accent" href="#/projects/${esc(pid)}/docs">${esc(P[pid].name)}</a>`).join("")
          : `<span class="kw-insp-note">No projects following this process yet.</span>`}</div>
        <div class="kw-insp-note">Key: <code>${esc(d.key)}</code> · Revision <span class="num">rev ${d.revision || 1}</span></div>
      </div>
    </div>
  </div>`;
}

function renderRolesTab(d, view, editable) {
  const curRole = view.roles.find((r) => r.key === S.devRoleKey) || view.roles[0];
  const rIdx = curRole ? view.roles.indexOf(curRole) : -1;
  return `<div class="kw-workspace kw-rules-split">
    <aside class="kw-tree-pane">
      <div class="kw-tree-head">
        <div class="kw-grp-label" style="padding:0">Declared roles (${view.roles.length})</div>
        ${editable ? `<button class="btn primary sm" type="button" data-dev-act="add-role" data-id="${esc(d.id)}">${ic("plus", "ic14")}Add role</button>` : ""}
      </div>
      <div class="kw-tree-list">
        ${view.roles.map((r) => `<button class="kw-rule-row${curRole?.key === r.key ? " is-active" : ""}" type="button" data-dev-act="sel-role" data-id="${esc(r.key)}">
          <div class="kw-rule-top"><span class="kw-rule-title"><span>${esc(r.name)}</span></span>${r.seed ? `<span class="kw-badge is-ok">Seed</span>` : ""}</div>
          <div class="kw-rule-sum"><code>roles/${esc(r.key)}.md</code></div>
        </button>`).join("")}
      </div>
    </aside>
    <div class="kw-canvas-col"><div class="kw-canvas-scroll"><div class="kw-doc-max">
      ${curRole ? (editable ? `
        <div class="kw-dev-pane-head">
          <code class="kw-path-code">roles/${esc(curRole.key)}.md</code>
          ${view.roles.length > 1 ? `<button class="btn outline sm" type="button" data-dev-act="role-del" data-idx="${rIdx}">${ic("x", "ic14")}Remove role</button>` : ""}
        </div>
        <input class="bn-title kw-dev-title-inp" value="${esc(curRole.name)}" placeholder="Role name" data-dev-role="name" data-idx="${rIdx}" aria-label="Role name">
        <div class="kw-dev-form-row">
          <label class="kw-dev-chk"><input type="checkbox" data-dev-role-seed="${rIdx}"${curRole.seed ? " checked" : ""}> Seed role (created automatically when a project adopts this process)</label>
        </div>
        <label class="kw-dev-field-lbl">Hats / specialties (comma-separated)
          <input class="field" value="${esc((curRole.hats || []).join(", "))}" placeholder="e.g. product-owner, principal-designer" data-dev-role="hats" data-idx="${rIdx}">
        </label>
        <label class="kw-dev-field-lbl">Role definition (Markdown)
          <textarea class="kw-raw-md kw-dev-md" rows="10" data-dev-role="body" data-idx="${rIdx}" aria-label="Role definition">${esc(curRole.body || roleBodyDefault(curRole))}</textarea>
        </label>
      ` : `
        <h2 class="kw-rule-heading">${esc(curRole.name)}</h2>
        <p class="kw-rule-meta"><code>roles/${esc(curRole.key)}.md</code>${curRole.hats?.length ? ` · Covers: ${esc(curRole.hats.join(", "))}` : ""}</p>
        <p class="kw-dev-summary">${esc(roleBodyDefault(curRole))}</p>
      `) : `<p class="kw-insp-note">No roles declared yet.</p>`}
    </div></div></div>
  </div>`;
}

function renderSkillsTab(d, view, editable) {
  const curSkill = view.skills.find((s) => s.key === S.devSkillKey) || view.skills[0];
  const sIdx = curSkill ? view.skills.indexOf(curSkill) : -1;
  return `<div class="kw-workspace kw-rules-split">
    <aside class="kw-tree-pane">
      <div class="kw-tree-head">
        <div class="kw-grp-label" style="padding:0">Bundled skills (${view.skills.length})</div>
        ${editable ? `<button class="btn primary sm" type="button" data-dev-act="add-skill" data-id="${esc(d.id)}">${ic("plus", "ic14")}Add skill</button>` : ""}
      </div>
      <div class="kw-tree-list">
        ${view.skills.map((s) => `<button class="kw-rule-row${curSkill?.key === s.key ? " is-active" : ""}" type="button" data-dev-act="sel-skill" data-id="${esc(s.key)}">
          <div class="kw-rule-top"><span class="kw-rule-title"><span>${esc(s.title)}</span></span></div>
          <div class="kw-rule-sum">${esc(s.description)}</div>
        </button>`).join("")}
      </div>
    </aside>
    <div class="kw-canvas-col"><div class="kw-canvas-scroll"><div class="kw-doc-max">
      ${curSkill ? (editable ? `
        <div class="kw-dev-pane-head">
          <code class="kw-path-code">skills/${esc(curSkill.key)}.md</code>
          <button class="btn outline sm" type="button" data-dev-act="skill-del" data-idx="${sIdx}">${ic("x", "ic14")}Remove skill</button>
        </div>
        <input class="bn-title kw-dev-title-inp" value="${esc(curSkill.title)}" placeholder="Skill title" data-dev-skill="title" data-idx="${sIdx}" aria-label="Skill title">
        <label class="kw-dev-field-lbl">One-line trigger description
          <input class="field" value="${esc(curSkill.description || "")}" placeholder="Use when…" data-dev-skill="description" data-idx="${sIdx}">
        </label>
        <div class="kw-dev-field-lbl">Applies to roles <span class="kw-insp-note" style="margin:0">(leave none selected for every role)</span>
          <div class="kw-dev-role-chips">
            ${view.roles.map((r) => {
              const on = (curSkill.roles || []).includes(r.key);
              return `<button type="button" class="kw-role-chip${on ? " is-active" : ""}" aria-pressed="${on}" data-dev-act="skill-role" data-idx="${sIdx}" data-role="${esc(r.key)}">${on ? ic("check", "ic12") : ""}${esc(r.name)}</button>`;
            }).join("")}
          </div>
        </div>
        <label class="kw-dev-field-lbl">Skill instructions (Markdown)
          <textarea class="kw-raw-md kw-dev-md" rows="10" data-dev-skill="body" data-idx="${sIdx}" aria-label="Skill instructions">${esc(curSkill.body || skillBodyDefault(curSkill))}</textarea>
        </label>
      ` : `
        <h2 class="kw-rule-heading">${esc(curSkill.title)}</h2>
        <p class="kw-rule-meta"><code>skills/${esc(curSkill.key)}.md</code> · For ${esc(curSkill.roles.map((k) => view.roles.find((r) => r.key === k)?.name || k).join(", ") || "every role")}</p>
        <p class="kw-dev-summary">${esc(curSkill.description)}</p>
      `) : `<p class="kw-insp-note">No skills yet. Add a skill to teach project agents how to follow this process.</p>`}
    </div></div></div>
  </div>`;
}

function renderExplorer(d) {
  const editable = d.origin !== "built_in";
  const view = activeData(d);
  let pane = "";
  if (S.devExpTab === "overview") pane = renderOverviewTab(d, view, editable);
  else if (S.devExpTab === "roles") pane = renderRolesTab(d, view, editable);
  else pane = renderSkillsTab(d, view, editable);

  const lifecycleBtn = !editable ? "" : d.status === "draft"
    ? `<button class="btn primary sm" type="button" data-dev-act="publish" data-id="${esc(d.id)}">${ic("check-circle", "ic14")}Publish</button>`
    : d.status === "current"
      ? `<button class="btn outline sm" type="button" data-dev-act="deprecate" data-id="${esc(d.id)}">${ic("archive", "ic14")}Deprecate</button>`
      : `<button class="btn outline sm" type="button" data-dev-act="restore" data-id="${esc(d.id)}">Move to draft</button>`;

  return `<div class="kw-dev-shell">
    <div class="kw-status-bar">
      <button class="btn outline sm" type="button" data-dev-act="close">${ic("chev-left", "ic14")}All processes</button>
      <b style="color:var(--white)">${esc(view.name)}</b>
      ${view.version_label ? `<span class="kw-badge is-muted num">${esc(view.version_label)}</span>` : ""}
      ${statusPill(d)}
      <div class="kw-seg" role="tablist" aria-label="Blueprint sections">
        <button type="button" class="${S.devExpTab === "overview" ? "is-active" : ""}" data-dev-act="exp-tab" data-id="overview">Overview &amp; Stages</button>
        <button type="button" class="${S.devExpTab === "roles" ? "is-active" : ""}" data-dev-act="exp-tab" data-id="roles">Roles <span class="num">${view.roles.length}</span></button>
        <button type="button" class="${S.devExpTab === "skills" ? "is-active" : ""}" data-dev-act="exp-tab" data-id="skills">Skills <span class="num">${view.skills.length}</span></button>
      </div>
      <div class="kw-bar-end">
        <button class="btn outline sm" type="button" data-dev-act="package" data-id="${esc(d.id)}">${ic("download", "ic14")}Package</button>
        ${!editable ? `<button class="btn primary sm" type="button" data-dev-act="copy" data-id="${esc(d.id)}">${ic("copy", "ic14")}Copy to customize</button>` : lifecycleBtn}
      </div>
    </div>
    <div class="kw-dev-body">${pane}</div>
    ${editable && S.devEditor.dirty ? `<div class="kw-tess-savebar">
      <span class="kw-tess-pill is-static">${ic("sparkle", "ic12")}Tess auto-note</span>
      <input class="kw-tess-input" value="${esc(S.devEditor.tessNote)}" data-dev-tess-note="1" aria-label="Auto-generated revision note">
      <div class="kw-save-acts">
        <button class="btn outline sm" type="button" data-dev-act="discard" data-id="${esc(d.id)}">Discard</button>
        <button class="btn primary sm" type="button" data-dev-act="save" data-id="${esc(d.id)}">Save rev ${(d.revision || 1) + 1}</button>
      </div>
    </div>` : ""}
  </div>`;
}

function findDev(idOrKey) {
  return getDevProcess(idOrKey) || DEV_PROCESSES.find((d) => d.key === idOrKey) || null;
}

function pageDevProcesses() {
  const openParam = qs().get("open");
  const fromParam = openParam ? findDev(openParam) : null;
  if (fromParam && S.devOpenId !== fromParam.id) S.devOpenId = fromParam.id;
  const opened = S.devOpenId ? findDev(S.devOpenId) : null;
  const header = hdr("Development processes", "Edit, version, and package how projects build software");
  if (opened) return { header, body: renderExplorer(opened) };

  const view = VIEWS.some(([v]) => v === S.devView) ? S.devView : "current";
  const rows = ordered().filter((d) => d.status === view);
  const body = `<div class="kw-status-bar">
    <div class="kw-seg" role="group" aria-label="Blueprint status">
      ${VIEWS.map(([v, l]) => `<button type="button" class="${v === view ? "is-active" : ""}" data-act="set" data-k="devView" data-v="${v}">${l} <span class="num">${DEV_PROCESSES.filter((d) => d.status === v).length}</span></button>`).join("")}
    </div>
    <div class="kw-bar-end">
      <button class="btn outline sm" type="button" data-dev-act="import">${ic("download", "ic14")}Import package</button>
      <button class="btn outline sm" type="button" data-dev-act="copy-pick">${ic("copy", "ic14")}Copy one</button>
      <button class="btn primary sm" type="button" data-dev-act="new">${ic("plus", "ic14")}New process</button>
    </div>
  </div>
  <div class="kw-cards-2">
    ${rows.length ? rows.map((d) => {
      const used = projectsFollowing(d.id);
      const editable = d.origin !== "built_in";
      return `<article class="kw-card">
        <div class="kw-card-hd">
          <div class="kw-card-title">${esc(d.name)}${d.version_label ? ` <span class="kw-badge is-muted num">${esc(d.version_label)}</span>` : ""}</div>
          <div style="display:flex;gap:6px">${!editable ? `<span class="kw-badge">Built in</span>` : `<span class="kw-badge is-accent">Editable</span>`}${statusPill(d)}</div>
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
            <button class="btn outline sm" type="button" data-dev-act="package" data-id="${esc(d.id)}">${ic("download", "ic14")}Package</button>
            ${!editable ? `<button class="btn outline sm" type="button" data-dev-act="copy" data-id="${esc(d.id)}">Copy</button>` : ""}
            <button class="btn primary sm" type="button" data-dev-act="open" data-id="${esc(d.id)}">${editable ? "Edit process" : "Open explorer"}${ic("chev-right", "ic14")}</button>
          </div>
        </div>
      </article>`;
    }).join("") : `<p class="empty-row">No ${view} development processes.</p>`}
  </div>`;
  return { header, body };
}

/* Dialogs: New, Copy, Package & Download, Import */
function openNewProcess(trigger) {
  openDialog(trigger, "New development process", "Starts as a draft organization process you can edit, publish, and package.",
    `<form class="work-task-form plan-form" id="dev-form" data-dev-form="new" novalidate>
      <label>Name<input class="field" name="name" required autocomplete="off" placeholder="e.g. Platform RFC & Ship"></label>
      <label>Key<input class="field" name="key" required autocomplete="off" placeholder="platform-rfc-ship"><span class="plan-hint">Lowercase letters, digits, and hyphens.</span></label>
      <label>Summary<textarea class="field" name="summary" rows="2" placeholder="How projects following this process plan, build, and release…"></textarea></label>
    </form>`,
    cancelBtn + `<button class="btn primary" type="submit" form="dev-form">Create draft</button>`);
  document.querySelector(".sheet")?.classList.add("plan-dialog");
}

function submitNewProcess(form) {
  const name = form.elements.name.value.trim();
  const key = toKebabSlug(form.elements.key.value.trim() || name);
  if (!name || !/^[a-z0-9][a-z0-9-]{0,63}$/.test(key)) { toast("Enter a valid process name and lowercase key.", "warn"); return; }
  if (DEV_PROCESSES.some((d) => d.key === key)) { toast(`Key "${key}" is already taken.`, "warn"); return; }
  const created = createDevProcess(name, key, form.elements.summary.value);
  S.devView = "draft";
  S.devOpenId = created.id;
  S.devExpTab = "overview";
  S.devEditor.id = null;
  setSheetReturn(null); closeSheet(); render(false);
  toast(`Created draft "${created.name}".`, "check-circle");
}

function openCopy(trigger, id) {
  const src = id ? getDevProcess(id) : null;
  const pick = src ? `<input type="hidden" name="source" value="${esc(src.id)}">` : `<label>Copy<select class="field" name="source">${ordered().filter((d) => d.status === "current").map((d) => `<option value="${esc(d.id)}">${esc(d.name)}</option>`).join("")}</select></label>`;
  const suggestedKey = src ? toKebabSlug(`${src.key}-custom`) : "";
  openDialog(trigger, src ? `Copy ${src.name}` : "Copy a development process", "Starts as an editable draft organization process.",
    `<form class="work-task-form plan-form" id="dev-form" data-dev-form="copy" novalidate>${pick}<label>Name<input class="field" name="name" value="${esc(src ? `${src.name} (Custom)` : "")}" required autocomplete="off"></label><label>Key<input class="field" name="key" value="${esc(suggestedKey)}" required autocomplete="off" placeholder="custom-process"></label></form>`,
    cancelBtn + `<button class="btn primary" type="submit" form="dev-form">Copy as draft</button>`);
  document.querySelector(".sheet")?.classList.add("plan-dialog");
}

function submitCopy(form) {
  const name = form.elements.name.value.trim(), key = toKebabSlug(form.elements.key.value.trim() || name);
  if (!name || !/^[a-z0-9][a-z0-9-]{0,63}$/.test(key)) { toast("Enter a valid name and lowercase key.", "warn"); return; }
  if (DEV_PROCESSES.some((d) => d.key === key)) { toast(`Key "${key}" is already taken.`, "warn"); return; }
  const copy = copyDevProcess(form.elements.source.value, name, key);
  S.devView = "draft"; S.devOpenId = copy.id; S.devExpTab = "overview"; S.devEditor.id = null;
  setSheetReturn(null); closeSheet(); render(false);
  toast(`${copy.name} copied as an editable draft.`, "check-circle");
}

function openDev(id) { S.devOpenId = id; S.devExpTab = "overview"; S.devEditor.id = null; render(false); }

function saveCurrentDraft(id) {
  const d = getDevProcess(id);
  if (!d || d.origin === "built_in" || !S.devEditor.draft) return false;
  const note = S.devEditor.tessNote.trim() || summarizeDevDiff(d, S.devEditor.draft);
  saveDevProcess(id, S.devEditor.draft, note);
  S.devEditor.dirty = false;
  S.devEditor.id = null;
  loadDevDraft(d);
  return true;
}

const CLICK = {
  open: (id) => openDev(id),
  close: () => { S.devOpenId = null; S.devEditor.id = null; history.replaceState(null, "", "#/organization/development-processes"); render(false); },
  "exp-tab": (tab) => { S.devExpTab = tab; render(false); },
  "sel-role": (k) => { S.devRoleKey = k; render(false); },
  "sel-skill": (k) => { S.devSkillKey = k; render(false); },
  new: (_id, t) => openNewProcess(t),
  copy: (id, t) => openCopy(t, id),
  "copy-pick": (_id, t) => openCopy(t, null),
  discard: (id) => { S.devEditor.id = null; S.devEditor.dirty = false; render(false); toast("Discarded unsaved edits"); },
  save: (id) => {
    if (saveCurrentDraft(id)) {
      const d = getDevProcess(id);
      render(false);
      toast(`Saved ${d.name} (rev ${d.revision}) · Tess recorded note`, "check-circle");
    }
  },
  publish: (id) => {
    if (S.devEditor.dirty) saveCurrentDraft(id);
    const res = setDevProcessStatus(id, "current");
    if (!res.ok) { toast(res.error, "warn"); return; }
    S.devView = "current";
    S.devEditor.id = null;
    render(false);
    toast(`Published ${res.process.name} (${res.process.version_label}) as Current.`, "check-circle");
  },
  deprecate: (id) => {
    const res = setDevProcessStatus(id, "deprecated");
    if (!res.ok) { toast(res.error, "warn"); return; }
    S.devView = "deprecated"; S.devEditor.id = null; render(false);
    toast(`Deprecated ${res.process.name}.`, "check-circle");
  },
  restore: (id) => {
    const res = setDevProcessStatus(id, "draft");
    if (!res.ok) { toast(res.error, "warn"); return; }
    S.devView = "draft"; S.devEditor.id = null; render(false);
    toast(`Moved ${res.process.name} back to Drafts.`, "check-circle");
  },
  "add-stage": (id) => {
    const d = getDevProcess(id), ed = S.devEditor;
    if (!d || !ed.draft) return;
    const n = ed.draft.stages.length + 1;
    ed.draft.stages.push({ key: `stage-${n}`, title: `Stage ${n}`, lead: ed.draft.roles[0]?.key || null, summary: "Describe the expected outcome and handoff for this stage." });
    syncDevDirty(d); render(false);
  },
  "stage-move": (_id, t) => {
    const d = getDevProcess(S.devOpenId), ed = S.devEditor, idx = Number(t.dataset.idx), dir = Number(t.dataset.dir);
    if (!d || !ed.draft) return;
    const target = idx + dir;
    if (target < 0 || target >= ed.draft.stages.length) return;
    [ed.draft.stages[idx], ed.draft.stages[target]] = [ed.draft.stages[target], ed.draft.stages[idx]];
    syncDevDirty(d); render(false);
  },
  "stage-del": (_id, t) => {
    const d = getDevProcess(S.devOpenId), ed = S.devEditor, idx = Number(t.dataset.idx);
    if (!d || !ed.draft || ed.draft.stages.length <= 1) return;
    ed.draft.stages.splice(idx, 1);
    syncDevDirty(d); render(false);
  },
  "folder-del": (_id, t) => {
    const d = getDevProcess(S.devOpenId), ed = S.devEditor, idx = Number(t.dataset.idx);
    if (!d || !ed.draft) return;
    ed.draft.folders.splice(idx, 1);
    syncDevDirty(d); render(false);
  },
  "kind-del": (_id, t) => {
    const d = getDevProcess(S.devOpenId), ed = S.devEditor, idx = Number(t.dataset.idx);
    if (!d || !ed.draft) return;
    ed.draft.kinds.splice(idx, 1);
    syncDevDirty(d); render(false);
  },
  "add-role": (id) => {
    const d = getDevProcess(id), ed = S.devEditor;
    if (!d || !ed.draft) return;
    let n = ed.draft.roles.length + 1;
    let key = `specialist-${n}`;
    while (ed.draft.roles.some((r) => r.key === key)) { n += 1; key = `specialist-${n}`; }
    ed.draft.roles.push({ key, name: `Specialist ${n}`, seed: false, hats: [], body: "Define responsibilities, decision authority, and handoff conventions for this role." });
    S.devRoleKey = key;
    syncDevDirty(d); render(false);
  },
  "role-del": (_id, t) => {
    const d = getDevProcess(S.devOpenId), ed = S.devEditor, idx = Number(t.dataset.idx);
    if (!d || !ed.draft || ed.draft.roles.length <= 1) return;
    const removed = ed.draft.roles[idx];
    const usedBy = ed.draft.skills.filter((s) => (s.roles || []).includes(removed.key));
    if (usedBy.length) {
      for (const s of usedBy) s.roles = s.roles.filter((k) => k !== removed.key);
    }
    for (const st of ed.draft.stages) if (st.lead === removed.key) st.lead = null;
    ed.draft.roles.splice(idx, 1);
    S.devRoleKey = ed.draft.roles[0]?.key || null;
    syncDevDirty(d); render(false);
  },
  "add-skill": (id) => {
    const d = getDevProcess(id), ed = S.devEditor;
    if (!d || !ed.draft) return;
    let n = ed.draft.skills.length + 1;
    let key = `custom-skill-${n}`;
    while (ed.draft.skills.some((s) => s.key === key)) { n += 1; key = `custom-skill-${n}`; }
    ed.draft.skills.push({ key, title: `Custom skill ${n}`, roles: ed.draft.roles[0] ? [ed.draft.roles[0].key] : [], description: "Describe when agents should invoke this skill.", body: "1. Check prerequisites.\n2. Execute the workflow.\n3. Verify output and notify the lead." });
    S.devSkillKey = key;
    syncDevDirty(d); render(false);
  },
  "skill-del": (_id, t) => {
    const d = getDevProcess(S.devOpenId), ed = S.devEditor, idx = Number(t.dataset.idx);
    if (!d || !ed.draft) return;
    ed.draft.skills.splice(idx, 1);
    S.devSkillKey = ed.draft.skills[0]?.key || null;
    syncDevDirty(d); render(false);
  },
  "skill-role": (_id, t) => {
    const d = getDevProcess(S.devOpenId), ed = S.devEditor, idx = Number(t.dataset.idx), rk = t.dataset.role;
    const sk = ed.draft?.skills[idx];
    if (!d || !sk) return;
    sk.roles = sk.roles.includes(rk) ? sk.roles.filter((x) => x !== rk) : [...sk.roles, rk];
    syncDevDirty(d); render(false);
  },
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
  const kind = form.dataset.devForm;
  if (kind === "new") submitNewProcess(form);
  else if (kind === "copy") submitCopy(form);
  else if (kind === "add-folder") {
    const d = getDevProcess(form.dataset.id), ed = S.devEditor;
    const label = form.elements.label.value.trim();
    if (!d || !ed.draft || !label) return;
    const slug = toSnakeSlug(label);
    if (ed.draft.folders.some(([p]) => p === slug)) { toast(`Folder docs/${slug}/ already exists.`, "warn"); return; }
    ed.draft.folders.push([slug, label]);
    syncDevDirty(d); render(false);
  } else if (kind === "add-kind") {
    const d = getDevProcess(form.dataset.id), ed = S.devEditor;
    const title = form.elements.title.value.trim();
    if (!d || !ed.draft || !title) return;
    const key = toKebabSlug(title);
    if (ed.draft.kinds.some((k) => k.key === key)) { toast(`Kind "${key}" already exists.`, "warn"); return; }
    ed.draft.kinds.push({ key, title, versioned: true });
    syncDevDirty(d); render(false);
  }
});

document.addEventListener("input", (e) => {
  const t = e.target;
  if (t.dataset?.devTessNote) { S.devEditor.tessNote = t.value; return; }
  const d = getDevProcess(S.devOpenId), ed = S.devEditor;
  if (!d || d.origin === "built_in" || !ed.draft) return;

  if (t.dataset?.devField) {
    ed.draft[t.dataset.devField] = t.value;
    syncDevDirty(d); mountDevSaveBar(d);
    return;
  }
  if (t.dataset?.devStage) {
    const st = ed.draft.stages[Number(t.dataset.idx)];
    if (st) { st[t.dataset.devStage] = t.value || null; syncDevDirty(d); mountDevSaveBar(d); }
    return;
  }
  if (t.dataset?.devFolder !== undefined) {
    const idx = Number(t.dataset.devFolder);
    if (ed.draft.folders[idx]) {
      ed.draft.folders[idx][1] = t.value;
      ed.draft.folders[idx][0] = toSnakeSlug(t.value || ed.draft.folders[idx][0]);
      const codeEl = t.parentElement?.querySelector("code");
      if (codeEl) codeEl.textContent = `docs/${ed.draft.folders[idx][0]}/`;
      syncDevDirty(d); mountDevSaveBar(d);
    }
    return;
  }
  if (t.dataset?.devRole) {
    const r = ed.draft.roles[Number(t.dataset.idx)];
    if (!r) return;
    if (t.dataset.devRole === "hats") r.hats = t.value.split(",").map((x) => x.trim()).filter(Boolean);
    else r[t.dataset.devRole] = t.value;
    syncDevDirty(d); mountDevSaveBar(d);
    return;
  }
  if (t.dataset?.devSkill) {
    const s = ed.draft.skills[Number(t.dataset.idx)];
    if (!s) return;
    s[t.dataset.devSkill] = t.value;
    syncDevDirty(d); mountDevSaveBar(d);
  }
});

document.addEventListener("change", (e) => {
  const t = e.target;
  const d = getDevProcess(S.devOpenId), ed = S.devEditor;
  if (!d || d.origin === "built_in" || !ed.draft) return;
  if (t.dataset?.devStage === "lead") {
    const st = ed.draft.stages[Number(t.dataset.idx)];
    if (st) { st.lead = t.value || null; syncDevDirty(d); mountDevSaveBar(d); }
  } else if (t.dataset?.devKindVer !== undefined) {
    const k = ed.draft.kinds[Number(t.dataset.devKindVer)];
    if (k) { k.versioned = t.checked; syncDevDirty(d); mountDevSaveBar(d); }
  } else if (t.dataset?.devRoleSeed !== undefined) {
    const r = ed.draft.roles[Number(t.dataset.devRoleSeed)];
    if (r) { r.seed = t.checked; syncDevDirty(d); render(false); }
  }
});

function mountDevProcesses() {
  const id = qs().get("open");
  if (id && getDevProcess(id) && location.hash.split("?")[0] === "#/organization/development-processes") {
    S.devOpenId = id;
  }
}

export { mountDevProcesses, openDev, pageDevProcesses };
