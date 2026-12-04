import { M, OFFICES, P } from "../data.js";
import { S } from "../state.js";
import { esc, ic, iconWithTooltip, plural } from "../ui.js";
import {
  NeuralOrb,
  agentSessionAvailability,
  fmtTok,
  getConsoleSession,
  registerFocusCloser,
  renderTurnTraceHtml,
  resumeRailOrbAfterFocus,
  setGlobalTrace,
  stopRailOrbOnly,
  toggleEntryTrace,
} from "./agent-profile.js";

/* ---------------------------------------------------------------- Full-Screen Agent Analysis Mode
   Ball stays anchored left at exact full size (never shrunk) above Total Session Budget & Tech.
   Right workspace separates:
   1. Selectable Agent Strip (Main session + every spawned Subagent — click any to inspect & interact)
   2. Agent Messages & Steer composer (clean human <-> agent conversation, never drowned by tool output)
   3. Dedicated Live Harness & Tool Stream (independent scroll, Follow-live toggle, filter chips, expandable streaming output) */
let focusState = null;

function isAgentFocusOpen() {
  return !!focusState;
}

function setText(id, text) {
  const el = document.getElementById(id);
  if (el && el.textContent !== text) el.textContent = text;
}

function fmtUsd(n) {
  return `$${n.toFixed(2)}`;
}

function fmtElapsed(sec) {
  const s = Math.max(0, Math.round(sec));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60), rem = s % 60;
  return `${m}m ${rem < 10 ? "0" : ""}${rem}s`;
}

function clockNow() {
  return new Date().toTimeString().slice(0, 8);
}

