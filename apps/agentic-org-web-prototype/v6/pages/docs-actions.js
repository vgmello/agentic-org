/* Interactive controller for Project › Docs (Concept A): real nested folders, live BlockNote editing,
   clipboard paste-image with skeleton shimmer loader, inline Mermaid diagrams, and Tess auto change notes. */
import {
  createEntry, folderLabel, getEntry, isVersioned, issueVersion, kindTitle, latestVersion,
  projectAllDocs, projectSections, registerFolderLabel, saveEntry, saveFeatureDefinition, toSnakeSlug, treeEntries,
} from "../docs-data.js";
import { featureRef, getFeature } from "../plan-data.js";
import { closeSheet, openDialog, setSheetReturn } from "../shell/dialogs.js";
import { render } from "../shell/router.js";
import { S } from "../state.js";
import { esc, ic, toast } from "../ui.js";
import { blocksToMd, insertImageWithSkeleton, mdToBlocks, mkBlock, tessSummarizeDiff } from "./block-editor.js";
import { buildDocTree, collectFolderPaths, loadDocEditor, syncDocDirty } from "./docs.js";

const cancelBtn = '<button class="btn outline" type="button" data-act="close-sheet">Cancel</button>';
const focusLater = (sel) => requestAnimationFrame(() => document.querySelector(sel)?.focus());

function saveLiveDoc(docId) {
  const e = getEntry(docId);
  if (!e) return;
  const ed = S.docEditor;
  const title = ed.title.trim() || "Untitled document";
  const nextMd = blocksToMd(ed.blocks);
  const summary = ed.summary.trim() || nextMd.split("\n").find((l) => l.trim() && !l.startsWith("#") && !l.startsWith("```"))?.slice(0, 110) || `Specification for ${title}.`;
  const note = ed.tessNote.trim() || tessSummarizeDiff(e.body, nextMd, title);
  // Update canonical snake_case filename if still untitled
  if (e.path.endsWith("/untitled.md") && title !== "Untitled document") {
    e.path = e.path.replace(/\/untitled\.md$/, `/${toSnakeSlug(title)}.md`);
  }
  saveEntry(e.id, { title, summary, body: nextMd }, note, true);
  ed.dirty = false;
  ed.title = e.title;
  ed.summary = e.summary;
  render(false);
  toast(`Saved rev ${e.revision} · Tess recorded change note`, "check-circle");
}

function quickCreateDoc(pid, folderPath) {
  const segs = String(folderPath || "product").split("/").filter(Boolean);
  const root = segs[0] || "product";
  const kind = root === "technical" ? "technical-dss" : root === "product" ? "product-dss" : root === "decisions" ? "decision" : root === "reports" ? "report" : "design";
  const created = createEntry(pid, {
    kind, owner: "you", title: "", summary: "",
    path: `${segs.join("/")}/untitled.md`,
    status: isVersioned(pid, kind) ? "draft" : "current",
    body: "## Purpose\nDescribe the outcome or contract here.\n\n- Type / for headings, checklists, code, Mermaid diagrams, or paste an image (⌘V).",
  });
  S.docCollapsed[`${pid}:${segs.join("/")}`] = false;
  S.docsMode = "tree";
  S.docSelected[pid] = created.id;
  S.docEditor.docId = null;
  loadDocEditor(created);
  render(false);
  focusLater(".bn-title");
  toast(`Created in docs/${segs.join("/")}/`, "check-circle");
}

