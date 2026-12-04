import { M, OFFICES, P } from "../data.js";
import { S } from "../state.js";
import { esc, ic, iconWithTooltip, isRemoteMember, plural } from "../ui.js";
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
   Ball stays anchored on the left at full size (never shrunk); right pane shows live execution across
   Main Session, spawned Subagents, running Tools, plus Direct Session Chat, with Total Session Budget & Tech. */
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

/* Tailored, live-feeling execution topology per agent so every agent shows realistic Main + Subagents + Tools + Budget + Tech. */
const AGENT_EXEC_SEED = {
  ada: {
    branch: "v1-poc · T-A112",
    capUsd: 12.0,
    mainCost: 1.12,
    mainActiveTool: { tool: "grep_search", arg: "navWorkspace across apps/agentic-org-ui", status: "running", baseSec: 2, tokens: 1840 },
    subagents: [
      {
        id: "sa-nav", name: "Nav Route Auditor", kind: "research", model: "Claude Sonnet", status: "running",
        ctxUsed: 24200, ctxLimit: 200000, cost: 0.18, elapsedSec: 42,
        tools: [
          { tool: "read_file", arg: "apps/agentic-org-ui/src/lib/shell/Sidebar.svelte", status: "running", baseSec: 1, tokens: 2400 },
          { tool: "list_dir", arg: "apps/agentic-org-ui/src/routes", status: "done", dur: "0.3s", tokens: 620 },
          { tool: "grep_search", arg: "aria-current in src/lib/shell", status: "done", dur: "0.4s", tokens: 910 },
        ],
      },
      {
        id: "sa-plan", name: "Slice Dependency Planner", kind: "planner", model: "Claude Opus", status: "running",
        ctxUsed: 41600, ctxLimit: 200000, cost: 0.39, elapsedSec: 74,
        tools: [
          { tool: "agent-os", arg: "task deps --id T-A70 --format json", status: "running", baseSec: 3, tokens: 1120 },
          { tool: "read_file", arg: "backlog/docs/doc-5 - v1-Implementation-Plan.md", status: "done", dur: "0.5s", tokens: 4300 },
        ],
      },
      {
        id: "sa-csp", name: "CSP Fixture Verifier", kind: "verifier", model: "Claude Sonnet", status: "done",
        ctxUsed: 18400, ctxLimit: 200000, cost: 0.15, elapsedSec: 58,
        tools: [
          { tool: "run_command", arg: "bun test csp-gates --reporter compact", status: "done", dur: "3.4s", tokens: 1290 },
          { tool: "read_file", arg: "apps/agentic-org-ui/tests/csp.spec.ts", status: "done", dur: "0.2s", tokens: 1480 },
        ],
      },
    ],
  },
  kai: {
    branch: "feat/codec-2a32b · T-A121",
    capUsd: 10.0,
    mainCost: 0.86,
    mainActiveTool: { tool: "run_command", arg: "scripts/affected-tests.sh --category unit", status: "running", baseSec: 4, tokens: 2150 },
    subagents: [
      {
        id: "sa-enc", name: "Encoder Wire Diff", kind: "research", model: "gpt-6.1-sol", status: "running",
        ctxUsed: 31200, ctxLimit: 200000, cost: 0.24, elapsedSec: 51,
        tools: [
          { tool: "read_file", arg: "crates/org-proto/src/codec/encode.rs", status: "running", baseSec: 1, tokens: 3100 },
          { tool: "grep_search", arg: "WireFrame::decode crates/org-proto", status: "done", dur: "0.4s", tokens: 880 },
        ],
      },
      {
        id: "sa-fix", name: "Fixture Compatibility Check", kind: "verifier", model: "gpt-6.1-sol", status: "done",
        ctxUsed: 16800, ctxLimit: 200000, cost: 0.12, elapsedSec: 36,
        tools: [
          { tool: "run_command", arg: "cargo nextest run -p org-proto wire_compat", status: "done", dur: "2.1s", tokens: 960 },
        ],
      },
    ],
  },
  rowan: {
    branch: "fix/custody-lock · T-A118",
    capUsd: 12.0,
    mainCost: 0.94,
    mainActiveTool: { tool: "read_file", arg: "crates/org-sync/src/custody_lease.rs", status: "running", baseSec: 2, tokens: 2890 },
    subagents: [
      {
        id: "sa-lock", name: "Custody Race Reproducer", kind: "verifier", model: "Claude Opus", status: "running",
        ctxUsed: 35400, ctxLimit: 200000, cost: 0.31, elapsedSec: 63,
        tools: [
          { tool: "run_command", arg: "cargo nextest run -p org-sync custody_reconnect", status: "running", baseSec: 5, tokens: 1620 },
          { tool: "grep_search", arg: "acquire_writer_lock crates/", status: "done", dur: "0.3s", tokens: 740 },
        ],
      },
      {
        id: "sa-adr", name: "ADR Contract Cross-Check", kind: "research", model: "Claude Sonnet", status: "done",
        ctxUsed: 19200, ctxLimit: 200000, cost: 0.14, elapsedSec: 29,
        tools: [
          { tool: "read_file", arg: "backlog/docs/organization-data/doc-72.md", status: "done", dur: "0.4s", tokens: 2410 },
        ],
      },
    ],
  },
};