/* Tailored execution models with realistic streaming tool outputs + per-subagent message threads */
const AGENT_EXEC_SEED = {
  ada: {
    branch: "v1-poc · T-A112",
    capUsd: 12.0,
    mainCost: 1.12,
    mainMessages: [
      {
        id: "hm-1", from: "intermediate", trigger: "Session wake · HQ (EU)", at: "06:44",
        thought: "Thought 8s", toolsSummary: "Ran 2 tools (context, read_file AGENTS.md)", jumpEvent: "m-ev-3",
        text: "Bound external session on HQ (EU) and loaded T-A112 scope. Splitting IA v2 re-sequencing across 3 parallel subagents: Nav Route Auditor, Slice Dependency Planner, and CSP Fixture Verifier.",
      },
      {
        id: "hm-2", from: "intermediate", trigger: "Subagent done · CSP Fixture Verifier", at: "06:46",
        thought: "Thought 5s", toolsSummary: "Ran 1 check (bun test csp-gates · 14 pass)", jumpEvent: "m-ev-2",
        text: "CSP Fixture Verifier finished green — all 14 CSP assertions passed across Graphite, Ocean, Report Light, Report Night, and Classic with zero inline-script violations.",
      },
      {
        id: "hm-3", from: "intermediate", trigger: "In progress · waiting on 2 subagents", at: "06:48",
        thought: "Thought 11s", toolsSummary: "Running grep_search (navWorkspace · 18 files left)", jumpEvent: "m-ev-4",
        text: "Scanning navWorkspace references across apps/agentic-org-ui now before locking the final slice order. Nav Route Auditor and Slice Dependency Planner are still running and will fold in next.",
      },
    ],
    mainEvents: [
      { id: "m-ev-1", kind: "harness", time: "06:44:12", title: "Session bound", detail: "External Claude Code · HQ (EU) · lease 38m remaining" },
      { id: "m-ev-2", kind: "harness", time: "06:45:03", title: "Spawned 3 subagents", detail: "Nav Route Auditor (research), Slice Dependency Planner (planner), CSP Fixture Verifier (verifier)" },
      {
        id: "m-ev-3", kind: "tool", tool: "read_file", arg: "projects/ac/agents/ac-staff-engineer-ada/RULES.md",
        status: "done", dur: "0.3s", tokens: 1820, time: "06:45:19",
        stream: ["Loaded 142 lines · verified Tier A merge sign-off rule", "No blocking policy overrides active"],
      },
      {
        id: "m-ev-4", kind: "tool", tool: "grep_search", arg: "navWorkspace across apps/agentic-org-ui/src",
        status: "running", baseSec: 3, tokens: 1840, time: "06:48:41",
        stream: [
          "src/lib/shell/Sidebar.svelte:48:  const navWorkspace = derived(orgState, ...)",
          "src/lib/shell/nav-groups.ts:19:  export const DEFAULT_NAV_WORKSPACE = ['work', 'chat', 'activity']",
          "src/lib/shell/sidebar-order.ts:84:  persistWorkspaceOrder(navWorkspace)",
          "Scanning remaining 18 files in src/routes/…",
        ],
      },
    ],
    subagents: [
      {
        id: "sa-nav", name: "Nav Route Auditor", kind: "research", model: "Claude Sonnet", status: "running",
        ctxUsed: 24200, ctxLimit: 200000, cost: 0.18, elapsedSec: 42,
        messages: [
          { from: "system", at: "06:45", text: "Tasked by Ada: Audit every Sidebar route against IA v2 slice order and flag broken breadcrumbs." },
          { from: "agent", at: "06:47", text: "Mapped 14 routes in apps/agentic-org-ui/src/routes. Found 2 stale redirects under /projects/[id]/rules that still need updating to /processes. Reading Sidebar.svelte now to confirm mobile drawer parity." },
        ],
        events: [
          { id: "sn-1", kind: "harness", time: "06:45:04", title: "Subagent started", detail: "Isolated read-only workspace · Claude Sonnet · 200k ctx" },
          { id: "sn-2", kind: "tool", tool: "list_dir", arg: "apps/agentic-org-ui/src/routes", status: "done", dur: "0.2s", tokens: 620, time: "06:45:12", stream: ["home/  inbox/  work/  chat/  projects/  organization/  settings/"] },
          { id: "sn-3", kind: "tool", tool: "grep_search", arg: "aria-current in src/lib/shell", status: "done", dur: "0.4s", tokens: 910, time: "06:46:02", stream: ["Sidebar.svelte:112  aria-current={active ? 'page' : undefined}", "MobileNav.svelte:64  aria-current={active ? 'page' : undefined}"] },
          {
            id: "sn-4", kind: "tool", tool: "read_file", arg: "apps/agentic-org-ui/src/lib/shell/Sidebar.svelte",
            status: "running", baseSec: 2, tokens: 2400, time: "06:48:40",
            stream: [
              "Lines 1..180 loaded (6.4 KB)",
              "Checking collapsed icon rail badges vs Inbox blocking count…",
              "Inspecting project favorites drag reorder hook…",
            ],
          },
        ],
      },
      {
        id: "sa-plan", name: "Slice Dependency Planner", kind: "planner", model: "Claude Opus", status: "running",
        ctxUsed: 41600, ctxLimit: 200000, cost: 0.39, elapsedSec: 74,
        messages: [
          { from: "system", at: "06:45", text: "Tasked by Ada: Re-sequence T-A70 UI slices against IA v2 and verify backend dependencies." },
          { from: "agent", at: "06:48", text: "Slice 1 (shell typography) and Slice 2 (Chat rail + sticky headers) can run in parallel. Pulling T-A70 dependency graph via agent-os to verify Slice 3 has no hidden backend blocker." },
        ],
        events: [
          { id: "sp-1", kind: "harness", time: "06:45:05", title: "Subagent started", detail: "Inherited workspace · Claude Opus · 200k ctx" },
          { id: "sp-2", kind: "tool", tool: "read_file", arg: "backlog/docs/doc-5 - v1-Implementation-Plan.md", status: "done", dur: "0.5s", tokens: 4300, time: "06:46:11", stream: ["Parsed 18 increments · 4 UI slices mapped to T-A70"] },
          {
            id: "sp-3", kind: "tool", tool: "agent-os", arg: "task deps --id T-A70 --format json",
            status: "running", baseSec: 4, tokens: 1120, time: "06:48:38",
            stream: [
              "GET /api/tasks/T-A70/deps -> 200 OK (38ms)",
              "Upstream: T-A690 (typography), T-A691 (chat parity), T-A694 (EU tooling)",
              "Evaluating critical path…",
            ],
          },
        ],
      },
      {
        id: "sa-csp", name: "CSP Fixture Verifier", kind: "verifier", model: "Claude Sonnet", status: "done",
        ctxUsed: 18400, ctxLimit: 200000, cost: 0.15, elapsedSec: 58,
        messages: [
          { from: "system", at: "06:45", text: "Tasked by Ada: Verify CSP browser test fixtures against all 5 active themes." },
          { from: "agent", at: "06:46", text: "All 14 CSP assertions passed across Graphite, Ocean, Report Light, Report Night, and Classic with zero inline-script violations. Ready to hand back." },
        ],
        events: [
          { id: "sc-1", kind: "harness", time: "06:45:06", title: "Subagent started", detail: "Sandbox verifier · Claude Sonnet" },
          { id: "sc-2", kind: "tool", tool: "run_command", arg: "bun test csp-gates --reporter compact", status: "done", dur: "3.4s", tokens: 1290, time: "06:46:01", stream: ["14 pass, 0 fail (3.41s)", "Zero CSP header violations across 5 themes"] },
          { id: "sc-3", kind: "harness", time: "06:46:04", title: "Subagent completed", detail: "Returned summary to Main session (Ada)" },
        ],
      },
    ],
  },
  kai: {
    branch: "feat/codec-2a32b · T-A121",
    capUsd: 10.0,
    mainCost: 0.86,
    mainMessages: [
      {
        id: "km-1", from: "intermediate", trigger: "Worktree wake · feat/codec-2a32b", at: "06:45",
        thought: "Thought 12s", toolsSummary: "Edited 1 file (decode.rs) · Spawned 2 subagents", jumpEvent: "k-ev-2",
        text: "Split decode_envelope_v1() into crates/org-proto/src/codec/decode.rs. Running affected unit tests while Encoder Wire Diff verifies zero wire-byte drift.",
      },
      {
        id: "km-2", from: "intermediate", trigger: "Subagent done · Fixture Compat Check", at: "06:46",
        thought: "Thought 4s", toolsSummary: "Ran 1 command (cargo nextest wire_compat · 32 pass)", jumpEvent: "k-ev-3",
        text: "Fixture Compat Check passed 32/32 wire_compat tests in 2.11s. Waiting on org-sync unit tests to finish before requesting review from Tomas.",
      },
    ],
    mainEvents: [
      { id: "k-ev-1", kind: "harness", time: "06:42:10", title: "Session woke", detail: "Codex (gpt-6.1-sol) · Office HQ · worktree feat/codec-2a32b" },
      { id: "k-ev-2", kind: "tool", tool: "edit_file", arg: "crates/org-proto/src/codec/decode.rs", status: "done", dur: "0.4s", tokens: 1940, time: "06:46:18", stream: ["Split decode_envelope_v1() into dedicated decoder module (+68/-54)"] },
      {
        id: "k-ev-3", kind: "tool", tool: "run_command", arg: "scripts/affected-tests.sh --category unit",
        status: "running", baseSec: 5, tokens: 2150, time: "06:48:36",
        stream: [
          "Compiling org-proto v0.1.0 (crates/org-proto)",
          "PASS [0.042s] org-proto::codec::encode::roundtrip_envelope",
          "PASS [0.038s] org-proto::codec::decode::rejects_unknown_version",
          "Running 11 remaining unit tests in org-sync…",
        ],
      },
    ],
    subagents: [
      {
        id: "sa-enc", name: "Encoder Wire Diff", kind: "research", model: "gpt-6.1-sol", status: "running",
        ctxUsed: 31200, ctxLimit: 200000, cost: 0.24, elapsedSec: 51,
        messages: [
          { from: "system", at: "06:46", text: "Tasked by Kai: Verify zero wire-byte drift between old and split encoders." },
          { from: "agent", at: "06:48", text: "Comparing serialized frame snapshots for all 22 message variants. 19/22 byte-identical so far; checking AttachmentRef now." },
        ],
        events: [
          { id: "ke-1", kind: "harness", time: "06:46:02", title: "Subagent started", detail: "Read-only sandbox · gpt-6.1-sol" },
          { id: "ke-2", kind: "tool", tool: "read_file", arg: "crates/org-proto/src/codec/encode.rs", status: "running", baseSec: 2, tokens: 3100, time: "06:48:39", stream: ["Inspecting AttachmentRef frame serialization (lines 210..290)…"] },
        ],
      },
      {
        id: "sa-fix", name: "Fixture Compat Check", kind: "verifier", model: "gpt-6.1-sol", status: "done",
        ctxUsed: 16800, ctxLimit: 200000, cost: 0.12, elapsedSec: 36,
        messages: [
          { from: "system", at: "06:45", text: "Tasked by Kai: Run wire_compat fixture suite." },
          { from: "agent", at: "06:46", text: "All 32 wire_compat fixtures passed cleanly on first try." },
        ],
        events: [
          { id: "kf-1", kind: "tool", tool: "run_command", arg: "cargo nextest run -p org-proto wire_compat", status: "done", dur: "2.1s", tokens: 960, time: "06:46:00", stream: ["Summary [2.11s] 32 tests run: 32 passed, 0 skipped"] },
        ],
      },
    ],
  },
};

