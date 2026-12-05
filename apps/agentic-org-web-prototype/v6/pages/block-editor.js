/* Shared BlockNote/TipTap-style live block editor for Docs & Rules (lossless Markdown round-trip).
   Supports headings, paragraphs, bullets, checklists, callouts, code blocks, inline Mermaid diagrams,
   and clipboard-pasted / slash-inserted images with skeleton shimmer loading states. */
import { esc, ic } from "../ui.js";

let bidSeq = 1;
const mkBlock = (type, text = "", extra = {}) => ({ id: `blk-${bidSeq++}`, type, text, ...extra });

/* Sample crisp SVG data-URI diagram for `/image` quick demo (real Cmd+V clipboard paste uses the actual pasted image) */
const SAMPLE_IMAGE_URI = "data:image/svg+xml;utf8," + encodeURIComponent(
  `<svg xmlns="http://www.w3.org/2000/svg" width="640" height="240" viewBox="0 0 640 240">
    <rect width="640" height="240" rx="10" fill="#0d1726"/>
    <rect x="24" y="24" width="168" height="192" rx="8" fill="#132238" stroke="#38bdf8" stroke-opacity=".35"/>
    <rect x="40" y="44" width="96" height="10" rx="4" fill="#38bdf8" fill-opacity=".65"/>
    <rect x="40" y="68" width="132" height="8" rx="4" fill="#94a3b8" fill-opacity=".35"/>
    <rect x="40" y="88" width="112" height="8" rx="4" fill="#94a3b8" fill-opacity=".28"/>
    <rect x="40" y="108" width="124" height="8" rx="4" fill="#94a3b8" fill-opacity=".28"/>
    <rect x="212" y="24" width="404" height="192" rx="8" fill="#101c2f" stroke="#94a3b8" stroke-opacity=".24"/>
    <rect x="236" y="48" width="180" height="14" rx="4" fill="#f1f5f9" fill-opacity=".88"/>
    <rect x="236" y="76" width="340" height="9" rx="4" fill="#94a3b8" fill-opacity=".38"/>
    <rect x="236" y="96" width="290" height="9" rx="4" fill="#94a3b8" fill-opacity=".32"/>
    <rect x="236" y="128" width="110" height="30" rx="6" fill="#38bdf8"/>
    <rect x="358" y="128" width="104" height="30" rx="6" fill="#1e293b" stroke="#94a3b8" stroke-opacity=".35"/>
    <text x="291" y="148" fill="#061322" font-family="system-ui,sans-serif" font-size="12" font-weight="600" text-anchor="middle">Issue v2</text>
    <text x="410" y="148" fill="#e2e8f0" font-family="system-ui,sans-serif" font-size="12" text-anchor="middle">Diff vs v1</text>
    <text x="236" y="196" fill="#64748b" font-family="ui-monospace,monospace" font-size="11">assets/ui-wireframe-preview.png · embedded in Markdown</text>
  </svg>`
);

/* Lossless Markdown -> Blocks */
function mdToBlocks(md) {
  const lines = String(md || "").split("\n");
  const blocks = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) { i += 1; continue; }
    if (line.trim().startsWith("```mermaid")) {
      i += 1;
      const buf = [];
      while (i < lines.length && !lines[i].trim().startsWith("```")) { buf.push(lines[i]); i += 1; }
      i += 1;
      blocks.push(mkBlock("mermaid", buf.join("\n"), { editingSrc: false }));
      continue;
    }
    if (line.trim().startsWith("```")) {
      i += 1;
      const buf = [];
      while (i < lines.length && !lines[i].trim().startsWith("```")) { buf.push(lines[i]); i += 1; }
      i += 1;
      blocks.push(mkBlock("code", buf.join("\n")));
      continue;
    }
    const imgMatch = line.trim().match(/^!\[([^\]]*)\]\(([^)]+)\)$/);
    if (imgMatch) {
      blocks.push(mkBlock("image", imgMatch[1] || "Embedded image", {
        src: imgMatch[2].startsWith("data:") || imgMatch[2].startsWith("blob:") ? imgMatch[2] : SAMPLE_IMAGE_URI,
        mdPath: imgMatch[2],
        loading: false,
      }));
      i += 1;
      continue;
    }
    if (line.startsWith("## ")) blocks.push(mkBlock("h2", line.slice(3)));
    else if (line.startsWith("### ")) blocks.push(mkBlock("h3", line.slice(4)));
    else if (line.startsWith("> ")) blocks.push(mkBlock("callout", line.slice(2)));
    else if (line.startsWith("- [x] ")) blocks.push(mkBlock("check", line.slice(6), { checked: true }));
    else if (line.startsWith("- [ ] ")) blocks.push(mkBlock("check", line.slice(6), { checked: false }));
    else if (line.startsWith("- ")) blocks.push(mkBlock("bullet", line.slice(2)));
    else if (/^\d+\.\s+/.test(line)) blocks.push(mkBlock("bullet", line.replace(/^\d+\.\s+/, "")));
    else blocks.push(mkBlock("p", line));
    i += 1;
  }
  return blocks.length ? blocks : [mkBlock("p", "")];
}

