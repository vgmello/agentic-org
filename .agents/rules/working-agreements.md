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
  the change introduces.** Everything else (style, nice-to-have, pre-existing issues)
  becomes a follow-up Backlog task.
- **If the review blocks,** fix the blocker and review only that fix. Don't start another
  full review cycle.
- **Implementers don't spawn their own reviewers.** The lead arranges the one review.

## Checks

Follow [testing-policy.md](testing-policy.md) and
[`DEVELOPMENT.md`](../../DEVELOPMENT.md#required-local-checks):

- **Iterating:** run the tests of the code you changed.
- **Before merging:** run the affected crates' tests once, plus workspace Clippy and the
  gates.
- **Never** run the whole test suite per change.
- **CI is deferred** until all v1 features are implemented. GitHub is remote storage, and
  local checks are the gate.

## Shared machines and agents

- **At most two or three agents work at the same time,** and only one heavy `cargo` build
  or test job runs on a machine at once.
- **Stop only processes you started,** by process ID or your own worktree path. Never run
  broad `pkill` patterns.
- **Reuse a few long-lived worktrees.** Clean up a worktree, its branches and its
  temporary files as soon as its work is merged or abandoned. A worktree with uncommitted
  work is archived to a pushed `wip/<name>` branch, never force-removed.
- **Agents report briefly:** a receipt under about 300 words (what changed, check results,
  decisions needed), with full logs written to a file.
- **Agents wait for their own checks** and report once at the end.

## Model and effort for delegated work

Pick by difficulty, not size. If unsure between two rows, use the higher one.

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
  one client-generated UUIDv7 idempotency key, its command ID. The office mints the entity
  ID (task, team, member and so on) and returns it. A repeated key returns the original
  result; a changed payload under the same key is refused as `operation_reused`. Never add a
  client-chosen entity ID for creation. Existing ones are being audited and removed; this
  owner decision supersedes the data contract's older "client-supplied stable ID" wording.