/* Live simulated stream lines appended softly while running tools are active */
const STREAM_TICKS = [
  "… verifying frame boundary & zero regression",
  "… inspecting sibling callers (4 matches)",
  "… checking workspace token budget headroom",
  "… streaming tool output batch (ok)",
];

function buildExecutionModel(aid, m, sess, avail) {
  const seed = AGENT_EXEC_SEED[aid];
  const isActive = avail.active;

  const subagents = seed
    ? seed.subagents.map((sa) => ({
      ...sa,
      status: isActive ? sa.status : (sa.status === "running" ? "paused" : sa.status),
      messages: sa.messages.map((msg) => ({ ...msg })),
      events: sa.events.map((ev) => ({
        ...ev,
        status: !isActive && ev.status === "running" ? "paused" : ev.status,
        stream: [...(ev.stream || [])],
      })),
    }))
    : [
      {
        id: `sa-${aid}-1`,
        name: `${m.role} Researcher`,
        kind: "research",
        model: m.setup?.model || "Claude Sonnet",
        status: isActive ? "running" : "paused",
        ctxUsed: 19400,
        ctxLimit: 200000,
        cost: 0.16,
        elapsedSec: 34,
        messages: [
          { from: "system", at: "06:46", text: `Tasked by ${m.name}: Gather context for "${m.task || "active work"}".` },
          { from: "agent", at: "06:47", text: "Reading current spec & recent commits to summarize constraints before editing." },
        ],
        events: [
          { id: `ev-${aid}-1`, kind: "harness", time: "06:46:02", title: "Subagent started", detail: `Read-only researcher · ${m.setup?.model || "Claude Sonnet"}` },
          {
            id: `ev-${aid}-2`, kind: "tool", tool: "read_file", arg: m.setup?.home ? `${m.setup.home}/plan.md` : "backlog/docs/doc-5.md",
            status: isActive ? "running" : "paused", baseSec: 2, tokens: 1750, time: "06:48:35",
            stream: ["Reading active scope and acceptance criteria…", "Cross-checking sibling modules…"],
          },
        ],
      },
      {
        id: `sa-${aid}-2`,
        name: "Local Check Verifier",
        kind: "verifier",
        model: "Claude Sonnet",
        status: "done",
        ctxUsed: 12100,
        ctxLimit: 200000,
        cost: 0.09,
        elapsedSec: 22,
        messages: [
          { from: "system", at: "06:45", text: `Tasked by ${m.name}: Run affected unit checks.` },
          { from: "agent", at: "06:46", text: "All affected unit checks green (0 failures)." },
        ],
        events: [
          { id: `ev-${aid}-3`, kind: "tool", tool: "run_command", arg: "scripts/affected-tests.sh --category unit", status: "done", dur: "1.9s", tokens: 890, time: "06:46:10", stream: ["Summary [1.92s] 18 passed, 0 failed"] },
        ],
      },
    ];

  const mainMessages = seed?.mainMessages
    ? seed.mainMessages.map((msg) => ({ ...msg }))
    : [
      {
        id: `hm-${aid}-1`, from: "intermediate", trigger: `Session active · ${m.setup?.runtime || "Office"}`, at: "06:46",
        thought: "Thought 9s", toolsSummary: "Ran 2 tools (context, task inspect)", jumpEvent: "m-t-live",
        text: `Working on "${m.task || "active queue"}". ${m.goal || "Intermediate progress and subagent handoffs stream here while raw tool output stays in Console."}`,
      },
    ];

  const mainEvents = seed
    ? seed.mainEvents.map((ev) => ({
      ...ev,
      status: !isActive && ev.status === "running" ? "paused" : ev.status,
      stream: [...(ev.stream || [])],
    }))
    : [
      { id: "m-h-1", kind: "harness", time: "06:44:00", title: "Session active", detail: `${m.setup?.runtime || "Office"} · ${m.setup?.model || "Claude Opus"}` },
      ...(isActive ? [{
        id: "m-t-live", kind: "tool", tool: "agent-os", arg: `task inspect --focus "${m.task || "queue"}"`,
        status: "running", baseSec: 2, tokens: 1340, time: "06:48:30",
        stream: ["Connected to office socket", `Inspecting active task: ${m.task || "ready queue"}…`],
      }] : []),
    ];

  const mainCost = (seed?.mainCost ?? 0.64) + (sess.stats.toolCalls * 0.03);
  const subCost = subagents.reduce((acc, s) => acc + s.cost, 0);
  const totalCost = mainCost + subCost;
  const capUsd = seed?.capUsd ?? 10.0;
  const totalTokens = sess.used + subagents.reduce((acc, s) => acc + s.ctxUsed, 0);
  const officeName = m.external_session?.connected_office
    || (m.setup?.office && OFFICES[m.setup.office]?.name)
    || "HQ (EU)";

  return {
    branch: seed?.branch || (m.proj && P[m.proj] ? `${m.proj} · main` : "workspace/main"),
    mainCost,
    subCost,
    totalCost,
    capUsd,
    totalTokens,
    officeName,
    mainMessages,
    mainEvents,
    subagents,
  };
}

function selectedAgentInfo(state) {
  const m = M[state.aid];
  const { exec, sess } = state;
  if (state.selectedTarget === "main") {
    const avail = agentSessionAvailability(state.aid);
    const st = sess.busy || avail.active ? sess.status : { state: avail.state };
    const stepEvents = sess.entries.flatMap((en) => (en.steps || []).map((s, i) => ({
      id: `step-${en.id}-${i}`,
      kind: "tool",
      tool: s.tool,
      arg: s.arg,
      status: "done",
      dur: "0.5s",
      tokens: s.tokens,
      time: "session",
      stream: [`Completed ${s.tool}(${s.arg}) · +${fmtTok(s.tokens)} tokens`],
    })));
    return {
      id: "main",
      isMain: true,
      name: m.name,
      subtitle: `Main session · ${m.task || m.role}`,
      model: m.setup?.model || "Claude Opus",
      status: st.state,
      harnessMessages: exec.mainMessages || [],
      events: [...stepEvents, ...exec.mainEvents],
      activeTool: exec.mainEvents.find((e) => e.status === "running") || null,
    };
  }
  const sa = exec.subagents.find((x) => x.id === state.selectedTarget) || exec.subagents[0];
  return {
    id: sa.id,
    isMain: false,
    name: sa.name,
    subtitle: `Subagent (${sa.kind}) · spawned by ${m.name}`,
    model: sa.model,
    status: sa.status,
    subagent: sa,
    events: sa.events,
    activeTool: sa.events.find((e) => e.status === "running") || null,
  };
}