/* Lossless Blocks -> Markdown (including inline Mermaid fences & image Markdown links) */
function blocksToMd(blocks) {
  return blocks.map((b) => {
    if (b.type === "h2") return `## ${b.text}`;
    if (b.type === "h3") return `### ${b.text}`;
    if (b.type === "bullet") return `- ${b.text}`;
    if (b.type === "check") return `- [${b.checked ? "x" : " "}] ${b.text}`;
    if (b.type === "callout") return `> ${b.text}`;
    if (b.type === "code") return `\`\`\`\n${b.text}\n\`\`\``;
    if (b.type === "mermaid") return `\`\`\`mermaid\n${b.text}\n\`\`\``;
    if (b.type === "image") return `![${b.text || "Image"}](${b.mdPath || "assets/pasted_image.png"})`;
    return b.text;
  }).join("\n\n");
}

/* Tess System AI auto-diff summarizer (quietly generates the revision note on save) */
function tessSummarizeDiff(oldMd, newMd, title) {
  const a = String(oldMd || "").split("\n").map((s) => s.trim()).filter(Boolean);
  const b = String(newMd || "").split("\n").map((s) => s.trim()).filter(Boolean);
  const added = b.filter((l) => !a.includes(l));
  const removed = a.filter((l) => !b.includes(l));
  if (added.some((l) => l.startsWith("!["))) return `Embedded image in ${title}`;
  if (added.some((l) => l.includes("```mermaid"))) return `Added inline Mermaid diagram to ${title}`;
  if (added.length && !removed.length) {
    const sample = added[0].replace(/^#+\s*|^-\s*(\[[ x]\]\s*)?|^>\s*/, "").slice(0, 58);
    return added.length > 1 ? `Added ${added.length} blocks to ${title}` : `Added “${sample}${sample.length >= 58 ? "…" : ""}”`;
  }
  if (!added.length && removed.length) return `Removed ${removed.length} line${removed.length > 1 ? "s" : ""} from ${title}`;
  if (added.length && removed.length) {
    const sample = added[0].replace(/^#+\s*|^-\s*(\[[ x]\]\s*)?|^>\s*/, "").slice(0, 52);
    return `Updated ${title}: ${sample}${sample.length >= 52 ? "…" : ""}`;
  }
  return `Updated ${title}`;
}

function parseMermaidVisual(src) {
  const seq = [];
  for (const raw of String(src || "").split("\n")) {
    const m = raw.trim().match(/^([^->:]+)\s*(-+>>?|-->>?)\s*([^:]+):\s*(.+)$/);
    if (m) seq.push({ from: m[1].trim(), dashed: m[2].includes("--"), to: m[3].trim(), label: m[4].trim() });
  }
  if (seq.length) return { kind: "seq", steps: seq };
  const flowLine = String(src || "").split("\n").find((l) => l.includes("-->"));
  if (flowLine) {
    const nodes = flowLine.split("-->").map((s) => s.trim().replace(/^[a-z0-9_]+\[([^\]]+)\]$/i, "$1")).filter(Boolean);
    if (nodes.length >= 2) return { kind: "flow", nodes };
  }
  return { kind: "raw", src };
}

function renderMermaidPreview(src) {
  const parsed = parseMermaidVisual(src);
  if (parsed.kind === "seq") {
    return parsed.steps.map((s) => `<div class="bn-seq-row"><span class="bn-seq-node">${esc(s.from)}</span><span class="bn-seq-arrow">── ${esc(s.label)} ${s.dashed ? "⇢" : "→"}</span><span class="bn-seq-node">${esc(s.to)}</span></div>`).join("");
  }
  if (parsed.kind === "flow") {
    return `<div class="bn-seq-row">${parsed.nodes.map((n, idx) => `<span class="bn-seq-node">${esc(n)}</span>${idx < parsed.nodes.length - 1 ? `<span class="bn-seq-arrow">→</span>` : ""}`).join("")}</div>`;
  }
  return `<pre class="bn-mmd-fallback"><code>${esc(src)}</code></pre>`;
}

const SLASH_ITEMS = [
  ["h2", "H2", "Section heading", "Major document section"],
  ["h3", "H3", "Subheading", "Subsection or rule group"],
  ["bullet", "•", "Bullet list", "Concise requirement item"],
  ["check", "☑", "Checklist", "Trackable verification item"],
  ["callout", "!", "Callout", "Constraint or out-of-scope note"],
  ["code", "&lt;/&gt;", "Code block", "Snippet, schema, or CLI"],
  ["mermaid", "◇", "Mermaid diagram", "Inline sequence or flow inside .md"],
  ["image", "IMG", "Image", "Paste or embed picture with skeleton loader"],
];

function renderSlashMenu(ns, blockId) {
  return `<div class="bn-slash-menu" role="menu" aria-label="Insert block">
    <div class="bn-slash-h">Insert or turn into · /</div>
    ${SLASH_ITEMS.map(([t, sym, name, desc]) => `<button class="bn-slash-item" type="button" role="menuitem" data-bn-act="slash-pick" data-ns="${ns}" data-bid="${blockId}" data-v="${t}">
      <span class="bn-slash-ic">${sym}</span>
      <span><b>${name}</b><small>${desc}</small></span>
    </button>`).join("")}
  </div>`;
}

function renderBlockHtml(ns, b, idx, total, { slashBlockId, blockMenuId }) {
  const isSlash = slashBlockId === b.id;
  const isMenu = blockMenuId === b.id;
  let inner = "";

  if (b.type === "mermaid") {
    inner = `<div class="bn-mermaid-card">
      <div class="bn-mermaid-hd">
        <span class="bn-mermaid-lbl">${ic("chart", "ic14")}<b>Mermaid diagram</b><span class="bn-muted">inline inside .md</span></span>
        <button class="btn ghost sm" type="button" data-bn-act="toggle-mmd" data-ns="${ns}" data-bid="${b.id}">${b.editingSrc ? "Done" : "Edit source"}</button>
      </div>
      ${b.editingSrc
        ? `<textarea class="bn-mermaid-src" data-bn-mmd="${b.id}" data-ns="${ns}" aria-label="Mermaid diagram source">${esc(b.text)}</textarea>`
        : `<div class="bn-mermaid-body">${renderMermaidPreview(b.text)}</div>`}
    </div>`;
  } else if (b.type === "image") {
    inner = `<figure class="bn-image-card ${b.loading ? "is-loading" : ""}">
      ${b.loading
        ? `<div class="bn-img-skel" role="status" aria-live="polite"><div class="bn-skel-shimmer"></div><span class="bn-skel-lbl">${ic("image", "ic16")}Uploading & embedding image into Markdown…</span></div>`
        : `<img class="bn-img-el" src="${esc(b.src || SAMPLE_IMAGE_URI)}" alt="${esc(b.text || "Embedded image")}">`}
      <figcaption class="bn-img-cap">
        <input class="bn-cap-in" value="${esc(b.text || "")}" placeholder="Add image caption…" data-bn-cap="${b.id}" data-ns="${ns}" aria-label="Image caption">
        <code>${esc(b.mdPath || "assets/pasted_image.png")}</code>
      </figcaption>
    </figure>`;
  } else if (b.type === "code") {
    inner = `<div class="bn-code-box"><div class="bn-edit" contenteditable="true" data-bn-edit="${b.id}" data-ns="${ns}" data-placeholder="Paste code or CLI command…">${esc(b.text)}</div></div>`;
  } else if (b.type === "callout") {
    inner = `<div class="bn-callout-box">${ic("info", "ic16")}<div class="bn-edit" contenteditable="true" data-bn-edit="${b.id}" data-ns="${ns}" data-placeholder="Callout or scope note…">${esc(b.text)}</div></div>`;
  } else if (b.type === "bullet") {
    inner = `<div class="bn-bullet"><span class="bn-bullet-dot" aria-hidden="true">•</span><div class="bn-edit" contenteditable="true" data-bn-edit="${b.id}" data-ns="${ns}" data-placeholder="List item… (type / for blocks)">${esc(b.text)}</div></div>`;
  } else if (b.type === "check") {
    inner = `<div class="bn-check ${b.checked ? "is-done" : ""}"><input type="checkbox" ${b.checked ? "checked" : ""} data-bn-check="${b.id}" data-ns="${ns}" aria-label="Toggle checklist item"><div class="bn-edit" contenteditable="true" data-bn-edit="${b.id}" data-ns="${ns}" data-placeholder="Checklist item…">${esc(b.text)}</div></div>`;
  } else {
    const ph = b.type === "h2" ? "Section heading" : b.type === "h3" ? "Subheading" : "Type here, press / for blocks, or paste an image (⌘V)…";
    inner = `<div class="bn-edit" contenteditable="true" data-bn-edit="${b.id}" data-ns="${ns}" data-placeholder="${ph}">${esc(b.text)}</div>`;
  }

  return `<div class="bn-block bn-t-${b.type}${isMenu || isSlash ? " is-menu-open" : ""}" data-bn-row="${b.id}">
    <div class="bn-gutter">
      <button class="bn-gbtn" type="button" title="Add block below" aria-label="Add block below" data-bn-act="add" data-ns="${ns}" data-bid="${b.id}">${ic("plus", "ic14")}</button>
      <button class="bn-gbtn" type="button" title="Block options" aria-label="Block options" data-bn-act="menu" data-ns="${ns}" data-bid="${b.id}">${ic("ellipsis", "ic14")}</button>
    </div>
    <div class="bn-content">
      ${inner}
      ${isSlash ? renderSlashMenu(ns, b.id) : ""}
      ${isMenu ? `<div class="bn-slash-menu is-compact" role="menu" aria-label="Block actions">
        <div class="bn-slash-h">Block actions</div>
        <button class="bn-slash-item" type="button" data-bn-act="turn-slash" data-ns="${ns}" data-bid="${b.id}"><span>Turn into…</span></button>
        ${idx > 0 ? `<button class="bn-slash-item" type="button" data-bn-act="up" data-ns="${ns}" data-bid="${b.id}"><span>Move up</span></button>` : ""}
        ${idx < total - 1 ? `<button class="bn-slash-item" type="button" data-bn-act="down" data-ns="${ns}" data-bid="${b.id}"><span>Move down</span></button>` : ""}
        <button class="bn-slash-item is-danger" type="button" data-bn-act="del" data-ns="${ns}" data-bid="${b.id}"><span>Delete block</span></button>
      </div>` : ""}
    </div>
  </div>`;
}

function renderBlockList(ns, blocks, uiState = {}) {
  return `<div class="bn-blocks" data-bn-surface="${ns}">${blocks.map((b, i) => renderBlockHtml(ns, b, i, blocks.length, uiState)).join("")}</div>`;
}

/* Helper to create an image block with skeleton loading -> resolved image (used by Cmd+V paste & /image) */
function insertImageWithSkeleton(blocks, afterIdx, { caption = "Pasted screenshot", fileName = null, dataUrl = null }, onUpdate) {
  const slug = (fileName || `image_${Date.now().toString(36).slice(-4)}.png`).toLowerCase().replace(/[^a-z0-9._-]+/g, "_");
  const blk = mkBlock("image", caption, {
    src: dataUrl || SAMPLE_IMAGE_URI,
    mdPath: `assets/${slug}`,
    loading: true,
  });
  blocks.splice(afterIdx + 1, 0, blk);
  onUpdate(blk);
  setTimeout(() => {
    blk.loading = false;
    onUpdate(blk, true);
  }, 650);
  return blk;
}

export {
  SAMPLE_IMAGE_URI,
  blocksToMd,
  insertImageWithSkeleton,
  mdToBlocks,
  mkBlock,
  renderBlockList,
  renderMermaidPreview,
  tessSummarizeDiff,
};