function openNewFolder(trigger, pid) {
  const roots = projectSections(pid);
  openDialog(trigger, "New folder", "Give the folder a clean display name; its lowercase snake_case slug is generated automatically for Git.",
    `<form class="work-task-form plan-form" id="doc-folder-form" data-doc-form="new-folder" data-id="${esc(pid)}" novalidate>
      <label>Parent folder<select class="field" name="parent">${roots.map((s) => `<option value="${esc(s.path)}">${esc(s.title)} (docs/${esc(s.path)}/)</option>`).join("")}</select></label>
      <label>Folder display name<input class="field" name="label" required autocomplete="off" placeholder="e.g. Notifications & Alerts"><span class="plan-hint" id="folder-slug-hint">Repo path: <code>docs/${esc(roots[0]?.path || "product")}/notifications_and_alerts/</code></span></label>
    </form>`,
    cancelBtn + `<button class="btn primary" type="submit" form="doc-folder-form">Create folder</button>`);
  document.querySelector(".sheet")?.classList.add("plan-dialog");
  focusLater("#doc-folder-form input[name=label]");
}

function submitNewFolder(form) {
  const pid = form.dataset.id;
  const label = form.elements.label.value.trim();
  if (!label) { form.elements.label.setCustomValidity("Enter a folder name."); form.elements.label.reportValidity(); return; }
  const parent = form.elements.parent.value;
  const slug = toSnakeSlug(label);
  registerFolderLabel(slug, label);
  const fullPath = `${parent}/${slug}`;
  const list = (S.docCustomFolders[pid] ||= []);
  if (!list.some((x) => x.path === fullPath)) list.push({ path: fullPath, label });
  S.docCollapsed[`${pid}:${parent}`] = false;
  setSheetReturn(null); closeSheet(); render(false);
  toast(`Created folder "${label}" (docs/${fullPath}/)`, "check-circle");
}

function openIssue(trigger, id) {
  const e = getEntry(id), v = latestVersion(e), next = (v?.version || 0) + 1;
  const sources = treeEntries(e.project_id).filter((o) => o.id !== e.id && latestVersion(o));
  const autoNote = e.history[0]?.note || `Issued ${e.title} v${next}`;
  openDialog(trigger, `Issue ${e.title} v${next}?`, `Fixes rev ${e.revision} as desired state v${next}. Tasks reconcile against this issued version.`,
    `<form class="work-task-form plan-form" id="doc-form" data-doc-form="issue" data-id="${esc(id)}" novalidate>
      <label>Release note <span class="kw-tess-mini">${ic("sparkle", "ic12")}Pre-filled by Tess</span><input class="field" name="note" value="${esc(autoNote)}" required autocomplete="off"></label>
      ${sources.length ? `<fieldset class="plan-pick"><legend class="plan-hint">Derived from (optional)</legend><ul role="list">${sources.map((o) => `<li><label><input type="checkbox" name="derived" value="${esc(o.id)}"><span class="plan-pick-ref">v${latestVersion(o).version}</span><span class="plan-pick-t">${esc(o.title)}<span class="plan-pick-note">${esc(kindTitle(o.project_id, o.kind))}</span></span></label></li>`).join("")}</ul></fieldset>` : ""}
    </form>`,
    cancelBtn + `<button class="btn primary" type="submit" form="doc-form">Issue v${next}</button>`);
  document.querySelector(".sheet")?.classList.add("plan-dialog");
  focusLater("#doc-form input[name=note]");
}

function submitIssue(form) {
  const note = form.elements.note.value.trim();
  if (!note) { form.elements.note.setCustomValidity("Say what this version changes."); form.elements.note.reportValidity(); return; }
  const derived = [...form.querySelectorAll('input[name="derived"]:checked')].map((i) => [i.value, latestVersion(getEntry(i.value)).version]);
  const version = issueVersion(form.dataset.id, note, derived);
  S.docShowDiff = false;
  setSheetReturn(null); closeSheet(); render(false);
  toast(`Issued v${version}. Agents reconcile against it from their next turn.`, "check-circle");
}

function saveFeatureEdit(form) {
  const f = getFeature(form.dataset.id);
  saveFeatureDefinition(f, form.elements.body.value, form.elements.note.value.trim() || "Definition edited");
  S.featureEditing = null; render(false);
  toast(`${featureRef(f)} definition saved.`, "check-circle");
}