function buildExecutionModel(aid, m, sess, avail) {
  const seed = AGENT_EXEC_SEED[aid];
  const isActive = avail.active;
  const subagents = seed
    ? seed.subagents.map((sa) => ({
      ...sa,
      status: isActive ? sa.status : (sa.status === "running" ? "paused" : sa.status),
      tools: sa.tools.map((t) => ({ ...t, status: !isActive && t.status === "running" ? "paused" : t.status })),
    }))
    : [
      {
        id: `sa-${aid}-1`,
        name: `${m.role} Context Reader`,
        kind: "research",
        model: m.setup?.model || "Claude Sonnet",
        status: isActive ? "running" : "paused",
        ctxUsed: 19400,
        ctxLimit: 200000,
        cost: 0.16,
        elapsedSec: 34,
        tools: [
          { tool: "read_file", arg: m.setup?.home ? `${m.setup.home}/plan.md` : "backlog/docs/doc-5.md", status: isActive ? "running" : "paused", baseSec: 2, tokens: 1750 },
          { tool: "agent-os", arg: "task list --mine --format json", status: "done", dur: "0.4s", tokens: 680 },
        ],
      },
      {
        id: `sa-${aid}-2`,
        name: "Local Verification Runner",
        kind: "verifier",
        model: "Claude Sonnet",
        status: "done",
        ctxUsed: 12100,
        ctxLimit: 200000,
        cost: 0.09,
        elapsedSec: 22,
        tools: [
          { tool: "run_command", arg: "scripts/affected-tests.sh --category unit", status: "done", dur: "1.9s", tokens: 890 },
        ],
      },
    ];

  const recentSteps = sess.entries.flatMap((en) => en.steps || []).slice(-5).reverse().map((s) => ({
    tool: s.tool,
    arg: s.arg,
    status: "done",
    dur: "0.6s",
    tokens: s.tokens,
  }));

  const mainTools = [];
  if (isActive && (sess.busy || seed?.mainActiveTool)) {
    mainTools.push(seed?.mainActiveTool || {
      tool: "agent-os",
      arg: `task inspect --focus "${m.task || "current queue"}"`,
      status: "running",
      baseSec: 2,
      tokens: 1340,
    });
  }
  mainTools.push(...recentSteps);
  if (!mainTools.length) {
    mainTools.push(
      { tool: "read_file", arg: "AGENTS.md", status: "done", dur: "0.2s", tokens: 1240 },
      { tool: "agent-os", arg: "context --format yaml", status: "done", dur: "0.3s", tokens: 920 },
    );
  }

  const mainCost = (seed?.mainCost ?? 0.64) + (sess.stats.toolCalls * 0.03);
  const subCost = subagents.reduce((acc, s) => acc + s.cost, 0);
  const totalCost = mainCost + subCost;
  const capUsd = seed?.capUsd ?? 10.0;
  const subTokens = subagents.reduce((acc, s) => acc + s.ctxUsed, 0);
  const totalTokens = sess.used + subTokens;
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
    mainTools,
    subagents,
  };
}

function collectRunningTools(exec, tick) {
  const running = [];
  exec.mainTools.forEach((t) => {
    if (t.status === "running") running.push({ owner: "Main session", ownerId: "main", ...t, liveSec: (t.baseSec || 1) + tick });
  });
  exec.subagents.forEach((sa) => {
    sa.tools.forEach((t) => {
      if (t.status === "running") running.push({ owner: sa.name, ownerId: sa.id, ...t, liveSec: (t.baseSec || 1) + tick });
    });
  });
  return running;
}

