# Development tooling

> CI is deferred until all v1 features are implemented (owner, 2026-12-02). Local checks are the gate. Statements about CI below describe the workflow configuration, which is not a gate.

Use the Rust toolchain in `rust-toolchain.toml`, Node in `.node-version`, and Bun
1.4.4. CI uses the same versions. Install UI dependencies with
`bun install --frozen-lockfile` in `apps/agentic-org-ui`.

## Required local checks

From the repository root:

```sh
cargo fmt --check
CARGO_BUILD_JOBS=2 cargo clippy --locked --workspace --lib --bins --message-format=short -- -D clippy::too_many_lines
CARGO_BUILD_JOBS=2 cargo clippy --locked --workspace --all-targets --keep-going --message-format=short -- -D warnings
CARGO_BUILD_JOBS=2 cargo clippy --locked --workspace --release --lib --bins --message-format=short -- -D clippy::too_many_lines
CARGO_BUILD_JOBS=2 cargo clippy --locked --workspace --release --lib --bins --keep-going --message-format=short -- \
  -D clippy::undocumented_unsafe_blocks -D clippy::allow_attributes_without_reason
# Affected tests only, every category, once before merging (see below)
CARGO_BUILD_JOBS=2 scripts/affected-tests.sh --category all
cargo deny --locked check
gitleaks git --redact
```

**Tests run through `scripts/affected-tests.sh`, on affected code only, by category**
(owner, 2026-12-02). Affected packages are every workspace package the change touches
(commits since the merge-base with `origin/v1`, staged, unstaged and untracked files), plus
their direct dependents when a public API changed (an added or removed `pub` line under
`src/`, or a changed `Cargo.toml`) or with `--dependents`. A file a package compiles in with
`include_str!` or `include_bytes!` selects that package too. Other files outside every
package, such as docs and scripts, select no Rust tests. Workspace Clippy above still compiles everything.

- **While iterating:** `scripts/affected-tests.sh --category unit` for the changed crates.
- **Before merging:** once, after all review fixes are in,
  `scripts/affected-tests.sh --category all`.
