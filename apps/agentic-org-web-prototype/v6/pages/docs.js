/* Project › Docs: Concept A 3-pane Knowledge Workspace with real hierarchical folders
   (proper Title Case display names + canonical snake_case repo slugs), BlockNote-style live
   block editing with inline Mermaid & paste-image skeleton loaders, and Tess auto change notes. */
import { M } from "../data.js";
import { projectDevProcess } from "../devproc-data.js";
import {
  KIND_ICON, featureLabel, folderLabel, getEntry, hasUnissued, isVersioned, kindTitle, latestVersion,
  projectAllDocs, projectSections, toSnakeSlug, treeEntries, versionTasks,
} from "../docs-data.js";
import { featureRef, getFeature, isFinished } from "../plan-data.js";
import { S } from "../state.js";
import { av, empty, esc, ic, pill } from "../ui.js";
import { blocksToMd, mdToBlocks, renderBlockList, tessSummarizeDiff } from "./block-editor.js";
import { lineDiff } from "./md.js";

Object.assign(S, {
  docQuery: "",
  docEditing: null,
  docsMode: "tree",         // "tree" | "status"
  docSelected: {},          // pid -> docId
  docInspectorOpen: false,  // calm default: closed until user clicks Info / N/M tasks
  docCollapsed: {},         // `${pid}:${folderPath}` -> true
  docRawMd: false,
  docShowDiff: false,
  docCustomFolders: {},     // pid -> [{ path: "product/notifications", label: "Notifications" }]
  docEditor: {
    docId: null, blocks: [], title: "", summary: "", dirty: false, tessNote: "", slashBlockId: null, blockMenuId: null,
  },
});

const DOC_TREE_KEY = "agentic-org.v6.docs.treeWidth";
const DOC_TREE_MIN = 288, DOC_TREE_DEFAULT = 336, DOC_TREE_MAX = 480;
function storedDocTreeWidth() {
  try {
    const n = Number(localStorage.getItem(DOC_TREE_KEY));
    return Number.isFinite(n) && n >= DOC_TREE_MIN && n <= DOC_TREE_MAX ? Math.round(n) : DOC_TREE_DEFAULT;
  } catch { return DOC_TREE_DEFAULT; }
}

const docHref = (e) => `#/projects/${encodeURIComponent(e.project_id)}/docs/${encodeURIComponent(e.id)}`;
const ownerHtml = (id) => (id && M[id] ? `<span class="proc-owner">${av(id, 20)}${esc(M[id].name)}</span>` : "");

function fullRepoPath(e) {
  return e.feature_id ? e.path : `docs/${e.path}`;
}

function docStatusTag(e) {
  const v = latestVersion(e);
  if (v) {
    const tasks = versionTasks(e, v.version);
    const converged = !hasUnissued(e) && tasks.length > 0 && tasks.every(isFinished);
    if (converged) return `<span class="kw-badge is-ok num" aria-label="Version ${v.version} converged">v${v.version} ${ic("check-circle", "ic12")}</span>`;
    return `<span class="kw-badge is-warn num" aria-label="Version ${v.version} converging">v${v.version} •</span>`;
  }
  if (e.status === "draft" || isVersioned(e.project_id, e.kind)) return `<span class="kw-badge is-muted">Draft</span>`;
  if (e.kind === "decision") return `<span class="kw-badge is-muted">ADR</span>`;
  return "";
}

function loadDocEditor(e) {
  if (!e) return;
  const ed = S.docEditor;
  if (ed.docId === e.id) return;
  ed.docId = e.id;
  ed.blocks = mdToBlocks(e.body);
  ed.title = e.title;
  ed.summary = e.summary || "";
  ed.dirty = false;
  ed.tessNote = "";
  ed.slashBlockId = null;
  ed.blockMenuId = null;
  S.docRawMd = false;
  S.docShowDiff = false;
}

function syncDocDirty(e) {
  if (!e) return;
  const ed = S.docEditor;
  const nextMd = blocksToMd(ed.blocks);
  ed.dirty = nextMd !== e.body || ed.title !== e.title || ed.summary !== (e.summary || "");
  if (ed.dirty) ed.tessNote = tessSummarizeDiff(e.body, nextMd, ed.title || e.title);
}