/* ---------------------------------------------------------------- Left Column (Full-Size 430px Ball + Budget & Tech) */
function focusLeftColumnHtml(m, sess, avail, exec) {
  const st = sess.busy || avail.active ? sess.status : { state: avail.state, detail: avail.title.toLowerCase() };
  const pct = Math.round(sess.ratio * 100);
  const budgetPct = Math.min(100, Math.round((exec.totalCost / exec.capUsd) * 100));
  const canCompact = avail.active && !sess.busy;
  const runtimeLabel = m.external_session
    ? `External · ${m.external_session.harness}`
    : `${m.setup?.runtime || "Office"} · Managed`;

  return `<section class="af-orb-col" id="af-orb-col" aria-label="${esc(m.name)} neural orb and session telemetry">
    <header class="af-agent-head">
      <div class="af-agent-id">
        <h2 class="af-agent-name">${esc(m.name)}</h2>
        <span class="af-agent-role">${esc(m.role)}</span>
      </div>
      <span class="af-runtime-pill${m.external_session ? " is-ext" : ""}">
        ${m.external_session ? ic("remote", "ic12") : ic("office", "ic12")}
        <span>${esc(runtimeLabel)}</span>
      </span>
    </header>

    <div class="af-orb-wrap">
      <div class="af-orb-stage">
        <canvas id="af-orb-canvas" role="img" aria-label="Neural orb reacting to ${esc(m.name)} output tokens and speed"></canvas>
      </div>
      <div class="af-telemetry" id="af-telemetry" data-cstate="${esc(st.state)}">
        <span class="c-dot"></span>
        <span class="af-tel-lbl">STATE: <b class="c-state-txt" id="af-state-txt">${esc(st.state.toUpperCase())}</b></span>
        <span class="af-tel-sep" aria-hidden="true">|</span>
        <span class="af-speed tnum" id="af-speed"><b id="af-tps">0.4 Hz</b></span>
      </div>
    </div>

    <div class="af-session-card" id="af-session-card" aria-label="Total session budget and technical specs">
      <div class="af-sum-block">
        <div class="af-sum-hd">
          <span class="af-sum-lbl">Total session budget</span>
          <span class="af-sum-val tnum" id="af-budget-val"><b>${fmtUsd(exec.totalCost)}</b> / ${fmtUsd(exec.capUsd)}</span>
        </div>
        <div class="c-meter" id="af-budget-meter" data-warn="${budgetPct >= 75}">
          <div class="c-meter-fill" id="af-budget-fill" style="width:${budgetPct}%"></div>
        </div>
        <div class="af-sum-sub tnum" id="af-budget-split">
          <span>Main ${fmtUsd(exec.mainCost)} · ${plural(exec.subagents.length, "subagent", "subagents")} ${fmtUsd(exec.subCost)}</span>
          <span>${fmtTok(exec.totalTokens)} total tok</span>
        </div>
      </div>

      <div class="af-sum-block">
        <div class="af-sum-hd">
          <span class="af-sum-lbl">Main context window</span>
          <div class="af-ctx-right">
            <span class="af-sum-val tnum" id="af-ctx-tok">${pct}% · ${fmtTok(sess.used)} / ${fmtTok(sess.limit)}</span>
            <button type="button" class="btn outline xs" id="af-compact-btn" ${canCompact ? "" : "disabled"}>${sess.compacting ? "Compacting…" : "Compact"}</button>
          </div>
        </div>
        <div class="c-meter" id="af-meter" data-warn="${sess.ratio >= 0.75}">
          <div class="c-meter-fill" id="af-meter-fill" style="width:${pct}%"></div>
        </div>
      </div>

      <dl class="af-tech-grid" aria-label="Session technical stack">
        <div><dt>Model</dt><dd>${esc(m.setup?.model || "Claude Opus")}</dd></div>
        <div><dt>Office</dt><dd>${esc(exec.officeName)}</dd></div>
        <div><dt>Runtime</dt><dd>${esc(m.setup?.runtime || "Claude Code")}</dd></div>
        <div><dt>Workspace</dt><dd class="mono">${esc(exec.branch)}</dd></div>
        ${m.external_session ? `<div class="af-tech-span"><dt>External lease</dt><dd class="af-lease-${esc(m.external_session.lease_state)}">${esc(m.external_session.lease_detail)}</dd></div>` : ""}
      </dl>
    </div>
  </section>`;
}

/* ---------------------------------------------------------------- Right Workspace: Agent Strip + Separated Messages vs Harness */
function renderRosterStripHtml(state) {
  const m = M[state.aid];
  const { exec, sess, tick, selectedTarget } = state;
  const avail = agentSessionAvailability(state.aid);
  const mainRunTool = exec.mainEvents.find((e) => e.status === "running");
  const mainState = sess.busy || avail.active ? sess.status.state : avail.state;
  const mainIsLive = ["working", "streaming", "thinking", "running"].includes(mainState) || Boolean(mainRunTool);

  const mainCard = `<button type="button" class="af-roster-card${selectedTarget === "main" ? " is-selected" : ""}" data-af-select="main" aria-pressed="${selectedTarget === "main"}">
    <div class="af-rc-top">
      <span class="af-rc-dot${mainIsLive ? " is-live" : ""}" aria-hidden="true"></span>
      <span class="af-rc-name">Main · ${esc(m.name)}</span>
      <span class="af-rc-cost tnum">${fmtUsd(exec.mainCost)}</span>
    </div>
    <div class="af-rc-sub mono">${mainRunTool ? `${esc(mainRunTool.tool)} · ${(mainRunTool.baseSec || 1) + tick}s` : esc(mainState)}</div>
  </button>`;

  const subCards = exec.subagents.map((sa) => {
    const runTool = sa.events.find((e) => e.status === "running");
    const isSel = selectedTarget === sa.id;
    return `<button type="button" class="af-roster-card${isSel ? " is-selected" : ""}" data-af-select="${esc(sa.id)}" aria-pressed="${isSel}">
      <div class="af-rc-top">
        <span class="af-rc-dot${sa.status === "running" ? " is-live" : sa.status === "paused" ? " is-paused" : ""}" aria-hidden="true"></span>
        <span class="af-rc-name">${esc(sa.name)}</span>
        <span class="af-rc-cost tnum">${fmtUsd(sa.cost)}</span>
      </div>
      <div class="af-rc-sub mono">${runTool ? `${esc(runTool.tool)} · ${(runTool.baseSec || 1) + tick}s` : `${esc(sa.kind)} · ${esc(sa.status)}`}</div>
    </button>`;
  }).join("");

  return `${mainCard}<span class="af-roster-sep" aria-hidden="true"></span>${subCards}`;
}