function mountInlineSaveBar(docId) {
  const e = getEntry(docId);
  if (!e || !S.docEditor.dirty) return;
  const col = document.querySelector(".kw-canvas-col");
  if (!col) return;
  const existing = col.querySelector(".kw-tess-savebar");
  if (existing) {
    const inp = existing.querySelector("[data-doc-tess-note]");
    if (inp && document.activeElement !== inp) inp.value = S.docEditor.tessNote;
    return;
  }
  const bar = document.createElement("div");
  bar.className = "kw-tess-savebar";
  bar.innerHTML = `<span class="kw-tess-pill is-static">${ic("sparkle", "ic12")}Tess auto-note</span>
    <input class="kw-tess-input" value="${esc(S.docEditor.tessNote)}" data-doc-tess-note="1" aria-label="Auto-generated change note">
    <div class="kw-save-acts">
      <button class="btn outline sm" type="button" data-doc-act="discard" data-id="${esc(e.id)}">Discard</button>
      <button class="btn primary sm" type="button" data-doc-act="save-live" data-id="${esc(e.id)}">Save rev ${e.revision + 1}</button>
    </div>`;
  col.appendChild(bar);
}

/* Doc actions */
const DOC_CLICK = {
  mode: (_id, t) => { S.docsMode = t.dataset.v; render(false); },
  select: (pid, t) => {
    S.docsMode = "tree";
    S.docSelected[pid] = t.dataset.doc;
    S.docEditor.docId = null;
    render(false);
  },
  "toggle-folder": (pid, t) => { const k = `${pid}:${t.dataset.folder}`; S.docCollapsed[k] = !S.docCollapsed[k]; render(false); },
  "toggle-all-folders": (pid, t) => {
    const collapse = t.dataset.v === "collapse";
    const paths = collectFolderPaths(buildDocTree(pid, projectAllDocs(pid)));
    for (const p of paths) S.docCollapsed[`${pid}:${p}`] = collapse;
    render(false);
  },
  "quick-new": (pid, t) => quickCreateDoc(pid, t.dataset.folder),
  "new-folder": (pid, t) => openNewFolder(t, pid),
  "toggle-insp": () => { S.docInspectorOpen = !S.docInspectorOpen; render(false); },
  "toggle-raw": () => { S.docRawMd = !S.docRawMd; render(false); },
  "toggle-diff": () => { S.docShowDiff = !S.docShowDiff; render(false); },
  "auto-summary": (id) => {
    const e = getEntry(id);
    if (!e) return;
    const first = S.docEditor.blocks.find((b) => b.type === "p" && b.text.trim())?.text || S.docEditor.title;
    S.docEditor.summary = first.slice(0, 110);
    syncDocDirty(e);
    render(false);
    toast("Tess drafted one-line summary for index.yaml", "check-circle");
  },
  "insert-mermaid": (id) => {
    const e = getEntry(id);
    S.docEditor.blocks.push(mkBlock("mermaid", "sequenceDiagram\n  User->>App: edit document\n  App->>Tess: summarize diff\n  Tess-->>Git: commit rev + index.yaml", { editingSrc: false }));
    syncDocDirty(e);
    render(false);
  },
  "insert-image": (id) => {
    const e = getEntry(id);
    insertImageWithSkeleton(S.docEditor.blocks, S.docEditor.blocks.length - 1, { caption: "Pasted UI wireframe" }, (_blk, loaded) => {
      syncDocDirty(e);
      render(false);
      if (loaded) toast("Image uploaded & embedded as Markdown", "check-circle");
    });
  },
  discard: (id) => { S.docEditor.docId = null; loadDocEditor(getEntry(id)); render(false); },
  "save-live": (id) => saveLiveDoc(id),
  issue: (id, t) => openIssue(t, id),
  new: (id, t) => quickCreateDoc(id, t.dataset.section || "product"),
  "feature-edit": (id) => { S.featureEditing = id; render(false); focusLater("#feature-def-form textarea"); },
  "feature-cancel": () => { S.featureEditing = null; render(false); },
};

