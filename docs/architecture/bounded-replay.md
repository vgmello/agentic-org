# Bounded organization replay and journal publication

This implements the storage replay and native journal publication part of W08 in
the architecture improvement plan. It is based on `v1` at
`06025589779e50ec2256b817e1d5a2f0598475f4`. The usable outcome is an indexed,
page-limited organization feed and bounded source work per ordinary publication
tick. The remaining W08 work is listed below; this increment does not complete
the whole workstream.

## Organization replay contract

Organization feed positions are **organization generations**, not native journal
ordinals. The organization has one epoch, so the feed, owner chat polling and stored
message and recipient records share the same positions (`snapshot::position`).
Subscription admission refuses a position outside that epoch. Non-owners receive no
organization replay. Other streams can allocate journal entries between two
organization changes, so every organization operation records the generation it
allocates in its receipt, including `organization.apply_replicated_files`.

`OrgChangesAfterRead` reads at most 256 events plus one receipt of lookahead from
one consistent projection snapshot. Its cursor is exclusive. A zero limit returns
an empty page. The lookahead detects duplicate generations at a page boundary
before a sequence-only cursor could skip them. Creation occupies generation one
but is not emitted as a change. Receipts for other streams and rejected
operations do not enter the replay index. Completed organization receipts with
no mapped UI changes still advance the cursor.

The SQLite adapter seeks by generation before collecting rows. Its partial index
covers replay order. `ReplayState` carries the current generation, the safe replay
floor (just below the first retained generation), and creation evidence. A cursor
below the floor, beyond the head, or crossing a missing or duplicate generation
requires a fresh snapshot. A receipt without a valid generation is not indexed;
the generation it would have occupied is a gap. The reader never substitutes a
journal ordinal for a missing generation.

Unsafe replay is a typed `ReplayRequired` result, separate from a storage error.
The office API maps it to `OfficeError::SnapshotRequired`. Subscription admission
validates the maximum delivery page and returns the existing snapshot-required
response. Owner chat polling uses its existing `snapshot_required` flag and can
still return live message and presence results. Real storage failures continue to
propagate as errors. Polling obtains replay validity and the page in the same
read, avoiding a separate check/read race. The owner authorization predicate and
app subscription restrictions are unchanged. The inbox hint needs only fresh
totals, so when its replay crosses unsafe history it recounts once from the head
instead of retrying the same cursor on every tick.

Hydration loads only the teams, members and projects referenced by that page.
Shared snapshot mapping functions preserve wire field behavior. Member hydration
uses the office's effective owner, a targeted HQ lookup, and indexed hire/office
lookups for agent placement. The owner is never inferred. HQ uses the owner bound
at creation. A satellite uses the owner recorded from HQ's `Hello`, which must
carry it; before its first `Hello` a satellite has no owner. Inactive members and
archived teams retain their removal semantics.
First loads (`chat.conversations` in the same read as its data, `inbox.list` before
its sources) return `org_position`. A browser subscription whose organization cursor is
`org:<org_id>:<epoch>:<seq>` from that position replays later changes with no bootstrap
resync; `ready` echoes the cursor. `chat.conversations` and `inbox.list` also return
`messaging_position {incarnation, seq}`, sampled before the read; a messaging cursor
`msg:<org_id>:<incarnation>:<seq>` replays later messages and inbox hints. The in-memory
messaging sequence restarts with each office start under a new incarnation, so a cursor
from another incarnation is lost and gets a messaging resync. A subscriber needs both cursors: an organization cursor
without a messaging one gets a messaging resync, and a messaging cursor beyond the live
head is treated as lost. Only a poll's last messaging frame carries its head. Only a cursorless subscription gets the fresh-start
resync.
The feed and chat poll head use a generation read instead of building a complete
organization snapshot. Explicit snapshot requests still build the full snapshot.

These are row/work bounds for replay, not a byte or latency bound on an individual
entity. The memory test adapter implements the same cursor semantics; the
production SQLite adapter supplies the indexed reads.

## Native journal publication contract

`Journal::after_contiguous_batch` seeks into retained history before cloning a
bounded page. It reads only flushed entries through the requested upper ordinal
and refuses a missing first, intermediate or trailing required entry. Count and
byte limits are nonzero, so a caller cannot accidentally request a non-progressing
zero-sized page.

| Ordinary HQ/satellite publication budget | Value |
| --- | --- |
| Native source entries per call | At most 64 |
| Preferred sum of stored journal frame bytes | 4 MiB |
| Cooperative elapsed-time budget | 10 ms, checked between entries |
| Oversized first-entry exception | One entry alone, within the existing 16 MiB entry cap |

Each call processes at least one available entry. The time budget includes setup
but cannot interrupt a durable publication in progress. One source entry can
produce several bounded wire payloads. Existing persistent sessions invoke the
next tick even when a filtered page publishes zero events; source ordinal
progress, rather than the number of published events, determines catch-up.

Publication remains durable before its consumer watermark advances. Existing
incarnation/ordinal markers make retry safe if publication succeeds but advancing
the consumer fails. A failed page can leave some earlier entries published; retry
uses those markers to avoid duplicate publication.

Snapshot preparation has a different completion requirement: it drains bounded
pages through its **entire fixed materialized boundary** before pairing files
with the replication checkpoint. Existing snapshot and federation locks protect
that pairing. A non-progressing boundary fails instead of producing an incomplete
checkpoint. This preserves consistency but does not bound total snapshot latency
or lock duration.