- **Never** run `cargo test --workspace` unless the owner asks for it. The whole suite runs
  only on a schedule and files its failures as bugs (see
  [Scheduled full test run](#scheduled-full-test-run)).

The categories are cargo-nextest profiles in `.config/nextest.toml`
([testing policy](.agents/rules/testing-policy.md)), usable without the script as
`cargo nextest run --profile <category> -p <crate>`:

| Category | Tests |
| --- | --- |
| `unit` | library and binary tests (`kind(lib)`, `kind(bin)`); the script adds `cargo test --doc` for packages with doctests, which nextest does not run |
| `integration` | `tests/` targets (`kind(test)`), without the gates |
| `gates` | the `org-platform` gates `file_size_ratchet`, `vsa_structure`, `rust_hygiene`, `platform_conditionals` and `libc_only` always; `engine_boundary` (`org-office`, `org-host`) and `dependency_closure` (`agentic-org-web`) when their crate is affected |
| `perf` | tests with a wall-clock budget, in the `perf` test group; left out of every other category and run serially, alone |

`--category all` runs unit, integration, gates and then perf. `--dry-run` prints the selected
packages and the exact commands without running them, and `--help` lists the other options.
UI changes print the UI checks below; `--category ui` runs them. For `unit` and `integration`,
the script runs the whole selected category in each affected package, including doctests
for `unit`. CodeGraph supports code discovery, not test selection; a file-level impact
graph cannot establish coverage of individual Rust tests. A new test with a wall-clock
budget joins the `perf` filterset in
`.config/nextest.toml` (all of its copies; `scripts/test-affected-tests.sh` checks that they
match). `scripts/test-affected-tests.sh` runs the script's self-test.

CI runs the same workspace Clippy and tests on macOS and Linux, with no package
excluded (`.github/workflows/ci.yml`). On Linux the host starts office workers since
increment X2 of the implementation plan (`backlog/docs/doc-5 - v1-Implementation-Plan.md` in parent `agentic-org-project`), keeps a
release build's secrets in a checked directory since X3 and confines the web process
since X4; the systemd service and container landed in X5. `agentic-org serve` and
`setup` refuse to run as root, so run the tests as an ordinary user. A development
host admits a worker executable that its group can write only when that group is the
user's own private group (the default of an Ubuntu account with a umask of `002`);
the integration tests copy the programs they start into a private folder.

Install `cargo-deny` 0.20.2, `cargo-nextest` 0.9.152 and Gitleaks 8.30.1, for example through
Homebrew.
CI pins the cargo-deny action by commit and verifies the Gitleaks binary checksum.
`deny.toml` checks advisories, licenses, wildcard dependencies and dependency
sources for the supported macOS and Linux targets. Workspace path dependencies
are allowed; unknown registry and Git sources are rejected.

Gitleaks scans complete history. `.gitleaksignore` lists exact historical matches
reviewed as public test keys, test credentials, key hashes, message IDs or prose.
It does not exclude any directory or file from future scanning. Never suppress a
real credential: revoke it and arrange removal instead.

From `apps/agentic-org-ui`:

```sh
bun run lint
bun run format:check
bun run audit:check
bun run check
bun run test
bun run build
bunx --no-install playwright install chromium webkit firefox
bun run test:e2e
bun run test:e2e:csp
bun run test:e2e:csp-gateway
PW_WEBKIT=1 bun run test:e2e --project=webkit --grep @journey
```

Run checks and builds sequentially with browser suites: they share `.svelte-kit`.
Tests must use temporary organization directories, never a person's organization.
CI runs the full Chromium suite, the CSP suite in four shards, real-gateway CSP
checks in all three browsers, and WebKit journeys. Failed tests retain Playwright
traces, screenshots and CI report artifacts. Accessibility checks use axe for
automatically detectable WCAG A/AA issues; keyboard tests remain necessary.

`bun run audit` reports all advisory severities. `audit:check` fails at moderate
and above, including development dependencies. Four low-severity findings in the
existing SvelteKit/cookie/deepmerge dependency graph remain visible in the full
report. The scoped minimatch override patches GHSA-g3hv-75wg-m249 without replacing the
older minimatch 3 API used by other tools.

## Scheduled full test run

The whole workspace suite runs only here, about every 5 hours (owner, 2026-12-02), and each
failing test becomes a Backlog bug. Engineers and agents run only the affected tests above;
nobody runs `cargo test --workspace` by hand unless the owner asks.

`scripts/scheduled-full-tests.sh` runs on a dedicated clean checkout of `v1` (default
`$ORG_PROJECT_ROOT/repos/agentic-org`; `ORG_PROJECT_ROOT` defaults to
`~/projects/agentic-org`). It:

- takes a lock and skips the run when the previous one is still going;
- fetches `origin/v1` and fast-forwards the checkout, refusing one that is dirty or not on `v1`;
- builds in its own target directory, so it never contends with a development checkout's;
- runs every test except `perf` with nextest (`--profile scheduled`, no fail-fast), then the
  doctests, then the `perf` tests serially (`--profile scheduled-perf`); a test still running
  after 10 minutes is killed;
- writes JUnit reports, logs and `summary.json` to
  `~/.local/state/agentic-org/full-tests/runs/<UTC timestamp>/` and keeps the newest 20 runs
  (`--keep`);
- files bugs from the parent repository's Backlog (`$ORG_PROJECT_ROOT`, on `main`): one bug per
  failing test, of type `bug`, labelled `test-failure` and the crate (and `perf` for a
  performance-budget test), with the `v1` commit, a redacted failure excerpt of at most 2 KB,
  the log folder and the acceptance criterion "The test passes on v1, or is fixed or removed
  with a reason". A `Full-test key` line in the description identifies the test (a doctest
  without its line number): while its bug is open, a failure appends a note to it instead of
  filing another, at most once a day or when the test fails again after passing, and a pass
  appends one note saying so. The script never closes a bug.

It exits non-zero only for an infrastructure error (checkout, build, Backlog). `--dry-run`
prints the commands; with `--junit`, `--perf-junit` or `--doctest-log` result files it also
prints the bugs it would create or update, without changing Backlog.
`scripts/test-scheduled-full-tests.sh` runs its self-test against a fake `backlog` CLI.

Install the schedule on macOS (launchd, every 18,000 seconds):

```sh
mkdir -p ~/.local/state/agentic-org/full-tests ~/Library/LaunchAgents
sed -e "s|@HOME@|$HOME|g" -e "s|@PATH@|$PATH|g" \
  scripts/launchd/com.agenticorg.full-tests.plist >~/Library/LaunchAgents/com.agenticorg.full-tests.plist
launchctl bootstrap "gui/$(id -u)" ~/Library/LaunchAgents/com.agenticorg.full-tests.plist
launchctl kickstart "gui/$(id -u)/com.agenticorg.full-tests"   # optional: run once now
# Uninstall:
launchctl bootout "gui/$(id -u)/com.agenticorg.full-tests"
rm ~/Library/LaunchAgents/com.agenticorg.full-tests.plist
```

Run the `sed` from a shell whose `PATH` reaches `cargo`, `cargo-nextest`, `git`, `python3`,
`node` and `backlog`: launchd starts jobs with a minimal `PATH`. Output goes to
`~/.local/state/agentic-org/full-tests/launchd.log`.

On Linux (a systemd user timer, 15 minutes after boot and then every 5 hours):

```sh
mkdir -p ~/.config/systemd/user
cp scripts/systemd/agentic-org-full-tests.service scripts/systemd/agentic-org-full-tests.timer \
  ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now agentic-org-full-tests.timer
# Uninstall:
systemctl --user disable --now agentic-org-full-tests.timer
rm ~/.config/systemd/user/agentic-org-full-tests.{service,timer}
systemctl --user daemon-reload
```

Edit the service's `PATH` when the tools live elsewhere; `journalctl --user -u
agentic-org-full-tests` shows its output.

## Cargo target directories and disk use

Several agents often build side by side, each in its own worktree, and every worktree
has its own `target/`. Keep each one bounded:

- **Line tables only.** The root `Cargo.toml` sets `[profile.dev] debug = "line-tables-only"`,
  and the `test` profile inherits it. Panics and backtraces still show every function,
  file and line, and `target/debug` is about 70% smaller than with full debug info. Build
  with `CARGO_PROFILE_DEV_DEBUG=full` when you need a debugger session.
- **Constrained machines.** On a machine with 4 cores, about 8 GiB of memory and no swap,
  build with `CARGO_BUILD_JOBS=2`, as the checks above do. For a one-off check or test run
  in a short-lived worktree, also set `CARGO_INCREMENTAL=0`. Incremental caches are often
  the biggest part of a debug `target/`, and they only pay off when you edit and rebuild
  in the same worktree.
- **One target per worktree.** Concurrent worktrees should not share one mutable
  `CARGO_TARGET_DIR`. Cargo holds a build lock, so parallel builds queue behind each other.
  Builds with different flags (`RUSTFLAGS`, features, `CARGO_PROFILE_*`) replace each
  other's artifacts and rebuild every time. A shared target also matches artifacts by
  workspace-relative paths, so building another checkout of an older commit can silently
  replace the artifacts of crates you changed, and your tests then run old code. If you
  ever shared a target, run `cargo clean -p <crate>` for each crate you changed before you
  trust a result.
- **Worktree hygiene.** `git worktree remove` deletes the ignored `target/` along with the
  worktree. Office-managed task worktrees are torn down the same way. A worktree you keep
  but no longer build in still holds its `target/`. Remove that with `cargo clean`, or let
  the pruning script below find it.

`scripts/prune-cargo-targets.sh` removes Cargo target directories that have not been used
for a number of days:

```sh
scripts/prune-cargo-targets.sh --dry-run --root ~/projects   # what would go, and its size
scripts/prune-cargo-targets.sh --root ~/projects             # remove targets idle 7+ days
scripts/prune-cargo-targets.sh --max-age-days 0 --root ~/projects   # every idle target
```

It considers only directories that hold Cargo's `CACHEDIR.TAG` and lie strictly inside a
`--root`. It follows no symlinks, skips `.git` and `node_modules`, and finds target
directories up to `--max-depth` levels below a root (default 12, deep enough for
`~/projects` and the office's runtime worktree roots). A target is idle when nothing
anywhere in it changed within `--max-age-days`; with `0` its age is not checked at all. It
never removes a target that is in use: one with a held Cargo lock at any depth (a build,
check, test or run), one whose workspace has a running `cargo`, `rustc`, `rustdoc`, Clippy
or `rust-analyzer` process, or one a running process names on its command line (such as a
test binary). To remove a target it takes every Cargo lock in it, renames it aside within
its parent (`.cargo-prune-*`) while holding them, and only then deletes the renamed tree, so
a build that starts meanwhile builds from scratch and the deletion never touches the new
`target/`. In the rare case that a build creates a new lock in the moment before that
rename, the script puts the directory back. If a new `target/` already exists by then, it
leaves the old one at its `.cargo-prune-*` name for a later run instead. It prints the space
reclaimed, and a second run removes nothing more. It needs `python3`.
`scripts/test-prune-cargo-targets.sh` runs its self-test on throwaway fixtures.

## Lint and formatting

Clippy warns on `dbg!()`, `todo!()`, and `unimplemented!()` in the targets it
checks, including test targets. The local and CI Clippy gates use `-D warnings`
to make these findings errors. Use assertions in tests and explicit error paths
for unsupported production behavior. New Rust workspace members must set
`[lints]` with `workspace = true` in their manifests.

The production Clippy command checks the 200-line limit for library and binary
functions. Test-only code can keep longer scenarios and fixtures. Keep functions
focused and extract coherent steps as their responsibilities grow. The release
Clippy commands check code that builds with debug assertions disabled. They check
length separately so missing safety documentation or reasons does not hide
production function length findings.

The all-targets gate requires safety documentation and a reason on lint
suppressions. Unsafe code lives only in `crates/org-platform` and
`crates/org-platform-host`: every other crate root declares
`#![forbid(unsafe_code)]`, and the workspace's system calls go through their
audited safe wrappers (`org_platform::posix` for plain POSIX calls: descriptors,
directory-relative files, signals, accounts, terminals and the single-threaded
fork; `org_platform::socket::rights` for descriptor passing; the capabilities for
what differs by system). Reuse those and other safe helpers (`std::process::id()`,
`org_proto::zero_bytes`), and add a wrapper to `org-platform` rather than `unsafe`
anywhere else. Inside the platform crates, add a `// SAFETY:` comment directly on
the `unsafe` block explaining why its preconditions hold. Use a narrowly scoped
`#[expect(lint_name, reason = "...")]` for unconditional exceptions (or
`allow(..., reason = "...")` when a lint fires only on a subset of
targets/profiles), and remove expectations when they no longer apply.
`crates/org-platform/tests/rust_hygiene.rs` (one of the required `org-platform` gates) enforces
cross-platform `allow` reasons, `write_volatile` confinement and unsafe
confinement (a missing `forbid` or any `unsafe` outside the platform crates
beyond its exact, shrink-only `ALLOWED_UNSAFE` entries fails) via
`syn`/`proc_macro2`. When editing Linux platform
adapters on macOS, also run
`cargo clippy --locked -p org-platform -p org-platform-host --all-targets --all-features --target x86_64-unknown-linux-gnu -- -D warnings`.
The [unsafe documentation pilot inventory](docs/unsafe-documentation-pilot.md)
records the starting findings for cleanup.

ESLint runs the recommended JavaScript, TypeScript and Svelte rules. Its
`eslint-suppressions.json` records existing per-file/rule debt. Additional findings
fail, and obsolete suppressions must be pruned with `eslint --prune-suppressions`.
Do not use `--suppress-all` during normal development.

`format:check` checks every supported tracked or untracked UI file. Only files
whose contents exactly match a SHA-256 entry in `scripts/format-baseline.json` can
skip formatting.
New or edited files must pass Prettier. Format individual files with
`bunx --no-install prettier --write <files>`; `bun run format` formats the whole UI.
The Playwright configuration preserves its literal layout because existing gate
guards parse that layout. Changes to baselines require explicit review; do not
regenerate `scripts/format-baseline.json` to make a failing check pass.

## AI tools

Agents discover the committed skills in `.agents/skills`, among them shadcn-svelte,
Microsoft's Playwright CLI and the Svelte skills `svelte-code-writer` and
`svelte-core-bestpractices`. `skills-lock.json` records their sources. `AGENTS.md`
("Tools for agents") lists every tool agents need; they are required, and work does
not start until `.agents/check-tools.sh` passes. Follow the UI's
`AGENTS.md` for Svelte documentation and autofixer use.

Both harnesses get the same tools from committed configuration:

| Tool | Claude Code | Codex |
| --- | --- | --- |
| Instructions | `AGENTS.md` (with `.claude -> .agents` bootstrap) | `AGENTS.md` |
| Required-tools check (`.agents/check-tools.sh`) | session start and Edit/Write hooks in `.agents/settings.json` | run with `--codex` before work |
| Svelte MCP, pinned `@sveltejs/mcp` | `.mcp.json` | `.codex/config.toml` |
| Skills (`.agents/skills`) | via `.claude -> .agents` symlink | `.agents/skills` |
| Rust, TypeScript and Svelte language servers | LSP plugins in `.agents/settings.json` (Svelte: the repository's `svelte-lsp` plugin in `.agents/marketplace`) | `scripts/lsp-mcp-bridge.mjs` entries in `.codex/config.toml` |

Trust the project when Claude Code asks, so it installs the plugins and starts the
servers. Install the binaries both harnesses run:

```sh
rustup component add rust-analyzer rust-src
bun add --global --exact typescript@6.0.3 typescript-language-server@6.1.0 svelte-language-server@0.18.6
```

Codex and Antigravity bridge those language servers through the committed zero-dependency
`scripts/lsp-mcp-bridge.mjs` script (runs on the pinned Node version; no separate Go/bridge install
is required). Run `bun install` in `apps/agentic-org-ui` before the Svelte MCP starts.
`bun run mcp:svelte` starts the same pinned server by hand.

CodeGraph is optional for local code discovery. Install the pinned version once, then
initialize the index from the root of each checkout you want to index:

```sh
npm install -g @colbymchenry/codegraph@1.6.7
codegraph init --local-only
```

The SQLite index is local to each checkout at `.codegraph/codegraph.db` and is ignored
by Git. Query it with `codegraph explore "<symbol or question>"` or the
`codegraph_explore` MCP tool when configured. There are no runtime downloads or
`npx` invocations. Confined EU agents can use the native language servers and search
tools when CodeGraph is not installed or the checkout is not indexed.

The browser skill uses a separate global CLI so its Playwright dependency cannot
change the application's test runner. Install its pinned version:

```sh
bun add --global --exact @playwright/cli@0.1.24
```

Ensure Bun's global bin directory is on `PATH`. Start the app in its test mode
(`vite dev --mode e2e`, as the Playwright configuration does) to exercise
fake-backed flows; normal development shows areas without a server adapter as
unavailable. Browser-agent snapshots and local
session state belong in ignored `.playwright-cli/` or `.playwright/` directories.
Newly installed skills are available to an agent from its next turn.

`cargo-nextest` runs the test categories: `scripts/affected-tests.sh` selects the affected
packages and runs the categories' nextest profiles from `.config/nextest.toml` (see
[Required local checks](#required-local-checks)). The whole-workspace suite is not a
per-change check; it runs only on the [schedule](#scheduled-full-test-run).
