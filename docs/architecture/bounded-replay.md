# Bounded organization replay and journal publication

This implements the storage replay and native journal publication part of W08 in
the architecture improvement plan. It is based on `v1` at
`61964777df4da5512365d5bd192f7c41ec012642`. The usable outcome is an indexed,
page-limited organization feed and bounded source work per ordinary publication
tick. The remaining W08 work is listed below; this increment does not complete
the whole workstream.

## Organization replay contract

Organization feed positions are **organization generations**, not native journal
ordinals. The public feed now uses epoch 2: old epoch-1 native and SSE cursors are
refused even when their ordinal happens to equal a valid generation. The browser
gateway preserves both fields and granted chat polling requires an explicit epoch
with a sequence; unversioned requests receive the existing resnapshot flag.
This epoch is independent of federation authority and leaves canonical generations
and checkpoint formats unchanged. Other streams can allocate journal entries between two organization
changes. New `organization.apply_replicated_files` receipts therefore record the
organization generation they allocate. Existing receipt bytes are preserved.

`OrgChangesAfterRead` reads at most 256 events plus one receipt of lookahead from
one consistent projection snapshot. Its cursor is exclusive. A zero limit returns
an empty page. The lookahead detects duplicate generations at a page boundary
before a sequence-only cursor could skip them. Creation occupies generation one
but is not emitted as a change. Receipts for other streams and rejected
operations do not enter the replay index. Completed organization receipts with
no mapped UI changes still advance the cursor.

The SQLite adapter seeks by generation before collecting rows. Its partial
indexes cover replay order, native ordinal order for boundary evidence, and
historical receipts with missing or malformed generations. `ReplayState` carries
the current generation, the safe replay floor, and creation evidence. A cursor
below the floor, beyond the head, or crossing a missing or duplicate generation
requires a fresh snapshot. The reader never substitutes a journal ordinal for a
missing generation.

Unsafe replay is a typed `ReplayRequired` result, separate from a storage error.
The office API maps it to `OfficeError::SnapshotRequired`. Subscription admission
validates the maximum delivery page and returns the existing snapshot-required
response. Owner chat polling uses its existing `snapshot_required` flag and can
still return live message and presence results. Real storage failures continue to
propagate as errors. Polling obtains replay validity and the page in the same
read, avoiding a separate check/read race. The owner authorization predicate and
app subscription restrictions are unchanged.

Hydration loads only the teams, members and projects referenced by that page.
Shared snapshot mapping functions preserve wire field behavior. Member hydration
uses the existing owner resolver, a targeted HQ lookup, at most two active-person
rows for the sole-person fallback, and indexed hire/office lookups for agent
placement. Inactive members and archived teams retain their removal semantics.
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
| Indexed queries and owner/placement lookups | `crates/org-office-sqlite/src/organization/replay.rs` |
| Derived receipt columns and indexes | `crates/org-office-sqlite/src/{receipts.rs,schema.rs}` |
| Page validation and targeted hydration | `crates/org-office/src/store/open/messaging_ops/org_feed.rs` |
| Feed and polling recovery adapters | `crates/org-office-server/src/{org_feed.rs,chat_calls/events.rs}` |
| Bounded native journal pages | `crates/org-store/src/journal.rs`, forwarded by Store and OfficeStore |
| Publication budgets and fixed-target snapshot drain | `crates/org-office/src/office/satellite/replication.rs` |

`OrganizationRead` adapters must implement the new replay, HQ, sole-person and
hired-agent placement reads. The SQLite, memory and erased implementations are
updated together. The unused generic `CoreRead::list_receipts_by_prefix` port and
its implementations are removed. Tests that inspect all receipts use the memory
test adapter's explicit receipt iterator.

SQLite adapter format 4 adds derived projection columns and indexes. The existing
format check rebuilds the projection from canonical files when it opens an older
format; there is no canonical-file migration. Write and rebuild paths derive
replay metadata with the same receipt parser. No crates or application folders
are moved, and no dependency or wire schema changes are required.

## Verification

The regression suites cover memory/SQLite parity, interleaved streams, rejected
receipts, creation, cursor gaps and duplicates (including beyond a short admission
probe), historical missing generations, targeted hydration parity, and projection
restart/rebuild. Server tests exercise actual subscription admission and owner
poll handling for unsafe history and fresh-head recovery.

The SQLite cost test holds the page at 16 rows while retained organization history
grows from 100 to 1,000 to 10,000 receipts, each interleaved with other-stream and
rejected receipts. It asserts zero full-scan steps, zero sorts, and a bounded VM
instruction count at the beginning, middle and end of history. Separate lookup
tests grow unrelated agents from 10 to 100 to 1,000 and verify stable owner and
placement query work. These are deterministic query-work checks, not wall-clock
or end-to-end network benchmarks.

Journal tests cover entry/byte/ordinal limits, the oversized-entry exception,
flush visibility, retention gaps, filtered-only progress, durable publication
failure, watermark-write failure with duplicate-free retry, and fixed snapshot
boundaries spanning multiple pages. Required Rust checks and separate initial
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
  caught up. Native work publication errors propagate to the existing reconnect
  path before transport; the separate messaging relay consumer is unchanged.
- **Retention:** this change detects unsafe retained replay windows. It does not
  introduce receipt deletion or a new time-based retention policy.

The implementation splits replay and journal ownership in separate worktrees,
then integrates their narrow read interfaces. Shared port additions are kept away
from active office-code/hire-request and store-admission changes. UI feature
paths, transport behavior, telemetry (W12), workspace dependencies and deployment
configuration remain outside this increment. Later transport and persistence
increments should reuse the bounded page contract and preserve the same durable
ordering and fixed snapshot boundary.
