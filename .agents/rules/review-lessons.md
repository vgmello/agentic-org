---
description: Confirmed review and audit findings turned into rules that apply while planning, coding and reviewing every change
---

# Review lessons

Confirmed review and audit findings, written as rules so the same issues are prevented while you
plan and code instead of found at review. They add to the area rules in this folder and never
relax them. Every implementation and review brief includes the Planning section, the section for
each area the work touches, and the Briefs and reviews section. Each rule names its source. It
applies to every change, so it has no path filter.

After every review, sort each confirmed finding into one of three kinds:

- **A gate can check it.** Open or extend a gate task (for example TASK-320). Remove the entry
  here once the gate lands.
- **It is a pattern that can recur.** Add a short rule here, in the same change as the fix.
- **It is a one-off.** No entry.

## Planning

1. **For large or complex work, the plan names its quality design before code.** That means
   where state lives, route and controller boundaries, how work is cancelled and cleaned up, the
   tests each controller needs, the size headroom of every touched file, and any security or
   performance effects. An architecture reviewer checks it first. *Source: TASK-98.5 audit, where
   logic piled up in a route and a capped controller during fix rounds.*
2. **Advisory: extract first when a touched file is near its limit.** This file's own heuristic is
   90% of the limit: 450 or more lines for a Svelte or TypeScript file (limit 500), or 720 or more
   for a Rust file (target 800, hard cap 1,000). No rule or gate sets these numbers. *Source: TASK-98.5 merge review; the Activity feed
   controller went from 472 lines on `v1` to exactly 500.*
3. **Fix rounds re-check all six audit dimensions, not only the finding.** Before committing a
   review fix, check file sizes, controller tests, and whether the new logic belongs in a new
   module. *Source: TASK-98.5 audit.*

## Svelte and UI

These restate §5 and §7 of `svelte-architecture-and-quality.md` where marked, with the failure
that slipped through.

1. **Routes stay thin.** `+page.svelte` composes the frame, a controller and feature components.
   Request ordering, permission checks, event watchers and retries live in a tested module
   `.svelte.ts` controller. *Source: TASK-98.5 audit M1; the Project Files route grew to 197
   lines.*
2. **Write the sibling test with every `.svelte.ts` controller** (restates §7). It covers ignored
   stale results, cancelled superseded and torn-down work, and cleanup when the session ends.
   *Source: TASK-98.5 audit M2; three controllers had no tests.*
3. **Pass a real `AbortSignal` from every load down to the HTTP call** (restates §5). Never pass
   `undefined` for a signal. Use one `AbortController` per load. Abort it when a newer load
   replaces it, when the scope resets and in `dispose()`. Sequence counters only hide stale
   results; they do not stop the work. *Source: TASK-98.5 audit M4; Activity feed reads kept
   running after unmount.*
4. **Treat server protocol values as opaque outside the one module that owns them.** Build and
   parse event cursors only in the platform event code (`platform/http/event-cursor.ts`, beside
   `events.ts`), as the audit's M3 fix recommends. Match
   structured error `code`, `rule` and `field`, never message text. *Source: TASK-98.5 audit M3 and L4; Files recovery matched
   "attachment not found".*
5. **Derive, don't sync** (restates §5; the `void x;` ban comes from audit L3). Never write state
   in an `$effect` in response to a prop; use `$derived`. No `void x;` lines to create effect
   dependencies. *Source: TASK-98.5 audit L2
   and L3.*
6. **Stricter than the gate: a legacy 501–700-line file ends at or below its size at the last
   audit PASS.** Before editing one, note its size at `lastPassSha` in `audit-checkpoint.json`.
   The gate only compares with `v1`. *Source: TASK-98.5 audit L1; CaptureDialog went
   666 → 674 lines.*
7. **Advisory: no dead or test-only exports.** Test through public functions. *Source: TASK-98.5 audit L9.*
8. **When `bun run gate` reports `ACTION REQUIRED` for the audit cadence, follow the §9 procedure
   before closing the work.** *Source: TASK-98.5; the audit ran at 28 commits and 8,470 lines,
   against a trigger of 10 commits or 1,500 lines.*

9. **A control that hides or disables itself when activated says where keyboard focus goes next.**
   Move focus to the control the person needs next, or keep it on a control that stays usable; never
   let it fall to `<body>` (complements the overlay focus rule in §6). *Source: TASK-340; the review caught focus lost when Discard removed
   itself, and the manual pass found the same loss on the Files pager and Save.*