/* Build real nested folder tree: root folders dictated by Development Process, real subfolders underneath */
function buildDocTree(pid, docs) {
  const root = { slug: "", path: "", label: "", children: new Map(), files: [] };
  const ensurePath = (segs) => {
    let cur = root;
    const acc = [];
    for (const seg of segs) {
      acc.push(seg);
      const p = acc.join("/");
      if (!cur.children.has(seg)) cur.children.set(seg, { slug: seg, path: p, label: folderLabel(seg), children: new Map(), files: [] });
      cur = cur.children.get(seg);
    }
    return cur;
  };
  // Seed top-level process/project folders in order so empty folders stay discoverable
  for (const sec of projectSections(pid)) ensurePath(sec.path.split("/").filter(Boolean));
  for (const cf of (S.docCustomFolders[pid] || [])) ensurePath(cf.path.split("/").filter(Boolean));

  for (const d of docs) {
    const parts = d.path.split("/").filter(Boolean);
    const folderSegs = parts.slice(0, -1);
    const folderNode = ensurePath(folderSegs);
    folderNode.files.push(d);
  }
  return root;
}

function renderFolderTree(pid, node, activeDocId, query, depth = 0) {
  let out = "";
  for (const f of node.children.values()) {
    const key = `${pid}:${f.path}`;
    const hasFiles = hasAnyFiles(f);
    if (query && !hasFiles) continue;
    const collapsed = Boolean(S.docCollapsed[key]) && !query;
    out += `<div class="kw-ft-node">
      <div class="kw-ft-row">
        <button class="kw-ft-folder${depth === 0 ? " is-root" : ""}${collapsed ? " is-collapsed" : ""}" type="button" aria-expanded="${!collapsed}" data-doc-act="toggle-folder" data-id="${esc(pid)}" data-folder="${esc(f.path)}">
          <span class="kw-ft-chev" aria-hidden="true">${ic("chev-down", "ic12")}</span>
          ${ic("folder", "ic14")}
          <span class="kw-ft-label">${esc(f.label)}</span>
        </button>
        <button class="kw-ft-add" type="button" title="New document in ${esc(f.label)} (docs/${esc(f.path)}/)" aria-label="New document in ${esc(f.label)}" data-doc-act="quick-new" data-id="${esc(pid)}" data-folder="${esc(f.path)}">${ic("plus", "ic14")}</button>
      </div>
      ${collapsed ? "" : `<div class="kw-ft-children">${renderFolderTree(pid, f, activeDocId, query, depth + 1)}</div>`}
    </div>`;
  }
  for (const d of node.files) {
    const isSel = d.id === activeDocId && S.docsMode === "tree";
    out += `<button class="kw-ft-file${isSel ? " is-active" : ""}" type="button" aria-current="${isSel ? "page" : "false"}" data-doc-act="select" data-id="${esc(pid)}" data-doc="${esc(d.id)}">
      <span class="kw-ft-file-ic" aria-hidden="true">${ic(KIND_ICON[d.kind] || "file-text", "ic14")}</span>
      <span class="kw-ft-file-name">${esc(d.title || "Untitled")}</span>
      ${docStatusTag(d)}
    </button>`;
  }
  return out;
}

function collectFolderPaths(node, acc = []) {
  for (const f of node.children.values()) {
    acc.push(f.path);
    collectFolderPaths(f, acc);
  }
  return acc;
}

function hasAnyFiles(node) {
  if (node.files.length) return true;
  for (const c of node.children.values()) if (hasAnyFiles(c)) return true;
  return false;
}

