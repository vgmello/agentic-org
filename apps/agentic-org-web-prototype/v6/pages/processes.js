/* Rules & Standards (Concept A split-pane rulebook): unified across Organization, Team, and Project.
   Body-first live block editing with Tess auto change notes, inline Diff vs parent, and collapsible Details (--why). */
import { M, P, TEAMS } from "../data.js";
import { projectDevProcess } from "../devproc-data.js";
import {
  KIND_WORDS, PROJECT_TEAM, STATUS_WORDS, agentWork, docPath, getDoc, levelName, levelOf, placeKey,
  placeLabel, placeRows, places, resolve, saveDoc, sourceText, teamChain,
} from "../proc-data.js";
import { render } from "../shell/router.js";
import { S } from "../state.js";
import { av, empty, esc, ic, pill, toast } from "../ui.js";
import { blocksToMd, mdToBlocks, renderBlockList, tessSummarizeDiff } from "./block-editor.js";
import { lineDiff } from "./md.js";

Object.assign(S, {
  procQuery: "",
  procState: "live",
  procKind: "all",
  procSelected: null,
  procDetailsOpen: false,
  procShowDiff: false,
  ruleEditor: { docId: null, blocks: [], dirty: false, tessNote: "", slashBlockId: null, blockMenuId: null },
});

const LEVEL_ICON = { org: "office", team: "user-group", project: "folder" };
const LEVEL_WORD = { org: "Organization", team: "Team", project: "Project" };
const levelBadge = (d) => { const lv = levelOf(d); return `<span class="proc-badge" data-level="${lv.type}" title="${esc(levelName(lv))}">${ic(LEVEL_ICON[lv.type], "ic14")}${LEVEL_WORD[lv.type]}</span>`; };
const lockBadge = (d) => (d.overridable === false ? `<span class="proc-badge is-lock">${ic("lock", "ic14")}Must follow</span>` : "");
const statusPill = (d) => (d.status === "draft" ? pill("Draft", "gray", "pencil") : d.status === "deprecated" ? pill("Deprecated", "outline", "archive") : "");
const ownerHtml = (id) => (id && M[id] ? `<span class="proc-owner">${av(id, 20)}${esc(M[id].name)}</span>` : `<span>No owner</span>`);

function allRowsFor(pl, kindFilter) {
  const kinds = kindFilter === "all" ? ["process", "standard"] : [kindFilter];
  const parts = kinds.map((k) => placeRows(pl, k));
  return { entries: parts.flatMap((p) => p.entries), problems: parts.flatMap((p) => p.problems) };
}

function loadRuleEditor(d) {
  if (!d) return;
  const ed = S.ruleEditor;
  if (ed.docId === d.id) return;
  ed.docId = d.id;
  ed.blocks = mdToBlocks(d.body);
  ed.dirty = false;
  ed.tessNote = "";
  ed.slashBlockId = null;
  ed.blockMenuId = null;
  S.procShowDiff = false;
}

function syncRuleDirty(d) {
  if (!d) return;
  const ed = S.ruleEditor;
  const nextMd = blocksToMd(ed.blocks);
  ed.dirty = nextMd !== d.body;
  if (ed.dirty) ed.tessNote = tessSummarizeDiff(d.body, nextMd, d.title);
}

function ruleSummary(d) {
  const first = String(d.body || "").split("\n").find((l) => l.trim() && !l.trim().startsWith("#") && !l.trim().startsWith("-"));
  return (first || d.key).trim();
}

function chainBarHtml(pl) {
  if (pl.type === "org") return "";
  const hops = ["Organization"];
  if (pl.type === "team") teamChain(pl.id).forEach((t) => hops.push(TEAMS[t].name));
  if (pl.type === "project") {
    teamChain(PROJECT_TEAM[pl.id]).forEach((t) => hops.push(TEAMS[t].name));
    hops.push(P[pl.id].name);
  }
  const { entries } = allRowsFor(pl, "all");
  const overrides = entries.filter((e) => e.replaced.length).length;
  const added = entries.filter((e) => !e.replaced.length && levelOf(e.winner).type === pl.type && levelOf(e.winner).id === pl.id).length;
  return `<div class="kw-chain-bar">
    <span>Applies via</span>
    ${hops.map((h, i) => `${i > 0 ? ic("chev-right", "ic12") : ""}<b>${esc(h)}</b>`).join("")}
    ${overrides ? `<span class="kw-badge is-accent">${overrides} override${overrides > 1 ? "s" : ""}</span>` : ""}
    ${added ? `<span class="kw-badge is-ok">+${added} added</span>` : ""}
  </div>`;
}

