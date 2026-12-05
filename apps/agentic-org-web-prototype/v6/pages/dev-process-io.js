/* Packaging, downloading, and importing a development process (doc-32 §2, dev_process.import / .export, PKG-16).
   Validates against contract schema v1 (closed field list, declared roles, skill role refs, built-in kind check,
   valid tabs, 5 MiB limit). Downloaded files re-import cleanly with a new ID as an editable Draft. */
import {
  DEV_PROCESSES, getDevProcess, importDevProcess, validateProcessFile, validateProcessForPackage,
} from "../devproc-data.js";
import { closeSheet, openDialog, setSheetReturn } from "../shell/dialogs.js";
import { render } from "../shell/router.js";
import { S } from "../state.js";
import { esc, ic, toast } from "../ui.js";
import { openDev } from "./dev-processes.js";

const cancelBtn = '<button class="btn outline" type="button" data-act="close-sheet">Cancel</button>';

let lastPackageData = null;
function openPackageDialog(trigger, id) {
  const d = getDevProcess(id);
  if (!d) return;
  const target = d.origin !== "built_in" && S.devEditor?.id === d.id && S.devEditor.draft ? { ...d, ...S.devEditor.draft } : d;
  const pkg = validateProcessForPackage(target);
  lastPackageData = { key: target.key, name: target.name, json: pkg.json, valid: pkg.valid };
  const unsavedNote = d.origin !== "built_in" && S.devEditor?.id === d.id && S.devEditor.dirty
    ? `<p class="kw-pkg-warn">${ic("info", "ic14")}Packaging includes unsaved edits. Save to commit rev ${(d.revision || 1) + 1} in Git.</p>` : "";

  openDialog(trigger, `Package ${target.name}`, `Portable process bundle (${target.key}.agentic-process) validated against contract schema v1.`,
    `<div class="kw-pkg-body">
      ${unsavedNote}
      <div class="kw-pkg-sec">
        <div class="kw-insp-h"><span>Contract validation</span><span class="kw-badge ${pkg.valid ? "is-ok" : "is-warn"}">${pkg.valid ? "Ready to package" : `${pkg.errors.length} issue(s)`}</span></div>
        <ul class="kw-pkg-checks" role="list">
          ${pkg.checks.map((c) => `<li class="${c.ok ? "is-ok" : "is-bad"}">${ic(c.ok ? "check-circle" : "warn", "ic14")}<span>${esc(c.text)}</span></li>`).join("")}
        </ul>
        ${pkg.errors.length ? `<div class="kw-pkg-errors">${pkg.errors.map((e) => `<p>${esc(e)}</p>`).join("")}</div>` : ""}
      </div>
      <div class="kw-pkg-sec">
        <div class="kw-insp-h"><span>Packaged files (${pkg.files.length})</span><span class="num">${(pkg.bytes / 1024).toFixed(1)} KiB</span></div>
        <div class="kw-pkg-files">${pkg.files.map((f) => `<code>${esc(f)}</code>`).join("")}</div>
      </div>
      <div class="kw-pkg-sec">
        <div class="kw-insp-h"><span>Package manifest preview</span><button class="btn ghost sm" type="button" data-dev-io="pkg-copy">${ic("copy", "ic14")}Copy JSON</button></div>
        <pre class="kw-pkg-pre"><code>${esc(pkg.json)}</code></pre>
      </div>
    </div>`,
    cancelBtn + `<button class="btn primary" type="button" data-dev-io="pkg-download"${pkg.valid ? "" : " disabled"}>${ic("download", "ic14")}Download .agentic-process</button>`);
  document.querySelector(".sheet")?.classList.add("plan-dialog", "kw-pkg-dialog");
}