10. **Every UI review builds the merged tree and reports Shell first-paint JS against `v1`.** Stricter
    than the §2 budget gate: growth of more than 0.5 kB from a change that adds no shell feature blocks.
    In modules the shell can reach, avoid top-level `new RegExp(...)` and other calls the bundler cannot
    prove pure; use a regex literal or build the value inside a function. Such calls keep the whole
    module in first paint. *Source: in-product task T-A481 (TASK-411);
    a 20-line refactor of the Chat task-key pattern used top-level `new RegExp`, added 3.8 kB to Shell
    JS (251.7 → 255.5 of 256), and its review ran no build.*

11. **A state switch must not remove the control that caused it.** Retry from an error state, Create
    that triggers a reload, or Save that swaps a view: keep the triggering control mounted through
    the transition (the house `Loaded.svelte` keeps `ErrorState` mounted with `retrying`; a page
    header button outside the state branches survives a reload), or move focus to the page heading
    (`tabindex="-1"`) before the switch. *Source: 2026-12-03 — the A3 panel, T-A647 (connections) and
    T-A649 (runtimes) each lost focus to `<body>` this way and needed a fix round.*

## Rust and data

1. **Before merging `v1` into a branch, list each contract either side changed and keep one test
   per contract.** *Source: TASK-98.5 merge. TASK-285 moved Snoozed paging into SQL, and the
   Inbox fingerprint had to be rebuilt on it.*
2. **Reads that must agree run in one SQLite read transaction and share one filter-and-order
   builder.** For example, a page and its fingerprint or count. *Source: same merge.*
3. **Tests must be able to fail.**
   - Fixtures vary every attribute a filter selects on: sender, reason, each attachment kind and
     both kinds together, a thread with replies, and a second employee or organization for scope.
   - Page loops are bounded.
   - Order assertions use data whose expected order differs from ID and insertion order.

   *Source: TASK-98.5 merge test reviews.*
4. **Never raise a latency budget to make a test pass.** When a latency-budget test fails, rerun
   it three times in isolation and record every run in the review receipt. Compare with unchanged
   `v1` under the same conditions before calling it environmental. *Source: the ACK-1 test
   (`crates/org-office-server/src/chat_calls/tests.rs`) failed while the whole crate's tests ran
   in parallel during the TASK-98.5 closeout and passed in isolation.*

5. **A change to a response the UI decodes greps the UI's readers and runs their tests before it
   merges.** Adding, removing or renaming a field counts. Check decoders, exact-shape checks and e2e
   fakes. *Source: the TASK-337 backend half added `org_position` and `messaging_position` to the
   Chat conversations listing; the UI accepted only a single-key body, so Chat could not load on
   `v1` until a hotfix.*

## Briefs and reviews

1. **Every implementation brief lists** the area rules, the relevant sections of this file, the
   owning contract or spec, the owned files and the checks to run.
2. **Every review brief gives** the diff, the requirements and these rules, never the author's
   conclusions.
3. **Scoped reviews of a single fix also check the six audit dimensions** for the files they touch.
4. **Reproduce before you brief.** Run the failing test, or a one-command reproduction, and read
   the actual error before you write the plan. A reported cause is a hypothesis. *Source: TASK-339;
   AS-10 failed because built-in agents have no actions menu, not because of the reported selector
   collision.*
5. **When a brief points at an existing pattern, name the exact function and check its side effects
   before pointing the brief at it.** Similar helpers often differ in one effect. *Source: TASK-340; `drafts.register` also
   changes the SIGN-15 re-sign-in copy, while `registerRetained` only feeds the leave prompts, so
   the review needed a fix round.*
6. **Briefs give the exact check commands and ask for the report as soon as they pass.** The lead
   checks machine load and the writer's progress if the writer is still running 30 minutes after
   its last commit. *Source: TASK-331; the writer committed within minutes and then spent about 1h45m on
   check reruns on an overloaded Mac.*
7. **Browser checks in briefs name the exact tests.** Give test titles or `-g` filters for the
   changed flows, use `--workers=2`, and check `uptime` first. Compare a failing test with `v1` one
   test at a time; never rerun whole files as a baseline. *Source: TASK-332 U2; a brief that said
   "find the specs" ran 306 cases on a loaded Mac, produced 119 load failures and cost about 35
   minutes.*