/* Status Matrix view */
function renderStatusMatrix(pid, docs) {
  return `<div class="kw-status-bar">
    <div class="kw-seg" role="group" aria-label="Docs view">
      <button type="button" data-doc-act="mode" data-id="${esc(pid)}" data-v="tree">Tree</button>
      <button type="button" class="is-active" aria-pressed="true" data-doc-act="mode" data-id="${esc(pid)}" data-v="status">Status matrix</button>
    </div>
    <div class="kw-search-wrap">
      ${ic("search", "ic14 kw-search-ic")}
      <input class="kw-search" id="doc-search" type="search" value="${esc(S.docQuery)}" placeholder="Filter documents & paths…" aria-label="Filter documents">
    </div>
    <div class="kw-bar-end">
      <button class="btn primary sm" type="button" data-doc-act="quick-new" data-id="${esc(pid)}" data-folder="product">${ic("plus", "ic14")}New document</button>
    </div>
  </div>
  <div class="kw-matrix-wrap">
    <table class="kw-tbl">
      <thead><tr><th>Document</th><th>Canonical path</th><th>Version</th><th>Status</th><th>Tasks</th><th>Updated</th></tr></thead>
      <tbody>${docs.map((d) => {
        const v = latestVersion(d);
        const tasks = v ? versionTasks(d, v.version) : [];
        const dn = tasks.filter(isFinished).length;
        const pct = tasks.length ? Math.round((dn / tasks.length) * 100) : 0;
        return `<tr>
          <td><button class="kw-tbl-btn" type="button" data-doc-act="select" data-id="${esc(pid)}" data-doc="${esc(d.id)}"><b>${esc(d.title)}</b>${d.summary ? `<span class="kw-tbl-sub">${esc(d.summary)}</span>` : ""}</button></td>
          <td><code class="kw-path-code">${esc(fullRepoPath(d))}</code></td>
          <td class="num">${v ? `v${v.version}${hasUnissued(d) ? ` <span class="kw-badge is-warn">Unissued</span>` : ""}` : "—"}</td>
          <td>${docStatusTag(d) || `<span class="kw-badge is-muted">${esc(kindTitle(pid, d.kind))}</span>`}</td>
          <td class="num">${tasks.length ? `<span class="kw-prog-inline"><span class="kw-prog-mini"><i style="width:${pct}%;background:${pct === 100 ? "var(--tone-ok)" : "var(--tone-warn)"}"></i></span>${dn}/${tasks.length}</span>` : "—"}</td>
          <td class="kw-muted">${esc(d.updated)}</td>
        </tr>`;
      }).join("")}</tbody>
    </table>
  </div>`;
}

/* Right Inspector (collapsed by default — opens via Info / N/M tasks) */
function renderInspector(e) {
  const v = latestVersion(e);
  const tasks = v ? versionTasks(e, v.version) : [];
  const doneCount = tasks.filter(isFinished).length;
  const pct = tasks.length ? Math.round((doneCount / tasks.length) * 100) : 0;
  const feat = e.feature_id ? getFeature(e.feature_id) : null;
  const derived = (v?.derived || []).map(([id, n]) => { const src = getEntry(id); return src ? `${src.title} v${n}` : ""; }).filter(Boolean);

  return `<aside class="kw-inspector" aria-label="Document details">
    <div class="kw-insp-sec">
      <div class="kw-insp-h"><span>Desired state</span><button class="btn ghost icon sm" type="button" aria-label="Close inspector" data-doc-act="toggle-insp" data-id="${esc(e.project_id)}">${ic("x", "ic14")}</button></div>
      ${v ? `
        <div class="kw-insp-row"><b>v${v.version} · Issued ${esc(v.at)}</b>${docStatusTag(e)}</div>
        ${derived.length ? `<p class="kw-insp-note">Derived from <b>${esc(derived.join(", "))}</b></p>` : ""}
        <div class="kw-prog" role="progressbar" aria-valuenow="${pct}" aria-valuemin="0" aria-valuemax="100"><i style="width:${pct}%;background:${pct === 100 ? "var(--tone-ok)" : "var(--tone-warn)"}"></i></div>
        <p class="kw-insp-note num">${doneCount} of ${tasks.length} realizing tasks done</p>
        ${tasks.map((w) => `<a class="kw-task-pill" href="#/projects/${esc(w.proj)}/work?item=${encodeURIComponent(w.id)}"><span class="${isFinished(w) ? "is-ok" : "is-open"}">${ic(isFinished(w) ? "check-circle" : "clock", "ic14")}</span><span><b>${esc(w.id)}</b> ${esc(w.title)}</span></a>`).join("")}
      ` : `<p class="kw-insp-note">${isVersioned(e.project_id, e.kind) ? "Draft — not issued yet. Click Issue v1 when ready for agents." : "Unversioned project document."}</p>`}
    </div>
    <div class="kw-insp-sec">
      <div class="kw-insp-h">Code links (${e.code_links.length})</div>
      ${e.code_links.length ? e.code_links.map((c) => `<div class="kw-code-link"><code>${esc(c.path)}${c.symbol ? `#${esc(c.symbol)}` : ""}</code>${c.note ? `<span class="kw-insp-note">${esc(c.note)}</span>` : ""}</div>`).join("") : `<p class="kw-insp-note">None linked</p>`}
    </div>
    <div class="kw-insp-sec">
      <div class="kw-insp-h">File &amp; revision</div>
      <dl class="kw-kv">
        <dt>Repo path</dt><dd><code>${esc(fullRepoPath(e))}</code></dd>
        <dt>Kind</dt><dd>${esc(kindTitle(e.project_id, e.kind))}</dd>
        ${feat ? `<dt>Feature</dt><dd><a class="alink" href="#/projects/${esc(e.project_id)}/features/${esc(feat.id)}">${esc(featureRef(feat))}</a></dd>` : ""}
        <dt>Owner</dt><dd>${ownerHtml(e.owner) || "No owner"}</dd>
        <dt>Revision</dt><dd class="num">rev ${e.revision} · ${esc(e.updated)}</dd>
      </dl>
    </div>
    <div class="kw-insp-sec">
      <div class="kw-insp-h">History (${e.history.length})</div>
      ${e.history.slice(0, 5).map((r) => `<div class="kw-hist-item">
        <div class="kw-hist-top"><b class="num">rev ${r.rev}</b><span>${esc(M[r.by]?.name || r.by)} · ${esc(r.at)}</span>${r.auto ? `<span class="kw-tess-mini">${ic("sparkle", "ic12")}Tess</span>` : ""}</div>
        <p>${esc(r.note)}</p>
      </div>`).join("")}
    </div>
  </aside>`;
}