function downloadLastPackage() {
  if (!lastPackageData || !lastPackageData.valid) return;
  const blob = new Blob([lastPackageData.json], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const a = Object.assign(document.createElement("a"), { href: url, download: `${lastPackageData.key}.agentic-process` });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
  toast(`Downloaded ${lastPackageData.key}.agentic-process`, "check-circle");
}

let importState = { text: "", bytes: 0, keyOverride: "", result: null };
function renderImportChecksHtml() {
  const res = importState.result;
  if (!res) return `<p class="kw-insp-note">Choose a <code>.agentic-process</code> / <code>.json</code> file or paste package JSON below to validate before importing.</p>`;
  return `<div class="kw-pkg-sec">
    <ul class="kw-pkg-checks" role="list">
      ${res.checks.map((c) => `<li class="is-ok">${ic("check-circle", "ic14")}<span>${esc(c)}</span></li>`).join("")}
      ${res.message ? `<li class="is-bad">${ic("warn", "ic14")}<span>${esc(res.message)}</span></li>` : ""}
    </ul>
  </div>`;
}

function refreshImportModal() {
  const box = document.getElementById("dev-import-status");
  const btn = document.getElementById("dev-import-submit");
  if (!box || !btn) return;
  importState.result = importState.text.trim() ? validateProcessFile(importState.text, importState.bytes, importState.keyOverride.trim() || undefined) : null;
  box.innerHTML = renderImportChecksHtml();
  btn.disabled = !(importState.result && !importState.result.code);
}

function openImport(trigger) {
  importState = { text: "", bytes: 0, keyOverride: "", result: null };
  openDialog(trigger, "Import development process package", "Validates schema v1, declared roles, skills, and folders, then imports with a new ID as an editable Draft.",
    `<form class="work-task-form plan-form" id="dev-import-form" data-dev-form="import" novalidate>
      <div class="kw-dev-import-bar">
        <label class="btn outline sm" style="cursor:pointer">${ic("download", "ic14")}Choose package file<input type="file" accept=".agentic-process,.json,application/json" id="dev-import-file" hidden></label>
        <button class="btn ghost sm" type="button" data-dev-io="import-sample">${ic("sparkle", "ic14")}Load sample package</button>
      </div>
      <label>Package JSON<textarea class="field kw-pkg-ta" id="dev-import-json" rows="7" placeholder='{"format":"agentic-org.development-process","schema_version":1,"process":{...}}'></textarea></label>
      <label>Override key (optional)<input class="field" id="dev-import-key" placeholder="Leave blank to keep package key" autocomplete="off"></label>
      <div id="dev-import-status">${renderImportChecksHtml()}</div>
    </form>`,
    cancelBtn + `<button class="btn primary" id="dev-import-submit" type="button" data-dev-io="import-confirm" disabled>Import as draft</button>`);
  document.querySelector(".sheet")?.classList.add("plan-dialog");
}

function confirmImport() {
  if (!importState.result || importState.result.code) return;
  const d = importDevProcess(importState.result.manifest);
  S.devView = "draft";
  setSheetReturn(null);
  closeSheet();
  openDev(d.id);
  toast(`Imported "${d.name}" as an editable draft.`, "check-circle");
}

document.addEventListener("click", (e) => {
  const act = e.target.closest?.("[data-dev-act=import], [data-dev-act=download], [data-dev-act=package]");
  if (act) {
    if (act.dataset.devAct === "import") openImport(act);
    else openPackageDialog(act, act.dataset.id);
    return;
  }
  const io = e.target.closest?.("[data-dev-io]");
  if (!io) return;
  const k = io.dataset.devIo;
  if (k === "pkg-copy" && lastPackageData) {
    navigator.clipboard?.writeText(lastPackageData.json).catch(() => {});
    toast("Copied process package JSON to clipboard", "check-circle");
  } else if (k === "pkg-download") {
    downloadLastPackage();
  } else if (k === "import-sample") {
    const sample = validateProcessForPackage({ ...DEV_PROCESSES[0], key: "lean-rfc-delivery", name: "Lean RFC delivery", version_label: "1.0" }).json;
    const ta = document.getElementById("dev-import-json");
    if (ta) { ta.value = sample; importState.text = sample; importState.bytes = new TextEncoder().encode(sample).length; refreshImportModal(); }
  } else if (k === "import-confirm") {
    confirmImport();
  }
});

document.addEventListener("change", (e) => {
  const t = e.target;
  if (t.id === "dev-import-file" && t.files?.[0]) {
    const file = t.files[0];
    if (file.size > 5 * 1024 * 1024) {
      importState.text = "{}"; importState.bytes = file.size; refreshImportModal(); return;
    }
    const reader = new FileReader();
    reader.onload = () => {
      const txt = String(reader.result || "");
      const ta = document.getElementById("dev-import-json");
      if (ta) ta.value = txt;
      importState.text = txt;
      importState.bytes = file.size;
      refreshImportModal();
    };
    reader.readAsText(file);
  }
});

document.addEventListener("input", (e) => {
  const t = e.target;
  if (t.id === "dev-import-json") {
    importState.text = t.value;
    importState.bytes = new TextEncoder().encode(t.value).length;
    refreshImportModal();
  } else if (t.id === "dev-import-key") {
    importState.keyOverride = t.value;
    refreshImportModal();
  }
});

document.addEventListener("submit", (e) => {
  if (e.target.closest?.("form[data-dev-form=import]")) { e.preventDefault(); confirmImport(); }
});