function focusLeftColumnHtml(m, sess, avail, exec) {
  const st = sess.busy || avail.active ? sess.status : { state: avail.state, detail: avail.title.toLowerCase() };
  const pct = Math.round(sess.ratio * 100);
  const budgetPct = Math.min(100, Math.round((exec.totalCost / exec.capUsd) * 100));
  const canCompact = avail.active && !sess.busy;
  const remote = isRemoteMember(focusState?.aid || m.id);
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

function renderToolRow(t, tick) {
  const isRun = t.status === "running";
  const isPaused = t.status === "paused";
  const dur = isRun ? `${(t.baseSec || 1) + tick}s` : (isPaused ? "paused" : (t.dur || "0.4s"));
  return `<div class="af-tool-row${isRun ? " is-running" : ""}${isPaused ? " is-paused" : ""}">
    <span class="af-tool-dot" aria-hidden="true"></span>
    <span class="af-tool-name">${esc(t.tool)}</span>
    <span class="af-tool-arg" title="${esc(t.arg)}">${esc(t.arg)}</span>
    <span class="af-tool-meta tnum">${esc(dur)} · +${fmtTok(t.tokens || 0)}</span>
  </div>`;
}

function renderExecutionPanelHtml(m, sess, avail, exec, state) {
  const tick = state.tick || 0;
  const runningTools = collectRunningTools(exec, tick);
  const runningSubs = exec.subagents.filter((s) => s.status === "running").length;
  const totalTools = exec.mainTools.length + exec.subagents.reduce((a, s) => a + s.tools.length, 0);
  const mainOpen = state.expandedNodes.has("main");
  const st = sess.busy || avail.active ? sess.status : { state: avail.state };

  const runningStrip = runningTools.length
    ? `<div class="af-running-strip" aria-label="Tools currently executing">
        <span class="af-running-hd"><span class="af-pulse-dot" aria-hidden="true"></span><b>${plural(runningTools.length, "tool", "tools")} running</b></span>
        <div class="af-running-chips">
          ${runningTools.map((rt) => `<button type="button" class="af-run-chip" data-af-jump="${esc(rt.ownerId)}" title="${esc(rt.owner)}: ${esc(rt.tool)} ${esc(rt.arg)}">
            <span class="af-run-who">${esc(rt.owner)}</span>
            <span class="af-run-tool">${esc(rt.tool)}</span>
            <span class="af-run-sec tnum">${rt.liveSec}s</span>
          </button>`).join("")}
        </div>
      </div>`
    : `<div class="af-running-strip is-idle">
        <span class="af-running-hd"><span class="af-idle-dot" aria-hidden="true"></span>No tools executing right now</span>
        <span class="muted tnum">${plural(totalTools, "tool call", "tool calls")} recorded in session</span>
      </div>`;

  const mainNode = `<div class="af-node is-main${mainOpen ? " is-open" : ""}" data-af-node="main">
    <button type="button" class="af-node-hd" data-af-toggle="main" aria-expanded="${mainOpen}">
      <span class="af-node-chev">${ic(mainOpen ? "chev-down" : "chev-right", "ic14")}</span>
      <span class="af-node-badge is-${esc(st.state === "streaming" || st.state === "working" || st.state === "thinking" ? "running" : st.state)}">${esc(st.state)}</span>
      <div class="af-node-copy">
        <div class="af-node-title">Main session <span class="af-node-task">· ${esc(m.task || "Standing by for instructions")}</span></div>
        <div class="af-node-sub mono">${esc(m.setup?.model || "Claude Opus")} · ${fmtTok(sess.used)} ctx · ${fmtUsd(exec.mainCost)} · ${plural(exec.mainTools.length, "tool", "tools")}</div>
      </div>
    </button>
    ${mainOpen ? `<div class="af-node-body">${exec.mainTools.map((t) => renderToolRow(t, tick)).join("")}</div>` : ""}
  </div>`;

  const subNodes = exec.subagents.map((sa) => {
    const open = state.expandedNodes.has(sa.id);
    const liveElapsed = sa.status === "running" ? sa.elapsedSec + tick : sa.elapsedSec;
    const activeTool = sa.tools.find((t) => t.status === "running") || sa.tools[0];
    return `<div class="af-node is-sub${open ? " is-open" : ""}" data-af-node="${esc(sa.id)}">
      <button type="button" class="af-node-hd" data-af-toggle="${esc(sa.id)}" aria-expanded="${open}">
        <span class="af-node-chev">${ic(open ? "chev-down" : "chev-right", "ic14")}</span>
        <span class="af-node-badge is-${esc(sa.status)}">${esc(sa.status)}</span>
        <div class="af-node-copy">
          <div class="af-node-title">${esc(sa.name)} <span class="af-node-kind">${esc(sa.kind)}</span></div>
          <div class="af-node-sub mono">
            ${esc(sa.model)} · ${fmtTok(sa.ctxUsed)} ctx · ${fmtUsd(sa.cost)} · ${fmtElapsed(liveElapsed)}
            ${!open && activeTool ? ` · <span class="af-inline-tool">${esc(activeTool.tool)}(${esc(activeTool.arg.slice(0, 34))}${activeTool.arg.length > 34 ? "…" : ""})</span>` : ""}
          </div>
        </div>
      </button>
      ${open ? `<div class="af-node-body">${sa.tools.map((t) => renderToolRow(t, tick)).join("")}</div>` : ""}
    </div>`;
  }).join("");

  return `<section class="af-exec-card" aria-label="Live execution tree">
    <header class="af-exec-head">
      <div class="af-exec-title-wrap">
        <h3 class="af-exec-title">Live execution</h3>
        <span class="af-exec-counts tnum">1 main · ${exec.subagents.length} subagents (${runningSubs} running) · ${totalTools} tools</span>
      </div>
      <span class="af-exec-live-tag">${runningTools.length ? "LIVE" : "IDLE"}</span>
    </header>
    ${runningStrip}
    <div class="af-exec-tree">
      ${mainNode}
      <div class="af-sub-rail" aria-label="Spawned subagents">${subNodes}</div>
    </div>
  </section>`;
}

function focusRightColumnHtml(m, avail, state) {
  const disabled = avail.active ? "" : "disabled";
  const notice = avail.active ? "" : `<div class="callout af-notice" role="status">${ic("info", "ic20")}<div><p style="font-weight:600;color:var(--white)">${esc(avail.title)}</p><p style="font-size:0.8125rem">${esc(avail.reason)}</p></div></div>`;
  const placeholder = avail.active ? `Message or steer ${esc(m.name)}…` : `${esc(avail.title)} — chat unavailable`;
  const view = state.view || "split";

  return `<section class="af-work-col is-view-${esc(view)}" id="af-work-col" aria-label="${esc(m.name)} live execution and session chat">
    <header class="af-work-bar" role="toolbar" aria-label="Analysis Mode view controls">
      <div class="af-view-seg" role="tablist" aria-label="Analysis layout">
        <button type="button" role="tab" aria-selected="${view === "split"}" data-af-view="split">Split view</button>
        <button type="button" role="tab" aria-selected="${view === "exec"}" data-af-view="exec">Execution only</button>
        <button type="button" role="tab" aria-selected="${view === "chat"}" data-af-view="chat">Chat only</button>
      </div>
      <div class="af-bar-actions">
        <button type="button" class="btn ghost icon sm icon-with-tooltip af-icon-toggle" id="af-trace-toggle" aria-pressed="${!!S.consoleTools}" aria-label="Show all traces">
          ${iconWithTooltip("Show all traces", "eye")}
        </button>
        <button type="button" class="btn outline sm af-exit-btn" id="af-close-btn" aria-label="Exit Analysis Mode">
          ${ic("minimize", "ic14")}<span>Exit</span>
        </button>
      </div>
    </header>

    <div class="af-exec-slot" id="af-exec-slot"></div>

    <div class="af-chat-col" id="af-chat-col" aria-label="Chat with ${esc(m.name)}">
      <div class="af-chat-card">
        ${notice}
        <div class="af-messages" id="af-messages">
          <div class="af-thread" id="af-thread"></div>
        </div>
      </div>
      <form class="af-composer-pill" id="af-prompt-form">
        <label class="sr-only" for="af-prompt-input">Message ${esc(m.name)}</label>
        <input class="af-input" id="af-prompt-input" placeholder="${placeholder}" autocomplete="off" ${disabled}>
        <button type="button" class="btn outline sm" id="af-composer-stop" hidden>${ic("pause", "ic16")}Stop</button>
        <button type="submit" class="btn primary af-send-btn" id="af-send-btn" ${disabled}>Send</button>
      </form>
    </div>
  </section>`;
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
  if (stState === "thinking" || stState === "working") return { text: "1.4 Hz", live: false };
  if (stState === "compacting") return { text: "1.1 Hz", live: false };
  if (stState === "idle") return { text: "0.4 Hz", live: false };
  return { text: "—", live: false };
}

function paintFocusTelemetry(aid, sess, orb) {
  const avail = agentSessionAvailability(aid);
  const st = sess.busy || avail.active ? sess.status : { state: avail.state, detail: avail.title.toLowerCase() };
  const tel = document.getElementById("af-telemetry");
  if (tel) tel.dataset.cstate = st.state;
  setText("af-state-txt", st.state.toUpperCase());
  const rate = telemetryRateLabel(st.state, orb, sess);
  setText("af-tps", rate.text);
  const speedWrap = document.getElementById("af-speed");
  if (speedWrap) speedWrap.classList.toggle("is-live", rate.live);
  const cStop = document.getElementById("af-composer-stop");
  if (cStop) cStop.hidden = !(avail.active && sess.busy);
}

function scrollFocusToBottom(force = false) {
  const box = document.getElementById("af-messages");
  if (!box) return;
  const nearBottom = box.scrollHeight - box.scrollTop - box.clientHeight < 120;
  if (force || nearBottom) box.scrollTop = box.scrollHeight;
}

function paintFocusExecution(state) {
  const m = M[state.aid];
  const avail = agentSessionAvailability(state.aid);
  const exec = buildExecutionModel(state.aid, m, state.sess, avail);
  state.exec = exec;
  paintFocusSummary(state.sess, avail, exec);
  const slot = document.getElementById("af-exec-slot");
  if (slot) slot.innerHTML = renderExecutionPanelHtml(m, state.sess, avail, exec, state);
}

function paintFocusAll(state, forceScroll = false) {
  const { aid, sess, orb } = state;
  paintFocusTelemetry(aid, sess, orb);
  paintFocusExecution(state);
  const thread = document.getElementById("af-thread");
  if (!thread) return;
  const chatEntries = sess.entries.filter((en) => en.from === "you");
  const shown = chatEntries.length ? chatEntries : sess.entries;
  thread.innerHTML = shown.length
    ? shown.map((en) => focusTurnHtml(en)).join("")
    : `<div class="af-empty"><p>Start a conversation with ${esc(M[aid].name)}.</p></div>`;
  const traceBtn = document.getElementById("af-trace-toggle");
  if (traceBtn) traceBtn.setAttribute("aria-pressed", String(!!S.consoleTools));
  scrollFocusToBottom(forceScroll);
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

  shell.addEventListener("click", (e) => {
    const viewBtn = e.target.closest("[data-af-view]");
    if (viewBtn) {
      state.view = viewBtn.dataset.afView;
      const col = document.getElementById("af-work-col");
      if (col) col.className = `af-work-col is-view-${state.view}`;
      shell.querySelectorAll("[data-af-view]").forEach((b) => b.setAttribute("aria-selected", String(b.dataset.afView === state.view)));
      return;
    }
    const toggleBtn = e.target.closest("[data-af-toggle]");
    if (toggleBtn) {
      const id = toggleBtn.dataset.afToggle;
      if (state.expandedNodes.has(id)) state.expandedNodes.delete(id);
      else state.expandedNodes.add(id);
      paintFocusExecution(state);
      return;
    }
    const jumpBtn = e.target.closest("[data-af-jump]");
    if (jumpBtn) {
      const id = jumpBtn.dataset.afJump;
      state.expandedNodes.add(id);
      paintFocusExecution(state);
      shell.querySelector(`[data-af-node="${CSS.escape(id)}"]`)?.scrollIntoView({ behavior: "smooth", block: "nearest" });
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
    sess.enqueue("you", "chat", txt, true);
    scrollFocusToBottom(true);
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
  const defaultExpanded = new Set(["main", ...initialExec.subagents.filter((s) => s.status === "running").slice(0, 1).map((s) => s.id)]);

  const state = {
    aid, overlay: null, orb: null, triggerEl, sess, tokenRaf: 0, pendingEntry: null,
    view: "split", expandedNodes: defaultExpanded, tick: 0, tickTimer: 0, exec: initialExec,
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
      const el = document.querySelector(`#af-thread [data-af-reply="${CSS.escape(cur.id)}"]`);
      if (el) el.innerHTML = `${esc(cur.reply)}${cur.streaming ? '<span class="c-caret-blink"></span>' : ""}`;
      paintFocusTelemetry(aid, sess, orb);
      scrollFocusToBottom(false);
    });
  };

  /* Live 1-second timer advances elapsed counters for active tools and running subagents */
  state.tickTimer = setInterval(() => {
    if (focusState !== state) return;
    state.tick += 1;
    paintFocusExecution(state);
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