function renderDiffBox(e) {
  const v = latestVersion(e);
  if (!v || !hasUnissued(e) || !S.docShowDiff) return "";
  const rows = lineDiff(v.body, blocksToMd(S.docEditor.blocks)).filter(([op, l]) => op !== " " && l.trim());
  return `<div class="kw-diff-box">
    <div class="kw-diff-hd"><span>Unissued changes vs issued v${v.version}</span><span class="num">rev ${e.revision}</span></div>
    ${rows.length ? rows.map(([op, line]) => `<div class="kw-diff-line ${op === "+" ? "is-add" : "is-del"}"><span>${op === "+" ? "+" : "−"}</span><span>${esc(line)}</span></div>`).join("") : `<div class="kw-diff-line"><span>·</span><span>Metadata updated.</span></div>`}
  </div>`;
}

function pageDocs(pid, sub) {
  if (sub === "processes" || sub === "standards") {
    location.replace(`#/projects/${encodeURIComponent(pid)}/processes`);
    return "";
  }
  const all = projectAllDocs(pid);
  const q = S.docQuery.trim().toLowerCase();
  const filtered = q ? all.filter((e) => [e.title, e.summary, e.path, e.kind].join(" ").toLowerCase().includes(q)) : all;

  if (!all.length) {
    return `<div class="kw-empty">${empty("files", "No documents yet", "Create your first project document — real folders and live Markdown blocks stay in sync with Git.", "", `<button class="btn primary" type="button" data-doc-act="quick-new" data-id="${esc(pid)}" data-folder="product">${ic("plus", "ic16")}New document</button>`)}</div>`;
  }
  if (S.docsMode === "status") return renderStatusMatrix(pid, filtered);

  // Resolve selected doc (URL sub takes precedence, otherwise remembered selection for this project)
  let active = (sub && getEntry(sub)?.project_id === pid ? getEntry(sub) : null)
    || (S.docSelected[pid] && getEntry(S.docSelected[pid])?.project_id === pid ? getEntry(S.docSelected[pid]) : null)
    || filtered[0] || all[0];
  if (active) {
    S.docSelected[pid] = active.id;
    loadDocEditor(active);
  }
  const ed = S.docEditor;
  const v = active ? latestVersion(active) : null;
  const unissued = active && hasUnissued(active);
  const tasks = v ? versionTasks(active, v.version) : [];
  const doneCount = tasks.filter(isFinished).length;
  const dp = projectDevProcess(pid);
  const tree = buildDocTree(pid, filtered);
  const folderPaths = collectFolderPaths(tree);
  const anyExpanded = folderPaths.some((p) => !S.docCollapsed[`${pid}:${p}`]);
  const treeW = storedDocTreeWidth();

  return `<div class="kw-workspace kw-docs-split${S.docInspectorOpen ? " has-insp" : ""}" style="--kw-tree-w: ${treeW}px">
    <aside class="kw-tree-pane" aria-label="Project folders and documents">
      <div class="kw-tree-head">
        <div class="kw-seg" role="group" aria-label="Docs view">
          <button type="button" class="is-active" aria-pressed="true" data-doc-act="mode" data-id="${esc(pid)}" data-v="tree">Tree</button>
          <button type="button" data-doc-act="mode" data-id="${esc(pid)}" data-v="status">Status</button>
        </div>
        <div class="kw-tree-acts">
          <button class="btn ghost icon sm" type="button" title="${anyExpanded ? "Collapse all folders" : "Expand all folders"}" aria-label="${anyExpanded ? "Collapse all folders" : "Expand all folders"}" data-doc-act="toggle-all-folders" data-id="${esc(pid)}" data-v="${anyExpanded ? "collapse" : "expand"}">${ic(anyExpanded ? "chev-downup" : "chev-updown", "ic14")}</button>
          <button class="btn ghost icon sm" type="button" title="New folder" aria-label="New folder" data-doc-act="new-folder" data-id="${esc(pid)}">${ic("folder", "ic14")}</button>
          <button class="btn primary sm" type="button" data-doc-act="quick-new" data-id="${esc(pid)}" data-folder="${esc(projectSections(pid)[0]?.path || "product")}">${ic("plus", "ic14")}New</button>
        </div>
      </div>
      <div class="kw-search-wrap is-full">
        ${ic("search", "ic14 kw-search-ic")}
        <input class="kw-search" id="doc-search" type="search" value="${esc(S.docQuery)}" placeholder="Filter files & folders…" aria-label="Filter documents">
      </div>
      <div class="kw-tree-list">${renderFolderTree(pid, tree, active?.id, q, 0)}</div>
      <div class="kw-tree-foot">
        <span>${dp ? esc(dp.name) : "Standard folders"}</span>
        ${dp ? `<a class="alink" href="#/organization/development-processes?open=${encodeURIComponent(dp.id)}">Inspect</a>` : ""}
      </div>
      <div class="kw-tree-resize" role="separator" aria-orientation="vertical" aria-label="Resize folder tree" aria-description="Drag, or use the arrow keys. Double-click to reset." aria-valuemin="${DOC_TREE_MIN}" aria-valuemax="${DOC_TREE_MAX}" aria-valuenow="${treeW}" tabindex="0"><span class="kw-tree-resize-tip" aria-hidden="true">Resize tree</span></div>
    </aside>

    <div class="kw-canvas-col">
      ${active ? `
        <div class="kw-doc-topbar">
          <div class="kw-doc-path" title="${esc(fullRepoPath(active))}">${ic("file-text", "ic14")}<code>${esc(fullRepoPath(active))}</code><span class="kw-dot">·</span><span class="num">rev ${active.revision}</span>${docStatusTag(active)}</div>
          <div class="kw-doc-actions">
            ${isVersioned(pid, active.kind) && !v ? `<button class="btn primary sm" type="button" data-doc-act="issue" data-id="${esc(active.id)}">Issue v1</button>` : ""}
            <button class="btn outline sm${S.docRawMd ? " is-active" : ""}" type="button" data-doc-act="toggle-raw" data-id="${esc(active.id)}">${ic("terminal", "ic14")}${S.docRawMd ? "Block view" : "Markdown"}</button>
            <button class="btn outline sm${S.docInspectorOpen ? " is-active" : ""}" type="button" aria-pressed="${S.docInspectorOpen}" data-doc-act="toggle-insp" data-id="${esc(pid)}">${ic("info", "ic14")}${tasks.length ? `${doneCount}/${tasks.length} tasks` : "Info"}</button>
          </div>
        </div>
        <div class="kw-canvas-scroll" data-bn-paste-zone="doc">
          <div class="kw-doc-max">
            ${unissued ? `<div class="kw-unissued-banner" role="status">
              <div><strong>Unissued edits since v${v.version}</strong> — agents still read v${v.version} until you issue v${v.version + 1}.</div>
              <div class="kw-banner-acts">
                <button class="btn outline sm${S.docShowDiff ? " is-active" : ""}" type="button" data-doc-act="toggle-diff" data-id="${esc(active.id)}">${S.docShowDiff ? "Hide diff" : `Diff vs v${v.version}`}</button>
                <button class="btn primary sm" type="button" data-doc-act="issue" data-id="${esc(active.id)}">Issue v${v.version + 1}</button>
              </div>
            </div>` : ""}
            ${renderDiffBox(active)}

            <input class="bn-title" value="${esc(ed.title)}" placeholder="Untitled document" data-doc-field="title" aria-label="Document title">
            <div class="bn-summary-row">
              <input class="bn-summary" value="${esc(ed.summary)}" placeholder="One-line summary for index.yaml (or let Tess auto-fill)…" data-doc-field="summary" aria-label="Document summary">
              <button class="kw-tess-pill" type="button" data-doc-act="auto-summary" data-id="${esc(active.id)}">${ic("sparkle", "ic12")}Auto-summary</button>
            </div>

            ${S.docRawMd
              ? `<textarea class="kw-raw-md" data-doc-raw="1" aria-label="Raw Markdown source">${esc(blocksToMd(ed.blocks))}</textarea>`
              : `${renderBlockList("doc", ed.blocks, { slashBlockId: ed.slashBlockId, blockMenuId: ed.blockMenuId })}
                 <div class="bn-hint">
                   <span>Click any block to edit live</span><span>·</span>
                   <span>Type <code>/</code> for blocks or paste an image (<code>⌘V</code>)</span>
                   <button class="btn ghost sm" type="button" data-doc-act="insert-mermaid" data-id="${esc(active.id)}">${ic("chart", "ic14")}+ Mermaid</button>
                   <button class="btn ghost sm" type="button" data-doc-act="insert-image" data-id="${esc(active.id)}">${ic("image", "ic14")}+ Paste image demo</button>
                 </div>`}
          </div>
        </div>
        ${ed.dirty ? `<div class="kw-tess-savebar">
          <span class="kw-tess-pill is-static">${ic("sparkle", "ic12")}Tess auto-note</span>
          <input class="kw-tess-input" value="${esc(ed.tessNote)}" data-doc-tess-note="1" aria-label="Auto-generated change note">
          <div class="kw-save-acts">
            <button class="btn outline sm" type="button" data-doc-act="discard" data-id="${esc(active.id)}">Discard</button>
            <button class="btn primary sm" type="button" data-doc-act="save-live" data-id="${esc(active.id)}">Save rev ${active.revision + 1}</button>
          </div>
        </div>` : ""}
      ` : ""}
    </div>
    ${S.docInspectorOpen && active ? renderInspector(active) : ""}
  </div>`;
}