/* Shared BlockNote gutter/slash actions for namespace "doc" */
function handleDocBlockAction(act, bid, v) {
  const ed = S.docEditor;
  const e = getEntry(ed.docId);
  if (!e) return;
  const i = ed.blocks.findIndex((b) => b.id === bid);
  if (act === "add") {
    const nb = mkBlock("p", "");
    ed.blocks.splice(i + 1, 0, nb);
    ed.slashBlockId = nb.id;
    ed.blockMenuId = null;
    syncDocDirty(e); render(false);
    focusLater(`[data-bn-edit="${nb.id}"]`);
  } else if (act === "menu") {
    ed.blockMenuId = ed.blockMenuId === bid ? null : bid;
    ed.slashBlockId = null;
    render(false);
  } else if (act === "turn-slash") {
    ed.blockMenuId = null;
    ed.slashBlockId = bid;
    render(false);
  } else if (act === "up" && i > 0) {
    [ed.blocks[i - 1], ed.blocks[i]] = [ed.blocks[i], ed.blocks[i - 1]];
    ed.blockMenuId = null; syncDocDirty(e); render(false);
  } else if (act === "down" && i >= 0 && i < ed.blocks.length - 1) {
    [ed.blocks[i + 1], ed.blocks[i]] = [ed.blocks[i], ed.blocks[i + 1]];
    ed.blockMenuId = null; syncDocDirty(e); render(false);
  } else if (act === "del") {
    if (ed.blocks.length > 1) ed.blocks.splice(i, 1);
    ed.blockMenuId = null; syncDocDirty(e); render(false);
  } else if (act === "toggle-mmd" && i >= 0) {
    ed.blocks[i].editingSrc = !ed.blocks[i].editingSrc;
    render(false);
  } else if (act === "slash-pick" && i >= 0) {
    const b = ed.blocks[i];
    ed.slashBlockId = null;
    if (v === "image") {
      if (b.text === "/" || !b.text.trim()) ed.blocks.splice(i, 1);
      insertImageWithSkeleton(ed.blocks, Math.max(-1, i - 1), { caption: "Embedded screenshot" }, (_blk, loaded) => {
        syncDocDirty(e); render(false);
        if (loaded) toast("Image uploaded & embedded as Markdown", "check-circle");
      });
      return;
    }
    b.type = v;
    if (b.text === "/") b.text = "";
    if (v === "mermaid" && !b.text.trim()) { b.text = "sequenceDiagram\n  User->>App: action\n  App->>Office: command\n  Office-->>App: committed"; b.editingSrc = false; }
    if (v === "check") b.checked = false;
    syncDocDirty(e); render(false);
    focusLater(`[data-bn-edit="${b.id}"]`);
  }
}

document.addEventListener("click", (e) => {
  const bn = e.target.closest?.("[data-bn-act]");
  if (bn && bn.dataset.ns === "doc") { handleDocBlockAction(bn.dataset.bnAct, bn.dataset.bid, bn.dataset.v); return; }
  const t = e.target.closest?.("[data-doc-act]");
  if (t && Object.hasOwn(DOC_CLICK, t.dataset.docAct)) { DOC_CLICK[t.dataset.docAct](t.dataset.id, t); return; }
  if ((S.docEditor.slashBlockId || S.docEditor.blockMenuId) && !e.target.closest?.(".bn-slash-menu")) {
    S.docEditor.slashBlockId = null; S.docEditor.blockMenuId = null; render(false);
  }
});

document.addEventListener("submit", (e) => {
  const form = e.target.closest?.("form[data-doc-form]");
  if (!form) return;
  e.preventDefault();
  if (form.dataset.docForm === "new-folder") submitNewFolder(form);
  else if (form.dataset.docForm === "issue") submitIssue(form);
  else if (form.dataset.docForm === "feature") saveFeatureEdit(form);
});