function devProcessStrip(pid) {
  const dp = projectDevProcess(pid);
  if (!dp) {
    return `<div class="kw-method-strip">
      <div><span class="kw-muted">Development process:</span> <b>None</b></div>
      <button class="btn outline sm" type="button" data-dev-act="choose" data-id="${esc(pid)}">Choose process…</button>
    </div>`;
  }
  const seeds = dp.roles.filter((r) => r.seed).map((r) => r.name);
  return `<div class="kw-method-strip">
    <div class="kw-method-left">
      <span class="kw-muted">Development process:</span>
      <b>${esc(dp.name)}</b>
      ${dp.version_label ? `<span class="kw-badge is-muted num">${esc(dp.version_label)}</span>` : ""}
      <span class="kw-seed-meta">${ic("check-circle", "ic14")}${esc(seeds.join(" · "))}</span>
    </div>
    <div class="kw-method-acts">
      <a class="btn outline sm" href="#/organization/development-processes?open=${encodeURIComponent(dp.id)}">Inspect process${ic("chev-right", "ic14")}</a>
      <button class="btn outline sm" type="button" data-dev-act="choose" data-id="${esc(pid)}">Change…</button>
    </div>
  </div>`;
}

function detailsDrawerHtml(entry, pl) {
  const d = entry.winner;
  const lv = levelOf(d);
  const hits = places().filter((x) => x.type === "team" || x.type === "project").filter((x) => resolve(x, d.kind).entries.some((e) => e.winner.id === d.id));
  return `<aside class="kw-inspector" aria-label="Rule details">
    <div class="kw-insp-sec">
      <div class="kw-insp-h"><span>Details</span><button class="btn ghost icon sm" type="button" aria-label="Close details" data-rule-act="toggle-details">${ic("x", "ic14")}</button></div>
      <dl class="kw-kv">
        <dt>Key</dt><dd><code>${esc(d.key)}</code></dd>
        <dt>Kind</dt><dd>${d.kind === "process" ? "Organization process" : "Standard"}</dd>
        <dt>Delivery</dt><dd>${d.overridable === false ? "Must follow (full text)" : "Guidance (summary + fetch)"}</dd>
        <dt>Scope</dt><dd>${esc(levelName(lv))}</dd>
        <dt>Owner</dt><dd>${ownerHtml(d.owner_employee_id)}</dd>
        <dt>Revision</dt><dd class="num">rev ${d.revision} · ${esc(d.updated)}</dd>
        <dt>Git path</dt><dd><code>${esc(docPath(d))}</code></dd>
      </dl>
    </div>
    <div class="kw-insp-sec">
      <div class="kw-insp-h">Resolution (--why)</div>
      <p class="kw-insp-note">${entry.replaced.length
        ? `<b>${esc(levelName(lv))} rev ${d.revision}</b> replaces ${esc(sourceText(entry.replaced[entry.replaced.length - 1]))} on key <code>${esc(d.key)}</code>.`
        : `<b>${esc(levelName(lv))} rev ${d.revision}</b> applies${d.overridable === false ? " and is sealed (not overridable)." : "."}`}</p>
      <code class="kw-cli-hint">agent-os process inspect --key ${esc(d.key)} --why</code>
    </div>
    ${lv.type !== "project" ? `<div class="kw-insp-sec">
      <div class="kw-insp-h">Applies to (${hits.length})</div>
      <div class="kw-applies-list">${hits.length ? hits.map((x) => `<span class="kw-badge is-muted">${esc(placeLabel(x))}</span>`).join("") : `<span class="kw-insp-note">None below this level</span>`}</div>
    </div>` : ""}
    <div class="kw-insp-sec">
      <div class="kw-insp-h">History (${d.history.length})</div>
      ${d.history.slice(0, 4).map((r) => `<div class="kw-hist-item">
        <div class="kw-hist-top"><b class="num">rev ${r.rev}</b><span>${esc(M[r.by]?.name || r.by)} · ${esc(r.at)}</span></div>
        <p>${esc(r.note)}</p>
      </div>`).join("")}
    </div>
  </aside>`;
}