function focusTurnHtml(en) {
  const traceHtml = renderTurnTraceHtml(en);
  const showReply = Boolean(en.reply) || en.phase === "streaming";
  const replyHtml = showReply
    ? `<div class="af-reply-text" data-af-reply="${esc(en.id)}">${esc(en.reply)}${en.streaming ? '<span class="c-caret-blink"></span>' : ""}</div>`
    : "";
  return `<article class="af-turn" data-entry-id="${esc(en.id)}">
    <div class="af-msg-user is-you"><div class="af-user-bubble">${esc(en.text)}</div></div>
    ${replyHtml}
    <div class="af-turn-trace">${traceHtml}</div>
  </article>`;
}

function renderMessagesPaneContent(state) {
  const target = selectedAgentInfo(state);
  const avail = agentSessionAvailability(state.aid);
  const headEl = document.getElementById("af-msg-head");
  if (headEl) {
    headEl.innerHTML = `<div class="af-pane-title-wrap">
      <h3 class="af-pane-title">Messages</h3>
      <span class="af-pane-target">${esc(target.name)}</span>
    </div>
    ${!target.isMain ? `<span class="af-research-tag" title="Runtime direct-steering for active subagents is being researched; prototype previews queueing a message to any subagent">Subagent · R&amp;D</span>` : `<span class="af-pane-sub">Main session</span>`}`;
  }

  const input = document.getElementById("af-prompt-input");
  const sendBtn = document.getElementById("af-send-btn");
  if (input) {
    input.placeholder = !avail.active
      ? `${avail.title} — unavailable`
      : target.isMain
        ? `Message or steer ${target.name}…`
        : `Send instruction to ${target.name} (queues at next turn)…`;
    input.disabled = !avail.active;
  }
  if (sendBtn) sendBtn.disabled = !avail.active;

  const liveEl = document.getElementById("af-msg-live-bar");
  if (liveEl) {
    const rt = target.activeTool;
    if (rt) {
      const sec = (rt.baseSec || 1) + (state.tick || 0);
      liveEl.hidden = false;
      liveEl.innerHTML = `<span class="af-live-pill-dot" aria-hidden="true"></span>
        <span class="af-live-pill-txt mono"><b>${esc(rt.tool)}</b> ${esc(rt.arg)}</span>
        <span class="af-live-pill-sec tnum">${sec}s</span>
        ${state.view === "messages" ? `<button type="button" class="af-live-pill-btn" data-af-view="split">Show Console</button>` : ""}`;
    } else {
      liveEl.hidden = true;
      liveEl.innerHTML = "";
    }
  }

  const thread = document.getElementById("af-thread");
  if (!thread) return;

  if (target.isMain) {
    const chatEntries = state.sess.entries.filter((en) => en.from === "you");
    const shown = chatEntries.length ? chatEntries : state.sess.entries;
    const userTurns = shown.map((en) => focusTurnHtml(en)).join("");
    const intermediateTurns = (target.harnessMessages || []).map((hm) => `<article class="af-turn af-turn-inter">
      <div class="af-inter-strip">
        <span class="af-inter-pill">Intermediate</span>
        <span class="af-inter-trig">${esc(hm.trigger)}</span>
        <time class="mono">${esc(hm.at)}</time>
      </div>
      <button type="button" class="af-inter-trace-btn" data-af-jump-ev="${esc(hm.jumpEvent || "")}" title="Inspect tool output in Console">
        <span class="af-inter-thought">${esc(hm.thought)}</span>
        <span aria-hidden="true">·</span>
        <span class="af-inter-tools">${esc(hm.toolsSummary)}</span>
        <span class="af-inter-link">Console ▸</span>
      </button>
      <div class="af-reply-text">${esc(hm.text)}</div>
    </article>`).join("");
    thread.innerHTML = (userTurns || intermediateTurns)
      ? `${userTurns}${intermediateTurns}`
      : `<div class="af-empty"><p>Start a conversation with ${esc(target.name)}.</p></div>`;
  } else {
    const msgs = target.subagent.messages || [];
    thread.innerHTML = `
      <div class="af-sub-banner">${ic("info", "ic14")}<span>Direct subagent interaction preview — messages steer <b>${esc(target.name)}</b> independently from Main session (runtime capability under research).</span></div>
      ${msgs.map((msg) => {
        if (msg.from === "you") {
          return `<article class="af-turn"><div class="af-msg-user is-you"><div class="af-user-bubble">${esc(msg.text)}</div></div></article>`;
        }
        if (msg.from === "system") {
          return `<div class="af-sys-note"><span class="mono">${esc(msg.at)}</span> ${esc(msg.text)}</div>`;
        }
        return `<article class="af-turn"><div class="af-sub-reply-hd"><b>${esc(target.name)}</b><span class="mono">${esc(msg.at)}</span></div><div class="af-reply-text">${esc(msg.text)}</div></article>`;
      }).join("")}
    `;
  }
}

