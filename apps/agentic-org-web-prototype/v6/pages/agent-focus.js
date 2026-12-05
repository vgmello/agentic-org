import { M, OFFICES, P } from "../data.js";
import { S } from "../state.js";
import { esc, ic, iconWithTooltip, plural, toast } from "../ui.js";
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
   - Left column: full-size 430x430 neural orb (never shrunk) + Total Session Budget & Tech.
   - Right workspace:
     1. Selectable Agent Roster Strip (Main session + every spawned Subagent)
     2. Full-width Main Console with filter chips (All | Messages | Running | Tools | Harness) & Following-live lock
     3. Clean Send bar at the bottom feeding messages/steers directly into the Main Console. */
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

function clockNow() {
  return new Date().toTimeString().slice(0, 8);
}

/* Tailored live execution seeds per agent (interleaved messages, intermediate updates, harness events, streaming tools) */
const AGENT_EXEC_SEED = {
  ada: {
    branch: "v1-poc · T-A112",
    capUsd: 12.0,
    mainCost: 1.12,
    mainMessages: [
      {
        id: "hm-1", from: "intermediate", trigger: "Session wake · HQ (EU)", at: "06:44",
        thought: "Thought 8s", toolsSummary: "Ran 2 tools",
        text: "Bound external session on HQ (EU) and loaded T-A112 scope. Splitting IA v2 re-sequencing across 3 parallel subagents: Nav Route Auditor, Slice Dependency Planner, and CSP Fixture Verifier.",
      },
      {
        id: "hm-2", from: "intermediate", trigger: "Subagent done · CSP Fixture Verifier", at: "06:46",
        thought: "Thought 5s", toolsSummary: "14 CSP pass",
        text: "CSP Fixture Verifier finished green — all 14 CSP assertions passed across Graphite, Ocean, Report Light, Report Night, and Classic with zero inline-script violations.",
      },
      {
        id: "hm-3", from: "intermediate", trigger: "In progress · 2 subagents running", at: "06:48",
        thought: "Thought 11s", toolsSummary: "Running grep_search",
        text: "Scanning navWorkspace references across apps/agentic-org-ui now before locking the final slice order. Nav Route Auditor and Slice Dependency Planner will fold in next.",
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
          { id: "sn-m1", from: "system", at: "06:45", text: "Tasked by Ada: Audit every Sidebar route against IA v2 slice order and flag broken breadcrumbs." },
          { id: "sn-m2", from: "agent", at: "06:47", text: "Mapped 14 routes in apps/agentic-org-ui/src/routes. Found 2 stale redirects under /projects/[id]/rules needing /processes. Reading Sidebar.svelte now." },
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
          { id: "sp-m1", from: "system", at: "06:45", text: "Tasked by Ada: Re-sequence T-A70 UI slices against IA v2 and verify backend dependencies." },
          { id: "sp-m2", from: "agent", at: "06:48", text: "Slice 1 (shell typography) and Slice 2 (Chat rail + sticky headers) can run in parallel. Pulling T-A70 dependency graph via agent-os." },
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
          { id: "sc-m1", from: "system", at: "06:45", text: "Tasked by Ada: Verify CSP browser test fixtures against all 5 active themes." },
          { id: "sc-m2", from: "agent", at: "06:46", text: "All 14 CSP assertions passed across Graphite, Ocean, Report Light, Report Night, and Classic with zero violations." },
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
        thought: "Thought 12s", toolsSummary: "Edited decode.rs",
        text: "Split decode_envelope_v1() into crates/org-proto/src/codec/decode.rs. Running affected unit tests while Encoder Wire Diff verifies zero wire-byte drift.",
      },
      {
        id: "km-2", from: "intermediate", trigger: "Subagent done · Fixture Compat Check", at: "06:46",
        thought: "Thought 4s", toolsSummary: "32 wire tests pass",
        text: "Fixture Compat Check passed 32/32 wire_compat tests in 2.11s. Waiting on org-sync unit tests before requesting review from Tomas.",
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
          { id: "ke-m1", from: "system", at: "06:46", text: "Tasked by Kai: Verify zero wire-byte drift between old and split encoders." },
          { id: "ke-m2", from: "agent", at: "06:48", text: "19/22 frame variants byte-identical so far; checking AttachmentRef now." },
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
          { id: "kf-m1", from: "system", at: "06:45", text: "Tasked by Kai: Run wire_compat fixture suite." },
          { id: "kf-m2", from: "agent", at: "06:46", text: "All 32 wire_compat fixtures passed cleanly on first try." },
        ],
        events: [
          { id: "kf-1", kind: "tool", tool: "run_command", arg: "cargo nextest run -p org-proto wire_compat", status: "done", dur: "2.1s", tokens: 960, time: "06:46:00", stream: ["Summary [2.11s] 32 tests run: 32 passed, 0 skipped"] },
        ],
      },
    ],
  },
};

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
          { id: `sm-${aid}-1`, from: "system", at: "06:46", text: `Tasked by ${m.name}: Gather context for "${m.task || "active work"}".` },
          { id: `sm-${aid}-2`, from: "agent", at: "06:47", text: "Reading current spec & recent commits to summarize constraints before editing." },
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
          { id: `sm-${aid}-3`, from: "system", at: "06:45", text: `Tasked by ${m.name}: Run affected unit checks.` },
          { id: `sm-${aid}-4`, from: "agent", at: "06:46", text: "All affected unit checks green (0 failures)." },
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
        thought: "Thought 9s", toolsSummary: "Ran 2 tools",
        text: `Working on "${m.task || "active queue"}". ${m.goal || "Intermediate progress and subagent handoffs stream directly into the Console."}`,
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