function renderRulebook(pl) {
  const allAll = allRowsFor(pl, "all");
  const procCount = allAll.entries.filter((e) => e.winner.kind === "process").length;
  const stdCount = allAll.entries.filter((e) => e.winner.kind === "standard").length;
  const { entries, problems } = allRowsFor(pl, S.procKind);
  const q = S.procQuery.trim().toLowerCase();
  const filtered = q ? entries.filter((e) => [e.winner.title, e.winner.key, ruleSummary(e.winner)].join(" ").toLowerCase().includes(q)) : entries;
  const current = filtered.filter((e) => e.winner.status === "current");
  const must = current.filter((e) => e.winner.overridable === false);
  const guide = current.filter((e) => e.winner.overridable !== false);
  const drafts = filtered.filter((e) => e.winner.status === "draft");

  const activeEntry = filtered.find((e) => e.winner.id === S.procSelected) || filtered[0] || null;
  const cur = activeEntry?.winner || null;
  if (cur) {
    S.procSelected = cur.id;
    loadRuleEditor(cur);
  }
  const ed = S.ruleEditor;
  const parentDoc = activeEntry?.replaced?.length ? activeEntry.replaced[activeEntry.replaced.length - 1] : null;
  const lv = cur ? levelOf(cur) : null;
  const canOverride = cur && pl.type !== "org" && cur.overridable !== false && !(lv.type === pl.type && lv.id === pl.id);

  const rowBtn = (entry) => {
    const d = entry.winner;
    const isSel = cur && cur.id === d.id;
    const isAdd = !entry.replaced.length && levelOf(d).type === pl.type && levelOf(d).id === pl.id && pl.type !== "org";
    return `<button class="kw-rule-row${isSel ? " is-active" : ""}" type="button" aria-current="${isSel ? "true" : "false"}" data-rule-act="select" data-id="${esc(d.id)}">
      <div class="kw-rule-top">
        <span class="kw-rule-title">${d.overridable === false ? ic("lock", "ic14") : ""}<span>${esc(d.title)}</span></span>
        <span class="num kw-muted">r${d.revision}</span>
      </div>
      <div class="kw-rule-sum">${esc(ruleSummary(d))}</div>
      <div class="kw-rule-badges">
        ${S.procKind === "all" && d.kind === "standard" ? `<span class="kw-badge is-muted">Standard</span>` : ""}
        ${entry.replaced.length ? `<span class="kw-badge is-accent">Overrides ${esc(LEVEL_WORD[levelOf(entry.replaced[entry.replaced.length - 1]).type])}</span>` : ""}
        ${isAdd ? `<span class="kw-badge is-ok">Added here</span>` : ""}
      </div>
    </button>`;
  };

  const diffBox = parentDoc && S.procShowDiff ? (() => {
    const rows = lineDiff(parentDoc.body, blocksToMd(ed.blocks)).filter(([op, l]) => op !== " " && l.trim());
    return `<div class="kw-diff-box">
      <div class="kw-diff-hd"><span>Changes from ${esc(sourceText(parentDoc))}</span><code>${esc(cur.key)}</code></div>
      ${rows.map(([op, line]) => `<div class="kw-diff-line ${op === "+" ? "is-add" : "is-del"}"><span>${op === "+" ? "+" : "−"}</span><span>${esc(line)}</span></div>`).join("")}
    </div>`;
  })() : "";

  return `${pl.type === "project" ? devProcessStrip(pl.id) : ""}
    <div class="kw-status-bar">
      <div class="kw-seg" role="group" aria-label="Rule kind">
        <button type="button" class="${S.procKind === "all" ? "is-active" : ""}" data-rule-act="kind" data-v="all">All <span class="num">${allAll.entries.length}</span></button>
        <button type="button" class="${S.procKind === "process" ? "is-active" : ""}" data-rule-act="kind" data-v="process">Processes <span class="num">${procCount}</span></button>
        <button type="button" class="${S.procKind === "standard" ? "is-active" : ""}" data-rule-act="kind" data-v="standard">Standards <span class="num">${stdCount}</span></button>
      </div>
      <div class="kw-search-wrap">
        ${ic("search", "ic14 kw-search-ic")}
        <input class="kw-search" id="proc-search" type="search" value="${esc(S.procQuery)}" placeholder="Filter by title or key…" aria-label="Filter rules">
      </div>
      <div class="kw-bar-end">
        <button class="btn outline sm" type="button" data-proc-act="preview" data-place="${esc(placeKey(pl))}">${ic("eye", "ic14")}What agents receive</button>
        <button class="btn primary sm" type="button" data-proc-act="new" data-v="" data-kind="${S.procKind === "standard" ? "standard" : "process"}" data-place="${esc(placeKey(pl))}">${ic("plus", "ic14")}New rule</button>
      </div>
    </div>
    ${chainBarHtml(pl)}
    <div class="kw-workspace kw-rules-split${S.procDetailsOpen && activeEntry ? " has-insp" : ""}">
      <aside class="kw-tree-pane" aria-label="Rules and standards list">
        ${must.length ? `<div class="kw-grp-label"><span>${ic("lock", "ic12")}Must follow</span><span class="num">${must.length}</span></div>${must.map(rowBtn).join("")}` : ""}
        ${guide.length ? `<div class="kw-grp-label"><span>Guidance</span><span class="num">${guide.length}</span></div>${guide.map(rowBtn).join("")}` : ""}
        ${drafts.length ? `<div class="kw-grp-label"><span>Drafts</span><span class="num">${drafts.length}</span></div>${drafts.map(rowBtn).join("")}` : ""}
        ${problems.length ? `<div class="kw-grp-label is-warn"><span>Not applied</span><span class="num">${problems.length}</span></div>${problems.map((p) => `<button class="kw-rule-row is-warn" type="button" data-proc-act="proc-fix" data-id="${esc(p.doc.id)}"><div class="kw-rule-top"><span class="kw-rule-title">${ic("warn", "ic14")}<span>${esc(p.doc.title)}</span></span></div><div class="kw-rule-sum">${esc(p.message)}</div></button>`).join("")}` : ""}
        ${!filtered.length && !problems.length ? `<p class="kw-insp-note" style="padding:12px">No matching rules.</p>` : ""}
      </aside>

      <div class="kw-canvas-col">
        ${cur ? `
          <div class="kw-doc-topbar">
            <div class="kw-doc-path"><code>${esc(docPath(cur))}</code><span class="kw-dot">·</span><span class="num">rev ${cur.revision}</span>${cur.overridable === false ? `<span class="kw-badge is-accent">${ic("lock", "ic12")}Must follow</span>` : `<span class="kw-badge">Guidance</span>`}</div>
            <div class="kw-doc-actions">
              ${parentDoc ? `<button class="btn outline sm${S.procShowDiff ? " is-active" : ""}" type="button" data-rule-act="toggle-diff">Diff vs ${esc(LEVEL_WORD[levelOf(parentDoc).type])}</button>` : ""}
              ${canOverride ? `<button class="btn outline sm" type="button" data-proc-act="override" data-id="${esc(cur.id)}" data-place="${esc(placeKey(pl))}">Override here</button>` : ""}
              <button class="btn outline sm${S.procDetailsOpen ? " is-active" : ""}" type="button" aria-pressed="${S.procDetailsOpen}" data-rule-act="toggle-details">${ic("info", "ic14")}Details</button>
            </div>
          </div>
          <div class="kw-canvas-scroll">
            <div class="kw-doc-max">
              ${diffBox}
              <h2 class="kw-rule-heading">${esc(cur.title)}</h2>
              <p class="kw-rule-meta">${cur.kind === "process" ? "Organization process" : "Standard"} · ${esc(levelName(lv))} · Owner ${esc(M[cur.owner_employee_id]?.name || "None")}</p>
              ${renderBlockList("rule", ed.blocks, { slashBlockId: ed.slashBlockId, blockMenuId: ed.blockMenuId })}
              <div class="bn-hint"><span>Click any block to edit inline · Tess auto-writes the revision note on save</span></div>
            </div>
          </div>
          ${ed.dirty ? `<div class="kw-tess-savebar">
            <span class="kw-tess-pill is-static">${ic("sparkle", "ic12")}Tess auto-note</span>
            <input class="kw-tess-input" value="${esc(ed.tessNote)}" data-rule-tess-note="1" aria-label="Auto-generated change note">
            <div class="kw-save-acts">
              <button class="btn outline sm" type="button" data-rule-act="discard">Discard</button>
              <button class="btn primary sm" type="button" data-rule-act="save-live">Save rev ${cur.revision + 1}</button>
            </div>
          </div>` : ""}
        ` : `<div class="kw-empty">${empty("list", "No rules here yet", "Create a process or standard for agents to follow.", "")}</div>`}
      </div>
      ${S.procDetailsOpen && activeEntry ? detailsDrawerHtml(activeEntry, pl) : ""}
    </div>`;
}