function renderHarnessPaneContent(state) {
  const target = selectedAgentInfo(state);
  const { harnessFilter, tick, followLive, collapsedLogs } = state;
  const all = target.events || [];
  const runningCount = all.filter((e) => e.status === "running").length;
  const filtered = all.filter((e) => {
    if (harnessFilter === "running") return e.status === "running";
    if (harnessFilter === "tools") return e.kind === "tool";
    if (harnessFilter === "harness") return e.kind === "harness";
    return true;
  });

  const headEl = document.getElementById("af-har-head");
  if (headEl) {
    headEl.innerHTML = `<div class="af-pane-title-wrap">
      <h3 class="af-pane-title">Console</h3>
      <span class="af-pane-target">${esc(target.name)}</span>
      ${runningCount ? `<span class="af-exec-live-tag">${runningCount} RUNNING</span>` : `<span class="af-pane-sub">IDLE</span>`}
    </div>
    <button type="button" class="af-follow-btn${followLive ? " is-on" : ""}" data-af-follow aria-pressed="${followLive}" title="Lock scroll to latest streaming output">
      <span class="af-pulse-dot" aria-hidden="true"></span><span>${followLive ? "Following live" : "Scroll paused"}</span>
    </button>`;
  }

  const filterEl = document.getElementById("af-har-filters");
  if (filterEl) {
    const counts = {
      all: all.length,
      running: runningCount,
      tools: all.filter((e) => e.kind === "tool").length,
      harness: all.filter((e) => e.kind === "harness").length,
    };
    filterEl.innerHTML = [["all", "All"], ["running", "Running"], ["tools", "Tools"], ["harness", "Harness"]].map(([k, lbl]) =>
      `<button type="button" class="af-fchip${harnessFilter === k ? " is-on" : ""}" data-af-hfilter="${k}" aria-pressed="${harnessFilter === k}">${lbl} <span class="tnum">${counts[k]}</span></button>`
    ).join("");
  }

  const streamEl = document.getElementById("af-har-stream");
  if (!streamEl) return;
  const prevTop = streamEl.scrollTop;

  streamEl.innerHTML = filtered.length
    ? filtered.map((ev) => {
      if (ev.kind === "harness") {
        return `<div class="af-hev">
          <span class="af-hev-time mono">${esc(ev.time)}</span>
          <span class="af-hev-badge">HARNESS</span>
          <div class="af-hev-copy"><b>${esc(ev.title)}</b> <span>${esc(ev.detail)}</span></div>
        </div>`;
      }
      const isRun = ev.status === "running";
      const isOpen = !collapsedLogs.has(ev.id);
      const dur = isRun ? `${(ev.baseSec || 1) + tick}s` : (ev.status === "paused" ? "paused" : (ev.dur || "0.4s"));
      const liveLines = isRun && tick > 0
        ? [...(ev.stream || []), STREAM_TICKS[tick % STREAM_TICKS.length]]
        : (ev.stream || []);
      return `<div class="af-tev${isRun ? " is-running" : ""}">
        <button type="button" class="af-tev-hd" data-af-log="${esc(ev.id)}" aria-expanded="${isOpen}">
          <span class="af-tool-dot" aria-hidden="true"></span>
          <span class="af-tool-name">${esc(ev.tool)}</span>
          <span class="af-tool-arg" title="${esc(ev.arg)}">${esc(ev.arg)}</span>
          <span class="af-tool-meta tnum">${esc(dur)} · +${fmtTok(ev.tokens || 0)}</span>
        </button>
        ${isOpen && liveLines.length ? `<pre class="af-tev-out">${liveLines.map((ln) => esc(ln)).join("\n")}${isRun ? '\n<span class="c-caret-blink"></span>' : ""}</pre>` : ""}
      </div>`;
    }).join("")
    : `<div class="af-empty"><p>No ${esc(harnessFilter)} events for ${esc(target.name)}.</p></div>`;

  if (followLive) streamEl.scrollTop = streamEl.scrollHeight;
  else streamEl.scrollTop = prevTop;
}

function focusRightColumnHtml(m, avail, state) {
  const disabled = avail.active ? "" : "disabled";
  const notice = avail.active ? "" : `<div class="callout af-notice" role="status">${ic("info", "ic20")}<div><p style="font-weight:600;color:var(--white)">${esc(avail.title)}</p><p style="font-size:0.8125rem">${esc(avail.reason)}</p></div></div>`;
  const view = state.view || "split";

  return `<section class="af-work-col is-view-${esc(view)}" id="af-work-col" aria-label="${esc(m.name)} Analysis Mode">
    <header class="af-work-bar" role="toolbar" aria-label="Analysis Mode view controls">
      <div class="af-view-seg" role="tablist" aria-label="Analysis Mode layout">
        <button type="button" role="tab" aria-selected="${view === "split"}" data-af-view="split">Messages + Console</button>
        <button type="button" role="tab" aria-selected="${view === "messages"}" data-af-view="messages">Messages only</button>
        <button type="button" role="tab" aria-selected="${view === "harness"}" data-af-view="harness">Console only</button>
      </div>
      <div class="af-bar-actions">
        <button type="button" class="btn ghost icon sm icon-with-tooltip af-icon-toggle" id="af-trace-toggle" aria-pressed="${!!S.consoleTools}" aria-label="Show inline traces">
          ${iconWithTooltip("Show inline traces", "eye")}
        </button>
        <button type="button" class="btn outline sm af-exit-btn" id="af-close-btn" aria-label="Exit Analysis Mode">
          ${ic("minimize", "ic14")}<span>Exit</span>
        </button>
      </div>
    </header>

    <div class="af-roster-bar" id="af-roster-bar" role="group" aria-label="Active session and subagents"></div>

    <div class="af-dual-panes" id="af-dual-panes">
      <section class="af-msg-pane" aria-label="Agent messages">
        <header class="af-pane-head" id="af-msg-head"></header>
        <div class="af-chat-card">
          ${notice}
          <div class="af-messages" id="af-messages">
            <div class="af-thread" id="af-thread"></div>
          </div>
          <div class="af-msg-live-bar" id="af-msg-live-bar" hidden></div>
        </div>
        <form class="af-composer-pill" id="af-prompt-form">
          <label class="sr-only" for="af-prompt-input">Message selected agent</label>
          <input class="af-input" id="af-prompt-input" placeholder="Message or steer ${esc(m.name)}…" autocomplete="off" ${disabled}>
          <button type="button" class="btn outline sm" id="af-composer-stop" hidden>${ic("pause", "ic16")}Stop</button>
          <button type="submit" class="btn primary af-send-btn" id="af-send-btn" ${disabled}>Send</button>
        </form>
      </section>

      <section class="af-har-pane" aria-label="Live harness and tool stream">
        <header class="af-pane-head" id="af-har-head"></header>
        <div class="af-har-filters" id="af-har-filters" role="group" aria-label="Filter harness stream"></div>
        <div class="af-har-stream" id="af-har-stream" aria-live="off"></div>
      </section>
    </div>
  </section>`;
}

function paintFocusSummary(sess, avail, exec) {
  const pct = Math.round(sess.ratio * 100);
  const budgetPct = Math.min(100, Math.round((exec.totalCost / exec.capUsd) * 100));
  const bVal = document.getElementById("af-budget-val");
  if (bVal) bVal.innerHTML = `<b>${fmtUsd(exec.totalCost)}</b> / ${fmtUsd(exec.capUsd)}`;
  const bFill = document.getElementById("af-budget-fill");
  if (bFill) bFill.style.width = `${budgetPct}%`;
  const bMeter = document.getElementById("af-budget-meter");
  if (bMeter) bMeter.dataset.warn = String(budgetPct >= 75);
  const bSplit = document.getElementById("af-budget-split");
  if (bSplit) {
    bSplit.innerHTML = `<span>Main ${fmtUsd(exec.mainCost)} · ${plural(exec.subagents.length, "subagent", "subagents")} ${fmtUsd(exec.subCost)}</span><span>${fmtTok(exec.totalTokens)} total tok</span>`;
  }
  setText("af-ctx-tok", `${pct}% · ${fmtTok(sess.used)} / ${fmtTok(sess.limit)}`);
  const meter = document.getElementById("af-meter");
  if (meter) meter.dataset.warn = String(sess.ratio >= 0.75);
  const fill = document.getElementById("af-meter-fill");
  if (fill) fill.style.width = `${pct}%`;
  const compactBtn = document.getElementById("af-compact-btn");
  if (!compactBtn) return;
  compactBtn.disabled = !avail.active || sess.busy;
  compactBtn.textContent = sess.compacting ? "Compacting…" : "Compact";
}