/* Legacy helpers kept for callers (project-tabs.js, feature-docs.js, projects.js) */
function docRow(e, showFeature = false) {
  return `<li class="linked plan-row proc-row doc-row">
    <span class="proc-row-ic" aria-hidden="true">${ic(KIND_ICON[e.kind] || "file-text", "ic20")}</span>
    <div class="grow"><p class="rt"><a class="stretch" href="${docHref(e)}">${esc(e.title)}</a></p>
      ${e.summary ? `<p class="dev-summary">${esc(e.summary)}</p>` : ""}
      <div class="meta">${showFeature && e.feature_id ? `<span>${esc(featureLabel(e.feature_id))}</span>` : ""}<span>rev ${e.revision}</span>${ownerHtml(e.owner)}<code class="proc-key">${esc(fullRepoPath(e))}</code></div></div>
    <div class="proc-badges">${docStatusTag(e)}</div>${ic("chev-right", "ic20 chev")}</li>`;
}
const historyHtml = (list) => `<ol class="proc-history" role="list">${list.map((r) => `<li><span class="proc-rev">rev ${r.rev}</span>${av(r.by, 24)}<span class="proc-hist-t"><b>${esc(M[r.by]?.name || r.by)}</b> ${esc(r.note)}</span><time>${esc(r.at)}</time></li>`).join("")}</ol>`;
const setDocsExtra = () => {};
const docsSectionBar = () => "";
function docCrumbs(pid, sub) {
  if (!sub) return [[null, "Docs"]];
  const e = getEntry(sub);
  return [[`#/projects/${pid}/docs`, "Docs"], [null, e ? e.title : "Not found"]];
}
const docsCount = (pid) => projectAllDocs(pid).length;

export { buildDocTree, collectFolderPaths, docCrumbs, docHref, docRow, docsCount, docsSectionBar, historyHtml, loadDocEditor, pageDocs, setDocsExtra, syncDocDirty };