/* Wire inline rule interactions */
document.addEventListener("click", (e) => {
  const bn = e.target.closest?.("[data-bn-act]");
  if (bn && bn.dataset.ns === "rule") {
    const ed = S.ruleEditor, d = getDoc(ed.docId);
    if (!d) return;
    const i = ed.blocks.findIndex((b) => b.id === bn.dataset.bid);
    const act = bn.dataset.bnAct;
    if (act === "add") { ed.blocks.splice(i + 1, 0, { id: `rblk-${Date.now()}`, type: "bullet", text: "" }); syncRuleDirty(d); render(false); }
    else if (act === "del" && ed.blocks.length > 1) { ed.blocks.splice(i, 1); ed.blockMenuId = null; syncRuleDirty(d); render(false); }
    else if (act === "menu") { ed.blockMenuId = ed.blockMenuId === bn.dataset.bid ? null : bn.dataset.bid; render(false); }
    else if (act === "up" && i > 0) { [ed.blocks[i - 1], ed.blocks[i]] = [ed.blocks[i], ed.blocks[i - 1]]; ed.blockMenuId = null; syncRuleDirty(d); render(false); }
    else if (act === "down" && i >= 0 && i < ed.blocks.length - 1) { [ed.blocks[i + 1], ed.blocks[i]] = [ed.blocks[i], ed.blocks[i + 1]]; ed.blockMenuId = null; syncRuleDirty(d); render(false); }
    return;
  }
  const t = e.target.closest?.("[data-rule-act]");
  if (!t) return;
  const act = t.dataset.ruleAct;
  if (act === "kind") { S.procKind = t.dataset.v; render(false); }
  else if (act === "select") { S.procSelected = t.dataset.id; S.ruleEditor.docId = null; render(false); }
  else if (act === "toggle-details") { S.procDetailsOpen = !S.procDetailsOpen; render(false); }
  else if (act === "toggle-diff") { S.procShowDiff = !S.procShowDiff; render(false); }
  else if (act === "discard") { S.ruleEditor.docId = null; render(false); }
  else if (act === "save-live") {
    const d = getDoc(S.ruleEditor.docId);
    if (!d) return;
    const nextMd = blocksToMd(S.ruleEditor.blocks);
    const note = S.ruleEditor.tessNote.trim() || tessSummarizeDiff(d.body, nextMd, d.title);
    saveDoc({ body: nextMd, note }, d.id);
    S.ruleEditor.dirty = false;
    render(false);
    toast(`Saved ${d.title} (rev ${d.revision}) · Tess recorded note`, "check-circle");
  }
});