function telemetryRateLabel(stState, orb, sess) {
  if (stState === "streaming") {
    const tps = Math.max(1, Math.round(orb?.tokensPerSec || sess.liveTokPerSec || 0));
    return { text: `${tps} tok/s`, live: true };
  }
  if (stState === "thinking" || stState === "working" || stState === "running") return { text: "1.4 Hz", live: false };
  if (stState === "compacting") return { text: "1.1 Hz", live: false };
  if (stState === "idle" || stState === "done") return { text: "0.4 Hz", live: false };
  return { text: "—", live: false };
}

function paintFocusTelemetry(state) {
  const { aid, sess, orb } = state;
  const avail = agentSessionAvailability(aid);
  const target = selectedAgentInfo(state);
  const stState = target.isMain
    ? (sess.busy || avail.active ? sess.status.state : avail.state)
    : target.status;
  const tel = document.getElementById("af-telemetry");
  if (tel) tel.dataset.cstate = stState;
  setText("af-state-txt", stState.toUpperCase());
  const rate = telemetryRateLabel(stState, orb, sess);
  setText("af-tps", rate.text);
  const speedWrap = document.getElementById("af-speed");
  if (speedWrap) speedWrap.classList.toggle("is-live", rate.live);
  const cStop = document.getElementById("af-composer-stop");
  if (cStop) cStop.hidden = !(avail.active && target.isMain && sess.busy);
}

function scrollMessagesToBottom(force = false) {
  const box = document.getElementById("af-messages");
  if (!box) return;
  const nearBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 120;
  if (force || nearBottom) box.scrollTop = box.scrollHeight;
}

function paintRosterAndStreams(state) {
  const avail = agentSessionAvailability(state.aid);
  paintFocusSummary(state.sess, avail, state.exec);
  const roster = document.getElementById("af-roster-bar");
  if (roster) roster.innerHTML = renderRosterStripHtml(state);
  renderHarnessPaneContent(state);
  const target = selectedAgentInfo(state);
  const liveEl = document.getElementById("af-msg-live-bar");
  if (liveEl && target.activeTool) {
    const secEl = liveEl.querySelector(".af-live-pill-sec");
    if (secEl) secEl.textContent = `${(target.activeTool.baseSec || 1) + (state.tick || 0)}s`;
  }
}

function paintFocusAll(state, forceScroll = false) {
  paintFocusTelemetry(state);
  paintRosterAndStreams(state);
  renderMessagesPaneContent(state);
  const traceBtn = document.getElementById("af-trace-toggle");
  if (traceBtn) traceBtn.setAttribute("aria-pressed", String(!!S.consoleTools));
  scrollMessagesToBottom(forceScroll);
}

function bindFocusEvents(shell, state) {
  const { aid, sess } = state;
  shell.querySelector("#af-close-btn").addEventListener("click", () => closeAgentFocus(true));
  shell.querySelector("#af-trace-toggle").addEventListener("click", () => {
    setGlobalTrace(!S.consoleTools);
    paintFocusAll(state, false);
  });
  shell.querySelector("#af-composer-stop").addEventListener("click", () => sess.stopRun());
  shell.querySelector("#af-compact-btn").addEventListener("click", () => sess.compactNow());

  /* Scrolling up inside the Harness stream automatically pauses Follow-live so the user never fights streaming output */
  const harStream = shell.querySelector("#af-har-stream");
  if (harStream) {
    harStream.addEventListener("scroll", () => {
      const atBottom = harStream.scrollHeight - harStream.scrollTop - harStream.clientHeight < 28;
      if (!atBottom && state.followLive) {
        state.followLive = false;
        const btn = shell.querySelector("[data-af-follow]");
        if (btn) {
          btn.classList.remove("is-on");
          btn.setAttribute("aria-pressed", "false");
          btn.querySelector("span:last-child").textContent = "Scroll paused";
        }
      }
    }, { passive: true });
  }

  shell.addEventListener("click", (e) => {
    const viewBtn = e.target.closest("[data-af-view]");
    if (viewBtn) {
      state.view = viewBtn.dataset.afView;
      const col = document.getElementById("af-work-col");
      if (col) col.className = `af-work-col is-view-${state.view}`;
      shell.querySelectorAll("[data-af-view]").forEach((b) => b.setAttribute("aria-selected", String(b.dataset.afView === state.view)));
      renderMessagesPaneContent(state);
      return;
    }
    const selBtn = e.target.closest("[data-af-select]");
    if (selBtn) {
      state.selectedTarget = selBtn.dataset.afSelect;
      state.followLive = true;
      paintFocusAll(state, true);
      if (state.orb) state.orb.pulse(0.45);
      return;
    }
    const filterBtn = e.target.closest("[data-af-hfilter]");
    if (filterBtn) {
      state.harnessFilter = filterBtn.dataset.afHfilter;
      renderHarnessPaneContent(state);
      return;
    }
    if (e.target.closest("[data-af-follow]")) {
      state.followLive = !state.followLive;
      renderHarnessPaneContent(state);
      return;
    }
    const logBtn = e.target.closest("[data-af-log]");
    if (logBtn) {
      const id = logBtn.dataset.afLog;
      if (state.collapsedLogs.has(id)) state.collapsedLogs.delete(id);
      else state.collapsedLogs.add(id);
      renderHarnessPaneContent(state);
      return;
    }
    const jumpEvBtn = e.target.closest("[data-af-jump-ev]");
    if (jumpEvBtn) {
      const evId = jumpEvBtn.dataset.afJumpEv;
      if (state.view === "messages") {
        state.view = "split";
        const col = document.getElementById("af-work-col");
        if (col) col.className = "af-work-col is-view-split";
        shell.querySelectorAll("[data-af-view]").forEach((b) => b.setAttribute("aria-selected", String(b.dataset.afView === "split")));
      }
      state.harnessFilter = "all";
      state.followLive = false;
      if (evId) state.collapsedLogs.delete(evId);
      renderHarnessPaneContent(state);
      const targetEl = evId ? shell.querySelector(`[data-af-log="${CSS.escape(evId)}"]`) : null;
      targetEl?.scrollIntoView({ behavior: "smooth", block: "center" });
      return;
    }
  });

  shell.querySelector("#af-thread").addEventListener("click", (e) => {
    const btn = e.target.closest("[data-trace-toggle]");
    if (!btn) return;
    toggleEntryTrace(btn.dataset.traceToggle);
    paintFocusAll(state, false);
  });

  shell.querySelector("#af-prompt-form").addEventListener("submit", (e) => {
    e.preventDefault();
    if (!agentSessionAvailability(aid).active) return;
    const inp = document.getElementById("af-prompt-input"), txt = inp.value.trim();
    if (!txt) return;
    inp.value = "";
    const target = selectedAgentInfo(state);
    if (target.isMain) {
      sess.enqueue("you", "chat", txt, true);
      scrollMessagesToBottom(true);
    } else {
      const sa = target.subagent;
      const t = clockNow().slice(0, 5);
      sa.messages.push({ from: "you", at: t, text: txt });
      sa.events.push({ id: `steer-${Date.now()}`, kind: "harness", time: clockNow(), title: "Owner steer queued", detail: `Direct message delivered to ${sa.name}` });
      paintFocusAll(state, true);
      if (state.orb) state.orb.pulse(0.6);
      setTimeout(() => {
        if (focusState !== state) return;
        sa.messages.push({
          from: "agent",
          at: clockNow().slice(0, 5),
          text: `Got it — folding “${txt}” into my current ${sa.kind} pass and reporting back to ${M[aid].name}.`,
        });
        paintFocusAll(state, true);
      }, 650);
    }
  });
}

