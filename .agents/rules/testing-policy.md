# Testing policy

Owner rule, 2026-12-02. It applies to every engineer and agent, human or AI, and to every
language in this repository. Tests are a cost: every test is code to maintain, and run
time on every change. A test earns its place only by protecting something that matters.

## Write a test only when it protects one of these

1. **User-visible behaviour** through the real path (CLI, socket, HTTP or UI), for example
   creating a task, sending a message, or restarting and reading back.
2. **A contract** other code or another process relies on: wire formats, data contracts,
   receipts and the idempotency key.
3. **A security or isolation boundary:** authorization, sandbox masks, path validation,
   redaction or secrets.
4. **A regression that actually happened:** exactly one test per fixed bug. It must fail
   without the fix, and you show that once.
5. **An architecture gate** (`crates/org-platform/tests/`, plus `engine_boundary` and
   `dependency_closure`). These are the only tests that may assert on code structure.
6. **New non-trivial logic** (a branch, a loop, a parser, money or security, or a whole new
   script or app): one small test or assert-based self-check, per item 15 of the engineering
   principles in `AGENTS.md`. Trivial changes need none.

## Do not write

- **Tests for old inputs, legacy formats or compatibility.** There is no legacy (`AGENTS.md`
  rule 7). When code is removed, its tests are removed in the same change.
- **Near-duplicate matrices.** One representative case per behaviour; add a case only when
  it exercises a different code path.
- **Tests that pin internals:** private helpers, exact log text, internal call order or
  intermediate data shapes. Test the outcome, not how it was reached. Exception (owner,
  2026-12-02): every Svelte `.svelte.ts` controller keeps the sibling test file that
  [`svelte-architecture-and-quality.md`](svelte-architecture-and-quality.md) §7 requires:
  stale answers ignored, superseded calls cancelled through their `AbortSignal`, and
  `appSession.onSessionEnded()` cleanup. It tests those outcomes, not other internals.
- **Tests that restate the type system or the compiler,** for example that a struct
  serializes its own fields.
- **Speculative tests** for behaviour no task requires.
- **Coverage padding.** Coverage is not a goal.

When unsure, prefer one end-to-end test of the vertical slice over many unit tests of its
layers.

## Categories and when tests run

Tests fall into four categories:

- **unit:** library and binary tests (`kind(lib)`, `kind(bin)`), plus doctests.
- **integration:** `tests/` targets (`kind(test)`).
- **gates:** the `org-platform` gate tests listed in `DEVELOPMENT.md` (Required local
  checks), plus `engine_boundary` (`org-office`, `org-host`) and `dependency_closure`
  (`agentic-org-web`) when their crate is affected.
- **perf:** tests with a wall-clock budget. They always run alone and serially, never
  alongside other builds.

Each category is a cargo-nextest profile in `.config/nextest.toml`. Run tests through
`scripts/affected-tests.sh`, which selects the affected code and runs it by category.

When each category runs:

- **While iterating:** `scripts/affected-tests.sh --category unit`, the tests of the crates
  you changed.
- **Before merging:** `scripts/affected-tests.sh --category all`, once, after all review fixes
  are in. Affected means every crate the change touches, plus its direct dependents when it
  changes a public API. Workspace Clippy still compiles everything. See
  [`DEVELOPMENT.md`](../../DEVELOPMENT.md#required-local-checks).
- **Whole workspace:** never run `cargo test --workspace` for a change, unless the owner asks.
  The full suite runs only on a schedule, about every 5 hours
  (`scripts/scheduled-full-tests.sh`), and each failing test is filed as a Backlog bug.

A reviewer may reject a test that breaks this policy, just as it would reject wrong code.