document.addEventListener("input", (e) => {
  const t = e.target;
  if (t.id === "doc-search") { S.docQuery = t.value; render(false); return; }
  if (t.form?.id === "doc-folder-form") {
    t.setCustomValidity?.("");
    const hint = document.getElementById("folder-slug-hint");
    if (hint) {
      const parent = t.form.elements.parent.value;
      const slug = toSnakeSlug(t.form.elements.label.value || "new_folder");
      hint.innerHTML = `Repo path: <code>docs/${esc(parent)}/${esc(slug)}/</code>`;
    }
    return;
  }
  const ed = S.docEditor;
  const cur = getEntry(ed.docId);
  if (!cur) return;
  if (t.dataset?.docField === "title") { ed.title = t.value; syncDocDirty(cur); mountInlineSaveBar(cur.id); return; }
  if (t.dataset?.docField === "summary") { ed.summary = t.value; syncDocDirty(cur); mountInlineSaveBar(cur.id); return; }
  if (t.dataset?.docTessNote) { ed.tessNote = t.value; return; }
  if (t.dataset?.docRaw) { ed.blocks = mdToBlocks(t.value); syncDocDirty(cur); mountInlineSaveBar(cur.id); return; }
  if (t.dataset?.bnMmd && t.dataset.ns === "doc") {
    const b = ed.blocks.find((x) => x.id === t.dataset.bnMmd);
    if (b) { b.text = t.value; syncDocDirty(cur); mountInlineSaveBar(cur.id); }
    return;
  }
  if (t.dataset?.bnCap && t.dataset.ns === "doc") {
    const b = ed.blocks.find((x) => x.id === t.dataset.bnCap);
    if (b) { b.text = t.value; syncDocDirty(cur); mountInlineSaveBar(cur.id); }
    return;
  }
  if (t.dataset?.bnEdit && t.dataset.ns === "doc") {
    const b = ed.blocks.find((x) => x.id === t.dataset.bnEdit);
    if (b) {
      b.text = t.textContent;
      syncDocDirty(cur);
      if (b.text === "/") { ed.slashBlockId = b.id; render(false); return; }
      if (ed.slashBlockId === b.id && !b.text.startsWith("/")) { ed.slashBlockId = null; render(false); return; }
      mountInlineSaveBar(cur.id);
    }
  }
});

document.addEventListener("change", (e) => {
  const t = e.target;
  if (t.dataset?.bnCheck && t.dataset.ns === "doc") {
    const b = S.docEditor.blocks.find((x) => x.id === t.dataset.bnCheck);
    const cur = getEntry(S.docEditor.docId);
    if (b && cur) { b.checked = t.checked; syncDocDirty(cur); render(false); }
  }
});

/* Real clipboard image paste (`Cmd+V`) -> skeleton shimmer -> embedded inline image! */
document.addEventListener("paste", (e) => {
  if (!e.target.closest?.('[data-bn-paste-zone="doc"]')) return;
  const items = [...(e.clipboardData?.items || [])];
  const imgItem = items.find((it) => it.type.startsWith("image/"));
  if (!imgItem) return;
  e.preventDefault();
  const file = imgItem.getAsFile();
  const cur = getEntry(S.docEditor.docId);
  if (!cur) return;
  const activeBid = e.target.dataset?.bnEdit;
  const idx = activeBid ? S.docEditor.blocks.findIndex((b) => b.id === activeBid) : S.docEditor.blocks.length - 1;
  const reader = new FileReader();
  reader.onload = () => {
    insertImageWithSkeleton(S.docEditor.blocks, idx, { caption: file?.name || "Pasted image", fileName: file?.name, dataUrl: reader.result }, (_blk, loaded) => {
      syncDocDirty(cur);
      render(false);
      if (loaded) toast("Pasted image embedded as Markdown", "check-circle");
    });
  };
  if (file) reader.readAsDataURL(file);
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && (S.docEditor.slashBlockId || S.docEditor.blockMenuId)) {
    S.docEditor.slashBlockId = null; S.docEditor.blockMenuId = null; render(false); return;
  }
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s" && S.docEditor.dirty && S.docEditor.docId) {
    e.preventDefault(); saveLiveDoc(S.docEditor.docId); return;
  }
  if (e.key === "Enter" && !e.shiftKey && e.target.dataset?.bnEdit && e.target.dataset.ns === "doc") {
    e.preventDefault();
    const bid = e.target.dataset.bnEdit;
    const ed = S.docEditor;
    const i = ed.blocks.findIndex((b) => b.id === bid);
    const curB = ed.blocks[i];
    const nextType = (curB?.type === "bullet" || curB?.type === "check") ? curB.type : "p";
    const nb = mkBlock(nextType, "", nextType === "check" ? { checked: false } : {});
    ed.blocks.splice(i + 1, 0, nb);
    syncDocDirty(getEntry(ed.docId));
    render(false);
    focusLater(`[data-bn-edit="${nb.id}"]`);
  }
});