function finalizeCloseFocus(state, restoreRail) {
  const { overlay, orb, triggerEl, sess, tickTimer } = state;
  if (tickTimer) clearInterval(tickTimer);
  if (state.tokenRaf) cancelAnimationFrame(state.tokenRaf);
  if (orb._ro) { orb._ro.disconnect(); orb._ro = null; }
  orb.stop();
  overlay.remove();
  document.body.classList.remove("agent-focus-open");
  if (sess && sess.orb === orb) {
    sess.orb = null;
    sess.onChange = null;
    sess.onTokenFrame = null;
  }
  if (restoreRail) {
    resumeRailOrbAfterFocus();
    if (triggerEl?.isConnected) triggerEl.focus({ preventScroll: true });
  }
}

function closeAgentFocus(restoreRail = true) {
  if (!focusState) return;
  const state = focusState;
  focusState = null;
  const shell = state.overlay.firstElementChild;
  const reduced = !!(window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches);
  if (!restoreRail || reduced || !shell) {
    finalizeCloseFocus(state, restoreRail);
    return;
  }
  shell.removeAttribute("data-expanded");
  shell.classList.add("is-closing");
  let done = false;
  const finish = () => { if (done) return; done = true; finalizeCloseFocus(state, true); };
  shell.addEventListener("transitionend", (e) => { if (e.target === shell && e.propertyName === "width") finish(); }, { once: true });
  setTimeout(finish, 300);
}

function openAgentFocus(aid, triggerEl = null) {
  const m = M[aid];
  if (!m) return;
  if (focusState) closeAgentFocus(false);
  stopRailOrbOnly();
  const sess = getConsoleSession(aid);
  const avail = agentSessionAvailability(aid);
  const initialExec = buildExecutionModel(aid, m, sess, avail);

  const state = {
    aid, overlay: null, orb: null, triggerEl, sess, tokenRaf: 0, pendingEntry: null,
    view: "split", selectedTarget: "main", harnessFilter: "all", followLive: true,
    collapsedLogs: new Set(), tick: 0, tickTimer: 0, exec: initialExec,
  };
  focusState = state;

  const overlay = document.createElement("div");
  overlay.id = "agent-focus-root";
  overlay.innerHTML = `<section class="af-shell" role="dialog" aria-modal="true" aria-label="${esc(m.name)} Analysis Mode" data-agent="${esc(aid)}">
    <div class="af-stage"><div class="af-body">${focusLeftColumnHtml(m, sess, avail, initialExec)}${focusRightColumnHtml(m, avail, state)}</div></div>
  </section>`;
  (document.getElementById("content") || document.body).appendChild(overlay);
  state.overlay = overlay;
  document.body.classList.add("agent-focus-open");

  const shell = overlay.firstElementChild;
  const reduced = !!(window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches);
  if (reduced) shell.setAttribute("data-expanded", "");
  else requestAnimationFrame(() => requestAnimationFrame(() => shell.setAttribute("data-expanded", "")));

  const canvas = document.getElementById("af-orb-canvas");
  const orb = new NeuralOrb(canvas);
  orb.setState(avail.active ? sess.status.state : "paused");
  orb.setContext(sess.ratio, true);
  orb.start();
  if (avail.active) orb.pulse(0.8);
  requestAnimationFrame(() => orb.resize());
  if ("ResizeObserver" in window && canvas.parentElement) {
    const ro = new ResizeObserver(() => orb.resize());
    ro.observe(canvas.parentElement);
    orb._ro = ro;
  }
  sess.orb = orb;
  state.orb = orb;

  sess.onChange = () => paintFocusAll(state, false);
  sess.onTokenFrame = (entry) => {
    state.pendingEntry = entry;
    if (state.tokenRaf) return;
    state.tokenRaf = requestAnimationFrame(() => {
      state.tokenRaf = 0;
      const cur = state.pendingEntry;
      if (!cur || focusState !== state) return;
      if (state.selectedTarget === "main") {
        const el = document.querySelector(`#af-thread [data-af-reply="${CSS.escape(cur.id)}"]`);
        if (el) el.innerHTML = `${esc(cur.reply)}${cur.streaming ? '<span class="c-caret-blink"></span>' : ""}`;
        scrollMessagesToBottom(false);
      }
      paintFocusTelemetry(state);
    });
  };

  /* 1s live timer updates active tool elapsed seconds + live streaming log lines without disturbing Messages */
  state.tickTimer = setInterval(() => {
    if (focusState !== state) return;
    state.tick += 1;
    paintRosterAndStreams(state);
  }, 1000);

  bindFocusEvents(shell, state);
  paintFocusAll(state, true);
  const input = document.getElementById("af-prompt-input");
  (input && !input.disabled ? input : document.getElementById("af-close-btn"))?.focus({ preventScroll: true });
}

registerFocusCloser(closeAgentFocus);

export {
  closeAgentFocus,
  isAgentFocusOpen,
  openAgentFocus,
};
