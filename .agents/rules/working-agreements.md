# Working agreements for engineers and agents

Owner rules, 2026-12-02. They apply to every human engineer and every AI agent (Claude
Code, Codex, any other) working in this repository. They exist because one pull request
took days of review loops, full test runs and contention between agents.

## Scope and pull requests

- **Keep pull requests small:** one usable outcome per change. Don't bundle cleanups,
  fixes found along the way, or the next increment into the same pull request.
- **Don't add scope to a change under review.** New findings become Backlog tasks unless
  they are a regression the change itself introduces.

## Reviews

- **Every change gets one fresh, independent review of its final diff before it merges.**
- **The review blocks only on correctness regressions, security problems or data loss that
  the change introduces, or that make a required local check or architecture gate fail.**
  Everything else (style, nice-to-have, pre-existing issues)
  becomes a follow-up Backlog task.
- **If the review blocks,** fix the blocker, then have a fresh reviewer check only that
  fix commit. Don't repeat the full review of the unchanged diff.
- **A delegated implementer does not start reviews.** The lead (or you, if you work alone)
  arranges the one fresh review.

## Checks

Follow [testing-policy.md](testing-policy.md) and
[`DEVELOPMENT.md`](../../DEVELOPMENT.md#required-local-checks):

- **Iterating:** run the tests of the code you changed
  (`scripts/affected-tests.sh --category unit`).
- **Before merging:** run the affected crates' tests once
  (`scripts/affected-tests.sh --category all`), plus workspace Clippy and the gates: the
  `org-platform` gate tests listed in `DEVELOPMENT.md` (Required local checks), plus
  `engine_boundary` (`org-office`, `org-host`) and `dependency_closure`
  (`agentic-org-web`) when their crate is affected.
- **Never** run the whole test suite per change; it runs on a 5-hour schedule
  (`scripts/scheduled-full-tests.sh`) that files failures as Backlog bugs.
- **CI is deferred** until all v1 features are implemented. GitHub is remote storage, and
  local checks are the gate.

## Shared machines and agents

- **At most two source writers at a time** (up to three agents counting a reviewer), and
  only one heavy `cargo` build or test job runs on a machine at once.
- **Stop only processes you started,** by process ID or your own worktree path. Never run
  broad `pkill` patterns.
- **Reuse a few long-lived worktrees.** Clean up a worktree, its branches and its
  temporary files as soon as its work is merged or abandoned. A worktree with uncommitted
  work is archived to a pushed `wip/<name>` branch, never force-removed.
- **Agents report briefly:** a receipt under about 300 words (what changed, check results,
  decisions needed), with full logs written to a file.
- **Agents wait for their own checks** and report once at the end.

## Persisted formats and shared instances

- **Before merging a change to a persisted format** (host database, office database, vault, journal,
  any schema version), tell the other lead sessions and the EU operator what changes and how a running
  instance is fixed by hand. There are no migrations before v1 ships (owner, 2026-12-03; TASK-380
  adds them after v1), so an unannounced change makes the shared EU instance refuse the new build.

## Model and effort for delegated work

Pick by difficulty, not size. If unsure between two rows, use the higher one. When the agent-kit
overlay is attached, its active profile (`.agents/agent-kit/policy/model-routing.json`) names
the concrete models.

| Work | Model and effort |
| --- | --- |
| Code review before merge, complex architecture, hard planning, risky code changes | strongest model, highest reasoning effort |
| Moderately complex implementation | strongest model, high effort |
| Deterministic execution with a known input and output | mid-tier model, high effort |
| Reviews of docs, specs, task text or rule wording | mid-tier model, medium effort |
| Code search and lookups the code index can't answer | smallest model |

## Product rules that keep coming up

- **There is no legacy** (`AGENTS.md` rule 7). Change formats, protocols and contracts in
  place.
- **Clients send an idempotency key; the office mints entity IDs.** A create request carries
  one client-generated idempotency key, its command ID (UUIDv7 is the target format; some
  wire command IDs are still ULIDs, see the parent repo's
  `backlog/docs/organization-data/doc-80 - Organization-Data-06-—-Identity-and-Numbering.md`). The office mints the entity
  ID (task, team, member and so on) and returns it. A repeated key returns the original
  result; a changed payload under the same key is refused as `operation_reused`. Never add a
  client-chosen entity ID for creation. Existing ones are being audited and removed; this
  owner decision supersedes doc-80's "a stable ID supplied by the client makes retries of the
  same creation idempotent" in the parent repo's `backlog/docs/organization-data/`. Full rule:
  [`docs/architecture/identity-and-idempotency.md`](../../docs/architecture/identity-and-idempotency.md).