/* Build the unified Console feed AND compact Message index for the currently selected agent (Main or Subagent) */
function selectedAgentModel(state) {
  const m = M[state.aid];
  const { exec, sess } = state;

  if (state.selectedTarget === "main") {
    const avail = agentSessionAvailability(state.aid);
    const st = sess.busy || avail.active ? sess.status : { state: avail.state };
    const chatEntries = sess.entries.filter((en) => en.from === "you");
    const turns = chatEntries.length ? chatEntries : sess.entries;

    /* Compact messages list (feeds into Main Console) */
    const compactMsgs = [];
    turns.forEach((en) => {
      compactMsgs.push({ id: `turn-${en.id}`, kind: "you", who: "You", at: "now", text: en.text });
      if (en.reply) compactMsgs.push({ id: `turn-${en.id}`, kind: "agent", who: m.name, at: "now", text: en.reply });
    });
    exec.mainMessages.forEach((hm) => {
      compactMsgs.push({ id: `msg-${hm.id}`, kind: "intermediate", who: hm.trigger, at: hm.at, text: hm.text });
    });

    /* Unified Main Console chronological timeline: harness + tools + intermediate messages + user/agent turns */
    const consoleItems = [];
    turns.forEach((en) => {
      consoleItems.push({ kind: "turn", id: `turn-${en.id}`, entry: en });
    });
    const evs = exec.mainEvents;
    const hms = exec.mainMessages;
    /* Interleave harness/tool events with intermediate updates cleanly */
    if (evs[0]) consoleItems.push({ ...evs[0], consoleId: `ev-${evs[0].id}` });
    if (hms[0]) consoleItems.push({ kind: "intermediate", consoleId: `msg-${hms[0].id}`, ...hms[0] });
    if (evs[1]) consoleItems.push({ ...evs[1], consoleId: `ev-${evs[1].id}` });
    if (evs[2]) consoleItems.push({ ...evs[2], consoleId: `ev-${evs[2].id}` });
    if (hms[1]) consoleItems.push({ kind: "intermediate", consoleId: `msg-${hms[1].id}`, ...hms[1] });
    if (hms[2]) consoleItems.push({ kind: "intermediate", consoleId: `msg-${hms[2].id}`, ...hms[2] });
    evs.slice(3).forEach((ev) => consoleItems.push({ ...ev, consoleId: `ev-${ev.id}` }));
    hms.slice(3).forEach((hm) => consoleItems.push({ kind: "intermediate", consoleId: `msg-${hm.id}`, ...hm }));

    return {
      id: "main",
      isMain: true,
      name: m.name,
      model: m.setup?.model || "Claude Opus",
      status: st.state,
      compactMsgs,
      consoleItems,
      activeTool: evs.find((e) => e.status === "running") || null,
    };
  }

  const sa = exec.subagents.find((x) => x.id === state.selectedTarget) || exec.subagents[0];
  const compactMsgs = (sa.messages || []).map((msg) => ({
    id: `sub-${msg.id}`,
    kind: msg.from,
    who: msg.from === "you" ? "You" : msg.from === "system" ? "Tasked" : sa.name,
    at: msg.at,
    text: msg.text,
  }));

  const consoleItems = [];
  const evs = sa.events || [];
  const msgs = sa.messages || [];
  if (evs[0]) consoleItems.push({ ...evs[0], consoleId: `ev-${evs[0].id}` });
  if (msgs[0]) consoleItems.push({ kind: "submsg", consoleId: `sub-${msgs[0].id}`, ...msgs[0], author: sa.name });
  evs.slice(1, 3).forEach((ev) => consoleItems.push({ ...ev, consoleId: `ev-${ev.id}` }));
  if (msgs[1]) consoleItems.push({ kind: "submsg", consoleId: `sub-${msgs[1].id}`, ...msgs[1], author: sa.name });
  evs.slice(3).forEach((ev) => consoleItems.push({ ...ev, consoleId: `ev-${ev.id}` }));
  msgs.slice(2).forEach((msg) => consoleItems.push({ kind: "submsg", consoleId: `sub-${msg.id}`, ...msg, author: sa.name }));

  return {
    id: sa.id,
    isMain: false,
    name: sa.name,
    model: sa.model,
    status: sa.status,
    subagent: sa,
    compactMsgs,
    consoleItems,
    activeTool: evs.find((e) => e.status === "running") || null,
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

/* ---------------------------------------------------------------- Right Workspace: Roster + HERO Main Console + Tiny Messages Feed */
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

function renderConsoleTurnHtml(en, consoleId, hi) {
  const traceHtml = renderTurnTraceHtml(en);
  const showReply = Boolean(en.reply) || en.phase === "streaming";
  const replyHtml = showReply
    ? `<div class="af-reply-text" data-af-reply="${esc(en.id)}">${esc(en.reply)}${en.streaming ? '<span class="c-caret-blink"></span>' : ""}</div>`
    : "";
  return `<article class="af-turn af-con-item${hi ? " is-flash" : ""}" data-con-id="${esc(consoleId)}" data-entry-id="${esc(en.id)}">
    <div class="af-msg-user is-you"><div class="af-user-bubble">${esc(en.text)}</div></div>
    ${replyHtml}
    <div class="af-turn-trace">${traceHtml}</div>
  </article>`;
}

function formatToolAsShellCmd(ev) {
  const arg = ev.arg || "";
  if (ev.tool === "run_command") return arg;
  if (ev.tool === "agent-os") return `agent-os ${arg}`;
  if (ev.tool === "grep_search") {
    const m = arg.match(/^(.+?)\s+(?:across|in)\s+(.+)$/);
    return m ? `rg -n ${JSON.stringify(m[1].trim())} ${m[2].trim()}` : `rg -n ${arg}`;
  }
  if (ev.tool === "read_file") return `cat ${arg}`;
  if (ev.tool === "list_dir") return `ls -la ${arg}`;
  if (ev.tool === "edit_file") return `apply_patch ${arg}`;
  return `${ev.tool} ${arg}`.trim();
}

/* Parse read-only command → response pairs from session shell lines and agent tool calls */
function extractShellCommands(state, target) {
  const cmds = [];
  if (target.isMain && Array.isArray(state.sess.shellLines)) {
    const lines = state.sess.shellLines;
    let cur = null;
    lines.forEach((ln, idx) => {
      if (ln.cls === "c-shell-cmd") {
        cur = {
          id: `sh-sess-${idx}`,
          cmd: ln.txt,
          responseLines: [],
          status: ln.running ? "running" : "done",
          dur: ln.running ? `${1 + (state.tick % 9)}s` : "0.2s",
          time: "06:44",
        };
        cmds.push(cur);
      } else if (ln.cls === "c-shell-out" && cur) {
        cur.responseLines.push(...String(ln.txt).split("\n"));
      }
    });
  }
  const evs = target.isMain ? state.exec.mainEvents : (target.subagent?.events || []);
  evs.filter((ev) => ev.kind === "tool").forEach((ev) => {
    const isRun = ev.status === "running";
    const dur = isRun ? `${(ev.baseSec || 1) + state.tick}s` : (ev.status === "paused" ? "paused" : (ev.dur || "0.4s"));
    const base = ev.stream || [];
    const responseLines = isRun && state.tick > 0
      ? [...base, STREAM_TICKS[state.tick % STREAM_TICKS.length]]
      : [...base];
    cmds.push({
      id: `sh-ev-${ev.id}`,
      cmd: formatToolAsShellCmd(ev),
      responseLines,
      status: ev.status || "done",
      dur,
      time: (ev.time || "").slice(0, 5),
    });
  });
  return cmds;
}

function isShellCmdExpanded(state, item) {
  if (state.shellToggled.has(item.id)) return state.shellToggled.get(item.id);
  return item.status === "running";
}

function renderMainConsoleContent(state) {
  const target = selectedAgentModel(state);
  const { paneMode, consoleFilter, tick, followLive, collapsedLogs, highlightId } = state;
  const all = target.consoleItems;
  const runningCount = all.filter((i) => i.status === "running").length;
  const msgKinds = new Set(["turn", "intermediate", "submsg"]);
  const shellCmds = extractShellCommands(state, target);

  const filtered = all.filter((i) => {
    if (consoleFilter === "messages") return msgKinds.has(i.kind);
    if (consoleFilter === "running") return i.status === "running";
    if (consoleFilter === "tools") return i.kind === "tool";
    if (consoleFilter === "harness") return i.kind === "harness";
    return true;
  });

  const headEl = document.getElementById("af-con-head");
  if (headEl) {
    headEl.innerHTML = `<div class="af-pane-title-wrap">
      <div class="af-mode-tabs" role="tablist" aria-label="Analysis view">
        <button type="button" role="tab" class="af-mode-tab${paneMode === "console" ? " is-on" : ""}" data-af-pane="console" aria-selected="${paneMode === "console"}">Console</button>
        <button type="button" role="tab" class="af-mode-tab${paneMode === "shell" ? " is-on" : ""}" data-af-pane="shell" aria-selected="${paneMode === "shell"}">${ic("terminal", "ic14")}Live Shell <span class="tnum">${shellCmds.length}</span></button>
      </div>
      <span class="af-pane-target">${esc(target.name)}</span>
      ${!target.isMain ? `<span class="af-research-tag" title="Direct subagent steering runtime support is under R&D">Subagent · R&amp;D</span>` : ""}
      ${runningCount ? `<span class="af-exec-live-tag">${runningCount} RUNNING</span>` : `<span class="af-pane-sub">IDLE</span>`}
    </div>
    <button type="button" class="af-follow-btn${followLive ? " is-on" : ""}" data-af-follow aria-pressed="${followLive}" title="Lock scroll to latest live output">
      <span class="af-pulse-dot" aria-hidden="true"></span><span>${followLive ? "Following live" : "Scroll paused"}</span>
    </button>`;
  }

  const filterEl = document.getElementById("af-con-filters");
  if (filterEl) {
    if (paneMode === "shell") {
      const m = M[state.aid];
      const hostSlug = (state.exec.officeName || "hq").toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
      const userSlug = target.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "");
      const allOpen = shellCmds.length > 0 && shellCmds.every((c) => isShellCmdExpanded(state, c));
      filterEl.innerHTML = `<div class="af-shell-meta">
        <span class="af-sh-host mono">${esc(userSlug)}@${esc(hostSlug)} ~/${esc(m.setup?.home || "workspace")}</span>
        <span class="af-sh-ro" title="Read-only view parsed from agent commands and tool responses">${ic("lock", "ic12")}Read-only · Agent shell</span>
        <span class="af-sh-spacer"></span>
        <button type="button" class="af-fchip" data-af-sh-all="${allOpen ? "collapse" : "expand"}">${allOpen ? "Collapse all" : "Expand all"}</button>
        <button type="button" class="af-fchip" data-af-sh-copy>Copy log</button>
      </div>`;
    } else {
      const counts = {
        all: all.length,
        messages: all.filter((i) => msgKinds.has(i.kind)).length,
        running: runningCount,
        tools: all.filter((i) => i.kind === "tool").length,
        harness: all.filter((i) => i.kind === "harness").length,
      };
      filterEl.innerHTML = [["all", "All"], ["messages", "Messages"], ["running", "Running"], ["tools", "Tools"], ["harness", "Harness"]].map(([k, lbl]) =>
        `<button type="button" class="af-fchip${consoleFilter === k ? " is-on" : ""}" data-af-cfilter="${k}" aria-pressed="${consoleFilter === k}">${lbl} <span class="tnum">${counts[k]}</span></button>`
      ).join("");
    }
  }

  const streamEl = document.getElementById("af-con-stream");
  if (!streamEl) return;
  const prevTop = streamEl.scrollTop;
  streamEl.classList.toggle("is-shell-view", paneMode === "shell");

  if (paneMode === "shell") {
    streamEl.innerHTML = shellCmds.length
      ? shellCmds.map((c) => {
        const isRun = c.status === "running";
        const isOpen = isShellCmdExpanded(state, c);
        const lineCount = c.responseLines.length;
        const summary = isRun ? "streaming…" : (lineCount ? `${lineCount} ${lineCount === 1 ? "line" : "lines"}` : "no output");
        return `<div class="af-sh-item${isRun ? " is-running" : ""}${isOpen ? " is-open" : ""}">
          <button type="button" class="af-sh-cmd" data-af-sh-cmd="${esc(c.id)}" aria-expanded="${isOpen}">
            <span class="af-sh-chev" aria-hidden="true">${isOpen ? "▾" : "▸"}</span>
            <span class="af-sh-prompt" aria-hidden="true">$</span>
            <span class="af-sh-txt">${esc(c.cmd)}${isRun && !isOpen ? ' <span class="c-caret-blink"></span>' : ""}</span>
            <span class="af-sh-meta tnum">
              <span class="af-sh-stat${isRun ? " is-run" : ""}">${isRun ? "RUNNING" : "exit 0"}</span>
              <span>${esc(c.dur)}</span>
              <span class="af-sh-lines">${esc(summary)}</span>
            </span>
          </button>
          ${isOpen ? `<pre class="af-sh-res">${c.responseLines.length ? c.responseLines.map((ln) => esc(ln)).join("\n") : "<span class=\"af-sh-empty-out\">(no stdout)</span>"}${isRun ? '\n<span class="c-caret-blink"></span>' : ""}</pre>` : ""}
        </div>`;
      }).join("")
      : `<div class="af-empty"><p>No commands executed yet for ${esc(target.name)}.</p></div>`;
    if (followLive) streamEl.scrollTop = streamEl.scrollHeight;
    else streamEl.scrollTop = prevTop;
    return;
  }

  streamEl.innerHTML = filtered.length
    ? filtered.map((item) => {
      const cid = item.consoleId || item.id;
      const hi = highlightId && highlightId === cid;
      if (item.kind === "turn") return renderConsoleTurnHtml(item.entry, cid, hi);
      if (item.kind === "intermediate") {
        return `<article class="af-turn af-turn-inter af-con-item${hi ? " is-flash" : ""}" data-con-id="${esc(cid)}">
          <div class="af-inter-strip">
            <span class="af-inter-pill">Intermediate</span>
            <span class="af-inter-trig">${esc(item.trigger)}</span>
            <span class="af-inter-meta mono">${esc(item.thought)} · ${esc(item.toolsSummary)}</span>
            <time class="mono">${esc(item.at)}</time>
          </div>
          <div class="af-reply-text">${esc(item.text)}</div>
        </article>`;
      }
      if (item.kind === "submsg") {
        if (item.from === "you") {
          return `<article class="af-turn af-con-item${hi ? " is-flash" : ""}" data-con-id="${esc(cid)}"><div class="af-msg-user is-you"><div class="af-user-bubble">${esc(item.text)}</div></div></article>`;
        }
        if (item.from === "system") {
          return `<div class="af-sys-note af-con-item${hi ? " is-flash" : ""}" data-con-id="${esc(cid)}"><span class="mono">${esc(item.at)}</span> ${esc(item.text)}</div>`;
        }
        return `<article class="af-turn af-con-item${hi ? " is-flash" : ""}" data-con-id="${esc(cid)}">
          <div class="af-sub-reply-hd"><b>${esc(item.author)}</b><span class="mono">${esc(item.at)}</span></div>
          <div class="af-reply-text">${esc(item.text)}</div>
        </article>`;
      }
      if (item.kind === "harness") {
        return `<div class="af-hev" data-con-id="${esc(cid)}">
          <span class="af-hev-time mono">${esc(item.time)}</span>
          <span class="af-hev-badge">HARNESS</span>
          <div class="af-hev-copy"><b>${esc(item.title)}</b> <span>${esc(item.detail)}</span></div>
        </div>`;
      }
      const isRun = item.status === "running";
      const isOpen = !collapsedLogs.has(item.id);
      const dur = isRun ? `${(item.baseSec || 1) + tick}s` : (item.status === "paused" ? "paused" : (item.dur || "0.4s"));
      const liveLines = isRun && tick > 0
        ? [...(item.stream || []), STREAM_TICKS[tick % STREAM_TICKS.length]]
        : (item.stream || []);
      return `<div class="af-tev${isRun ? " is-running" : ""}" data-con-id="${esc(cid)}">
        <button type="button" class="af-tev-hd" data-af-log="${esc(item.id)}" aria-expanded="${isOpen}">
          <span class="af-tool-dot" aria-hidden="true"></span>
          <span class="af-tool-name">${esc(item.tool)}</span>
          <span class="af-tool-arg" title="${esc(item.arg)}">${esc(item.arg)}</span>
          <span class="af-tool-meta tnum">${esc(dur)} · +${fmtTok(item.tokens || 0)}</span>
        </button>
        ${isOpen && liveLines.length ? `<pre class="af-tev-out">${liveLines.map((ln) => esc(ln)).join("\n")}${isRun ? '\n<span class="c-caret-blink"></span>' : ""}</pre>` : ""}
      </div>`;
    }).join("")
    : `<div class="af-empty"><p>No ${esc(consoleFilter)} items for ${esc(target.name)}.</p></div>`;

  if (followLive) streamEl.scrollTop = streamEl.scrollHeight;
  else streamEl.scrollTop = prevTop;
}

function syncConsoleComposer(state) {
  const target = selectedAgentModel(state);
  const avail = agentSessionAvailability(state.aid);
  const input = document.getElementById("af-prompt-input");
  const sendBtn = document.getElementById("af-send-btn");
  if (input) {
    input.placeholder = !avail.active
      ? `${avail.title} — unavailable`
      : target.isMain
        ? `Send message to ${target.name}…`
        : `Steer ${target.name} (subagent · queues at next turn)…`;
    input.disabled = !avail.active;
  }
  if (sendBtn) sendBtn.disabled = !avail.active;
}

function focusRightColumnHtml(m, avail) {
  const disabled = avail.active ? "" : "disabled";
  const notice = avail.active ? "" : `<div class="callout af-notice" role="status">${ic("info", "ic20")}<div><p style="font-weight:600;color:var(--white)">${esc(avail.title)}</p><p style="font-size:0.8125rem">${esc(avail.reason)}</p></div></div>`;

  return `<section class="af-work-col" id="af-work-col" aria-label="${esc(m.name)} Analysis Mode">
    <header class="af-work-bar" role="toolbar" aria-label="Analysis Mode controls">
      <div class="af-roster-bar" id="af-roster-bar" role="group" aria-label="Active session and subagents"></div>
      <div class="af-bar-actions">
        <button type="button" class="btn ghost icon sm icon-with-tooltip af-icon-toggle" id="af-trace-toggle" aria-pressed="${!!S.consoleTools}" aria-label="Show inline traces">
          ${iconWithTooltip("Show inline traces", "eye")}
        </button>
        <button type="button" class="btn outline sm af-exit-btn" id="af-close-btn" aria-label="Exit Analysis Mode">
          ${ic("minimize", "ic14")}<span>Exit</span>
        </button>
      </div>
    </header>

    <section class="af-con-pane" aria-label="Main Console live stream">
      <header class="af-pane-head" id="af-con-head"></header>
      <div class="af-har-filters" id="af-con-filters" role="group" aria-label="Filter Console"></div>
      ${notice}
      <div class="af-con-stream" id="af-con-stream" aria-live="off"></div>
    </section>

    <form class="af-send-bar" id="af-prompt-form">
      <label class="sr-only" for="af-prompt-input">Send message to Console</label>
      <input class="af-send-input" id="af-prompt-input" placeholder="Send message to ${esc(m.name)}…" autocomplete="off" ${disabled}>
      <button type="button" class="btn outline sm" id="af-composer-stop" hidden>${ic("pause", "ic14")}Stop</button>
      <button type="submit" class="btn primary sm af-send-btn" id="af-send-btn" ${disabled}>Send</button>
    </form>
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
  const target = selectedAgentModel(state);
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

function paintLiveConsoleTick(state) {
  const avail = agentSessionAvailability(state.aid);
  paintFocusSummary(state.sess, avail, state.exec);
  const roster = document.getElementById("af-roster-bar");
  if (roster) roster.innerHTML = renderRosterStripHtml(state);
  renderMainConsoleContent(state);
}

function paintFocusAll(state) {
  paintFocusTelemetry(state);
  paintLiveConsoleTick(state);
  syncConsoleComposer(state);
  const traceBtn = document.getElementById("af-trace-toggle");
  if (traceBtn) traceBtn.setAttribute("aria-pressed", String(!!S.consoleTools));
}

function bindFocusEvents(shell, state) {
  const { aid, sess } = state;
  shell.querySelector("#af-close-btn").addEventListener("click", () => closeAgentFocus(true));
  shell.querySelector("#af-trace-toggle").addEventListener("click", () => {
    setGlobalTrace(!S.consoleTools);
    paintFocusAll(state);
  });
  shell.querySelector("#af-composer-stop").addEventListener("click", () => sess.stopRun());
  shell.querySelector("#af-compact-btn").addEventListener("click", () => sess.compactNow());

  const conStream = shell.querySelector("#af-con-stream");
  if (conStream) {
    conStream.addEventListener("scroll", () => {
      const atBottom = conStream.scrollHeight - conStream.scrollTop - conStream.clientHeight < 28;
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
    conStream.addEventListener("click", (e) => {
      const btn = e.target.closest("[data-trace-toggle]");
      if (!btn) return;
      toggleEntryTrace(btn.dataset.traceToggle);
      paintFocusAll(state);
    });
  }

  shell.addEventListener("click", (e) => {
    const paneBtn = e.target.closest("[data-af-pane]");
    if (paneBtn) {
      state.paneMode = paneBtn.dataset.afPane;
      state.followLive = true;
      renderMainConsoleContent(state);
      return;
    }
    const shCmdBtn = e.target.closest("[data-af-sh-cmd]");
    if (shCmdBtn) {
      const id = shCmdBtn.dataset.afShCmd;
      const target = selectedAgentModel(state);
      const item = extractShellCommands(state, target).find((c) => c.id === id);
      const curOpen = item ? isShellCmdExpanded(state, item) : false;
      state.shellToggled.set(id, !curOpen);
      state.followLive = false;
      renderMainConsoleContent(state);
      return;
    }
    const shAllBtn = e.target.closest("[data-af-sh-all]");
    if (shAllBtn) {
      const expand = shAllBtn.dataset.afShAll === "expand";
      const target = selectedAgentModel(state);
      extractShellCommands(state, target).forEach((c) => state.shellToggled.set(c.id, expand));
      renderMainConsoleContent(state);
      return;
    }
    if (e.target.closest("[data-af-sh-copy]")) {
      const target = selectedAgentModel(state);
      const lines = extractShellCommands(state, target).map((c) => `$ ${c.cmd}\n${c.responseLines.join("\n")}`).join("\n\n");
      const ta = document.createElement("textarea");
      ta.value = lines;
      ta.style.cssText = "position:fixed;opacity:0";
      document.body.appendChild(ta); ta.select();
      try { document.execCommand("copy"); toast("Shell log copied.", "check-circle"); } finally { ta.remove(); }
      return;
    }
    const selBtn = e.target.closest("[data-af-select]");
    if (selBtn) {
      state.selectedTarget = selBtn.dataset.afSelect;
      state.highlightId = null;
      state.followLive = true;
      paintFocusAll(state);
      if (state.orb) state.orb.pulse(0.45);
      return;
    }
    const filterBtn = e.target.closest("[data-af-cfilter]");
    if (filterBtn) {
      state.consoleFilter = filterBtn.dataset.afCfilter;
      renderMainConsoleContent(state);
      return;
    }
    if (e.target.closest("[data-af-follow]")) {
      state.followLive = !state.followLive;
      renderMainConsoleContent(state);
      return;
    }
    const logBtn = e.target.closest("[data-af-log]");
    if (logBtn) {
      const id = logBtn.dataset.afLog;
      if (state.collapsedLogs.has(id)) state.collapsedLogs.delete(id);
      else state.collapsedLogs.add(id);
      renderMainConsoleContent(state);
      return;
    }
  });

  shell.querySelector("#af-prompt-form").addEventListener("submit", (e) => {
    e.preventDefault();
    if (!agentSessionAvailability(aid).active) return;
    const inp = document.getElementById("af-prompt-input"), txt = inp.value.trim();
    if (!txt) return;
    inp.value = "";
    state.followLive = true;
    const target = selectedAgentModel(state);
    if (target.isMain) {
      sess.enqueue("you", "chat", txt, true);
      paintFocusAll(state);
    } else {
      const sa = target.subagent;
      const t = clockNow().slice(0, 5);
      const mid = `u-${Date.now()}`;
      sa.messages.push({ id: mid, from: "you", at: t, text: txt });
      sa.events.push({ id: `steer-${Date.now()}`, kind: "harness", time: clockNow(), title: "Message fed to Console", detail: `Direct steer delivered to ${sa.name}` });
      state.highlightId = `sub-${mid}`;
      paintFocusAll(state);
      if (state.orb) state.orb.pulse(0.6);
      setTimeout(() => {
        if (focusState !== state) return;
        const rid = `r-${Date.now()}`;
        sa.messages.push({
          id: rid,
          from: "agent",
          at: clockNow().slice(0, 5),
          text: `Got it — folding “${txt}” into my current ${sa.kind} pass and reporting back to ${M[aid].name}.`,
        });
        state.highlightId = `sub-${rid}`;
        paintFocusAll(state);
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
    paneMode: "console", selectedTarget: "main", consoleFilter: "all", followLive: true,
    collapsedLogs: new Set(), shellToggled: new Map(), highlightId: null, tick: 0, tickTimer: 0, exec: initialExec,
  };
  focusState = state;

  const overlay = document.createElement("div");
  overlay.id = "agent-focus-root";
  overlay.innerHTML = `<section class="af-shell" role="dialog" aria-modal="true" aria-label="${esc(m.name)} Analysis Mode" data-agent="${esc(aid)}">
    <div class="af-stage"><div class="af-body">${focusLeftColumnHtml(m, sess, avail, initialExec)}${focusRightColumnHtml(m, avail)}</div></div>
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

  sess.onChange = () => paintFocusAll(state);
  sess.onTokenFrame = (entry) => {
    state.pendingEntry = entry;
    if (state.tokenRaf) return;
    state.tokenRaf = requestAnimationFrame(() => {
      state.tokenRaf = 0;
      const cur = state.pendingEntry;
      if (!cur || focusState !== state) return;
      if (state.selectedTarget === "main") {
        const el = document.querySelector(`#af-con-stream [data-af-reply="${CSS.escape(cur.id)}"]`);
        if (el) el.innerHTML = `${esc(cur.reply)}${cur.streaming ? '<span class="c-caret-blink"></span>' : ""}`;
      }
      paintFocusTelemetry(state);
    });
  };

  state.tickTimer = setInterval(() => {
    if (focusState !== state) return;
    state.tick += 1;
    paintLiveConsoleTick(state);
  }, 1000);

  bindFocusEvents(shell, state);
  paintFocusAll(state);
  const input = document.getElementById("af-prompt-input");
  (input && !input.disabled ? input : document.getElementById("af-close-btn"))?.focus({ preventScroll: true });
}

registerFocusCloser(closeAgentFocus);

export {
  closeAgentFocus,
  isAgentFocusOpen,
  openAgentFocus,
};