## Source layout and adapter handoff

| Responsibility | Owning source |
| --- | --- |
| Replay evidence and required read ports | `crates/org-office/src/organization/{replay.rs,ports.rs}` |
| Indexed queries and HQ/placement lookups | `crates/org-office-sqlite/src/organization/replay.rs` |
| Derived receipt columns and indexes | `crates/org-office-sqlite/src/{receipts.rs,schema.rs}` |
| Page validation and targeted hydration | `crates/org-office/src/store/open/messaging_ops/org_feed.rs` |
| Feed and polling recovery adapters | `crates/org-office-server/src/{org_feed.rs,chat_calls/events.rs}` |
| Bounded native journal pages | `crates/org-store/src/journal.rs`, forwarded by Store and OfficeStore |
| Publication budgets and fixed-target snapshot drain | `crates/org-office/src/office/satellite/replication.rs` |
| Satellite publication retry and wait pacing | `crates/org-federation/src/stream/persistent.rs` |

`OrganizationRead` adapters must implement the new replay, HQ and hired-agent
placement reads. The SQLite, memory and erased implementations are
updated together. The unused generic `CoreRead::list_receipts_by_prefix` port and
its implementations are removed. Tests that inspect all receipts use the memory
test adapter's explicit receipt iterator.

The SQLite adapter adds a derived `org_seq` receipt column with a partial replay
index. Write and rebuild paths derive `org_seq` with the same receipt parser. No
crates or application folders are moved, and no dependency or wire schema changes
are required.

## Verification

The regression suites cover memory/SQLite parity, interleaved streams, rejected
receipts, creation, cursor gaps and duplicates (including beyond a short admission
probe), malformed generations, targeted hydration parity, and projection
restart/rebuild. Server tests exercise actual subscription admission and owner
poll handling across a replay gap and fresh-head recovery, and the inbox hint's
single recount from the head across a gap.

The SQLite cost test holds the page at 16 rows while retained organization history
grows from 100 to 1,000 to 10,000 receipts, each interleaved with other-stream and
rejected receipts. It asserts zero full-scan steps, zero sorts, and a bounded VM
instruction count at the beginning, middle and end of history. Separate lookup
tests grow unrelated agents from 10 to 100 to 1,000 and verify stable placement
query work. These are deterministic query-work checks, not wall-clock
or end-to-end network benchmarks.

Journal tests cover entry/byte/ordinal limits, the oversized-entry exception,
flush visibility, retention gaps, filtered-only progress, durable publication
failure, watermark-write failure with duplicate-free retry, and fixed snapshot
boundaries spanning multiple pages. Federation tests drive the persistent
session's outbox pass through a publication failure (the session survives, queued
work is still sent, a wake retries at once) and cover each branch of its
wait choice. Required Rust checks and separate initial
and final local source reviews accompany the PR; their exact results belong in
the delivery evidence.

## Remaining work and integration boundaries

- **Federation transport:** send loops still collect/send their complete pending
  event or work queues. A bounded native publication tick does not bound a network
  send loop. `flush_work_outbox` publishes one native source batch before its
  existing queued-work transport operation. `pull_org_events` likewise serves
  available events after one HQ publication batch. Persistent sessions repeat;
  fixtures that need a complete receiver burst first publish through a captured
  native watermark rather than assuming a single pull finishes native catch-up.
- **Replication persistence (W13):** publication still clones and persists retained
  replication state. One publication can exceed the cooperative time budget.
- **Consumer initialization:** first registration can reconstruct retained native
  history; the ordinary tick bound applies after that initialization.
- **Snapshot scheduling:** snapshot preparation still completes the fixed backlog
  under its existing barriers. Bounded temporary pages do not bound that backlog.
- **Scheduling and other consumers:** both persistent federation loops use their
  short 5 ms wait while confirmed publication work remains behind its durable
  watermark, including filtered-only batches. Idle pacing remains unchanged when
  caught up. A full work outbox is backpressure, not an error: the batch stops
  before the entry that does not fit, and a later tick publishes it after HQ
  acknowledges queued work. Any other work publication error is local: the
  persistent session logs it once to office stderr with its retry delay, keeps
  sending queued work, relays and RPCs, and retries publication with its own
  1 s to 10 s backoff instead of 5 ms pacing, or at once on the next wake (such as
  a local write).
  A transient storage error therefore delays work by about 10 s at most.
  Transport and protocol errors still end the session.
  An entry that can never be published (for example one over the payload limit)
  stalls only work publication, as before this change; quarantining it is a
  follow-up. The one-shot `flush_work_outbox` still returns publication errors.
  The separate messaging relay consumer is unchanged.
- **Retention:** this change detects unsafe retained replay windows. It does not
  introduce receipt deletion or a new time-based retention policy.

The implementation splits replay and journal ownership in separate worktrees,
then integrates their narrow read interfaces. Shared port additions are kept away
from active office-code/hire-request and store-admission changes. UI feature
paths, transport behavior, telemetry (W12), workspace dependencies and deployment
configuration remain outside this increment. Later transport and persistence
increments should reuse the bounded page contract and preserve the same durable
ordering and fixed snapshot boundary.