/* Resizable Docs folder tree sidebar (drag, arrow keys, double-click to reset) */
const DOC_TREE_KEY = "agentic-org.v6.docs.treeWidth";
const DOC_TREE_MIN = 220, DOC_TREE_DEFAULT = 336, DOC_TREE_MAX = 480, DOC_TREE_STEP = 16;

function maxTreeWidth(root) {
  const reserve = root.classList.contains("has-insp") ? 740 : 480;
  return Math.max(DOC_TREE_MIN, Math.min(DOC_TREE_MAX, root.clientWidth - reserve));
}
function applyTreeWidth(root, sep, px, persist = false) {
  const max = maxTreeWidth(root);
  const w = Math.round(Math.min(max, Math.max(DOC_TREE_MIN, px)));
  root.style.setProperty("--kw-tree-w", `${w}px`);
  sep.setAttribute("aria-valuenow", String(w));
  sep.setAttribute("aria-valuemax", String(max));
  if (persist) { try { localStorage.setItem(DOC_TREE_KEY, String(w)); } catch {} }
  return w;
}

document.addEventListener("pointerdown", (e) => {
  const sep = e.target.closest?.(".kw-tree-resize");
  const root = sep?.closest?.(".kw-docs-split");
  if (!sep || !root) return;
  e.preventDefault();
  try { sep.setPointerCapture?.(e.pointerId); } catch {}
  const left = root.getBoundingClientRect().left;
  let w = null;
  const move = (ev) => { w = applyTreeWidth(root, sep, ev.clientX - left, false); };
  const up = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", up);
    window.removeEventListener("pointercancel", up);
    root.classList.remove("is-resizing");
    if (w !== null) { try { localStorage.setItem(DOC_TREE_KEY, String(w)); } catch {} }
  };
  root.classList.add("is-resizing");
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", up, { once: true });
  window.addEventListener("pointercancel", up, { once: true });
});

document.addEventListener("dblclick", (e) => {
  const sep = e.target.closest?.(".kw-tree-resize");
  const root = sep?.closest?.(".kw-docs-split");
  if (!sep || !root) return;
  applyTreeWidth(root, sep, DOC_TREE_DEFAULT, false);
  try { localStorage.removeItem(DOC_TREE_KEY); } catch {}
});

document.addEventListener("keydown", (e) => {
  const sep = e.target.closest?.(".kw-tree-resize");
  const root = sep?.closest?.(".kw-docs-split");
  if (!sep || !root) return;
  const now = Math.round(sep.parentElement.getBoundingClientRect().width);
  const max = maxTreeWidth(root);
  const next = { ArrowRight: now + DOC_TREE_STEP, ArrowLeft: now - DOC_TREE_STEP, Home: DOC_TREE_MIN, End: max, Enter: DOC_TREE_DEFAULT }[e.key];
  if (next === undefined) return;
  e.preventDefault();
  applyTreeWidth(root, sep, next, e.key !== "Enter");
  if (e.key === "Enter") { try { localStorage.removeItem(DOC_TREE_KEY); } catch {} }
});