document.addEventListener("input", (e) => {
  const t = e.target;
  if (t.dataset?.ruleTessNote) { S.ruleEditor.tessNote = t.value; return; }
  if (t.dataset?.bnEdit && t.dataset.ns === "rule") {
    const b = S.ruleEditor.blocks.find((x) => x.id === t.dataset.bnEdit);
    const d = getDoc(S.ruleEditor.docId);
    if (b && d) {
      b.text = t.textContent;
      const wasDirty = S.ruleEditor.dirty;
      syncRuleDirty(d);
      if (!wasDirty && S.ruleEditor.dirty) {
        const col = document.querySelector(".kw-rules-split .kw-canvas-col");
        if (col && !col.querySelector(".kw-tess-savebar")) {
          const bar = document.createElement("div");
          bar.className = "kw-tess-savebar";
          bar.innerHTML = `<span class="kw-tess-pill is-static">${ic("sparkle", "ic12")}Tess auto-note</span>
            <input class="kw-tess-input" value="${esc(S.ruleEditor.tessNote)}" data-rule-tess-note="1" aria-label="Auto-generated change note">
            <div class="kw-save-acts"><button class="btn outline sm" type="button" data-rule-act="discard">Discard</button><button class="btn primary sm" type="button" data-rule-act="save-live">Save rev ${d.revision + 1}</button></div>`;
          col.appendChild(bar);
        }
      } else {
        const inp = document.querySelector("[data-rule-tess-note]");
        if (inp && document.activeElement !== inp) inp.value = S.ruleEditor.tessNote;
      }
    }
  }
});

const organizationProcesses = (_kind, pl = { type: "org" }) => renderRulebook(pl);
const teamProcesses = (tid) => renderRulebook({ type: "team", id: tid });
const projectProcesses = (pid) => renderRulebook({ type: "project", id: pid });
const processesHref = (_kind, pl) => (pl?.type === "team" ? `#/teams/${pl.id}/rules` : pl?.type === "project" ? `#/projects/${pl.id}/processes` : "#/organization/processes");
const projectProcessCount = (pid) => allRowsFor({ type: "project", id: pid }, "all").entries.length;
const teamProcessCount = (tid) => allRowsFor({ type: "team", id: tid }, "all").entries.length;

export {
  LEVEL_ICON, LEVEL_WORD, levelBadge, lockBadge, organizationProcesses, ownerHtml, processesHref,
  projectProcessCount, projectProcesses, statusPill, teamProcessCount, teamProcesses,
};
