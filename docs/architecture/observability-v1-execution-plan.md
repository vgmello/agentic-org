# Observability v1 — execution-ready implementation plan

**Status:** implementation plan, not implemented. **Target:** `vgmello/agentic-org`, integration branch `v1`. **Baseline inspected:** `61964777df4da5512365d5bd192f7c41ec012642`; **GPT-6.2 source re-review:** [v1 `0602558`](https://github.com/vgmello/agentic-org/commit/06025589779e50ec2256b817e1d5a2f0598475f4), 1 December 2026 (18:20 UTC). **Authoritative architecture:** [doc-115](https://github.com/vgmello/agentic-org-project/blob/main/backlog/docs/design/doc-115%20-%20Design-v1-Observability-Architecture-and-Implementation-Plan.md). This document turns that design into implementation batches, file ownership, explicit behavior and verifiable exit gates; doc-115 and the parent data/architecture contracts retain decision authority.

> **One-file handoff.** Start with Batch A, subject to the parent-authority reconciliation gate in §8.1. No telemetry runtime or Host/BFF disk logging was implemented by this document. Batch labels A–E are work-slice labels, not preassigned Backlog task IDs.

## 0. Success contract — what the user actually gets

A healthy self-hosted instance with usable trusted diagnostic storage persists **approved, bounded structured Host and BFF diagnostic events** to rotating local files regardless of telemetry mode or endpoint; Offices retain owner-only rotating files, with legacy free text kept **local-only** until its producers are audited. This is not permission to save arbitrary BFF stderr. Unknown text is drained/discarded with safe counters. Local file persistence is best effort during disk/lease/permission faults, never a business prerequisite. In a degraded diagnostic state use the existing safe stderr fallback and expose loss/status; never write into an unverified directory. The trusted Host owns all managed disk writers; the BFF receives no new filesystem permissions.

If and only if telemetry export is **explicitly enabled** and a valid approved endpoint is configured, selected safe logs, traces and metrics are sent asynchronously through the Host to the configured OpenTelemetry Collector/backend. The mere presence of `OTEL_EXPORTER_OTLP_ENDPOINT` must **not** override `ORG_TELEMETRY_MODE=off`. Enabling export later must not silently upload old files. While an already-enabled destination is temporarily unavailable, its bounded exporter queue may retry for the same destination only. No diagnostic data is ever a prerequisite for business acknowledgements.

A local Collector + Traceway can optionally persist **traces/metrics** alongside logs for developer inspection. Ordinary local log files are **not a substitute for a local traces/metrics database**; absent that viewer, the current bounded Office efficiency snapshot remains available but historical tracing is not promised.

### Explicit operator behavior matrix

| Effective mode | Collector endpoint | Local Host/BFF/Office files | OTel logs/traces/metrics |
| --- | --- | --- | --- |
| `off` (default) | absent | **Yes**, local safe baseline | **No capture/export**, no DNS or local socket probe for an exporter |
| `off` | present | **Yes** | **None**; endpoint alone never enables export |
| `local` | absent/invalid | **Yes** | Not exported; expose `missing_endpoint`/`invalid_endpoint` diagnostics, core service stays up |
| `local` | approved local address | **Yes** | Export approved signals to that local destination |
| `export` | approved HTTPS URL | **Yes** | Export only explicitly selected safe signals to that destination |
| `export` | unreachable | **Yes** | Bounded retry/drop; business operations still succeed |
| Export disabled after being on | any | **Yes** | Host gate immediately closes; no retrospective upload or queue replay to a new URL |

**Meaning of OFF:** disables *optional* OpenTelemetry instrumentation/export and browser diagnostic capture, **not** required local operational logs, security/audit history, accounting or the existing Office metrics view. Show this distinction clearly in HQ settings.

## 1. Code facts and non-negotiable boundaries

| Source on current v1 | Implementation fact / consequence |
| --- | --- |
| `crates/org-host/src/host_log.rs` | Host stderr uses a process-global `OnceLock` writer and a 256-line queue/100 ms caller wait. Keep that writer stderr-only. Initialize an explicitly passed per-Host disk sink after trusted layout and HostLock; see §2.4. |
| `crates/org-host/src/logs.rs` | Existing Office `RotatingLog` writes to `<home>/logs/<handle>.log`, `0600`, `O_NOFOLLOW`, 10 MiB/file and one previous `.log.1`. Reuse/refactor safely; do not move current Office files or break rotation. |
| `crates/org-host/src/web/stderr.rs` | The production BFF reader drains everything but keeps only the first 1,024 bytes for refusal classification and recognizes bounded TLS renewal reasons. **Keep the parser and continuous drain, but persist only strict allowlisted structured diagnostic events**, never an arbitrary raw stderr tee. |
| `crates/org-host/src/web/running.rs`, `web/image.rs` | Host spawns an admitted BFF with a verified image; its stdout is intentionally drained and dropped. Continue to treat stdout as non-diagnostic. File persistence is Host-owned; no changes to admission or trusted child env for Batch A. |
| `apps/agentic-org-web/src/process.rs` and `crates/org-platform/src/confinement/` | BFF has empty env and cannot open files/sockets after confinement. OTel networking and disk IO must remain in the Host. Initialization cannot violate the sandbox's pre-thread fence. |
| `crates/org-office-launch/src/contract/handoff.rs`; `crates/org-host/src/supervisor/channels.rs`; `crates/org-office-server/src/startup.rs` | Prepare an optional telemetry FD in the **authenticated initial handoff** alongside the required Transfer FD; fix the current one-FD `pop()` assumption. The ordinary `TransferRecord` receipt path is security-critical and must not carry optional telemetry. Keep WriterControl as the first required transfer-socket record. See §3.3. |
| `crates/org-host-control/src/web.rs` | BFF handoff has an exact descriptor contract. Both peers and their tests must change together for telemetry capability delivery, after admission/confinement. |
| `crates/org-proto/src/wire.rs`, `crates/org-sync-proto/src/frame.rs` | No current W3C carrier. Add bounded transport context outside domain payload/hash/signature fields, then propagate it through queues, workers and federation. |
| `crates/org-office-sessions/src/telemetry/` | Existing token/duration/sandbox-denial metrics are authoritative product observations. Bridge selected deltas instead of starting a second independent usage accumulator. |
| `apps/agentic-org-web/tests/dependency_closure.rs` | Never link `org-host`, `org-office`, `org-client`, `rusqlite` or network-only exporter features into the BFF. Check release-build Cargo feature unification. |
| `apps/agentic-org-ui/src/lib/platform/http/`; `hooks.client.ts` | Svelte static browser transport is the instrumentation seam; streaming is POST fetch, not EventSource. Errors require sanitized, opt-in capture. |

The full v1 architecture is governed by `AGENTS.md`, `.agents/rules/architecture-and-layout.md`, `.agents/rules/rust-security-and-modularity.md`, the parent `doc-7`, `doc-8` and `doc-65`. All source writers must recheck the then-current `origin/v1` and active workstreams before each batch. Do not invent compatibility shims for an unshipped v1 or weaken security to make telemetry convenient.

## 2. Concrete local disk-logging contract (Batch A)

### 2.1 Storage layout and scope

Use the **already trusted Host home and existing `logs/` directory**, not a new organization business storage root. Proposed additions; confirm with existing instance-home resolution at implementation time:

~~~text
<host-home>/logs/
  host.log
  host.log.1
  web-<instance-id>.log
  web-<instance-id>.log.1
  <existing-office-handle>.log
  <existing-office-handle>.log.1
~~~

Host owns all files and never derives filenames from untrusted requests. Keep existing Office names and paths intact; directory `0700` and files `0600` with safe no-follow/owner/regular-file validation. For a diagnostic-only directory or lease failure, disable managed writes and continue core business if all required secure layout checks passed. Do not ignore a core-home/run/offices/custody admission failure. The exact startup split is in §2.1.1.

**P2 resolution — deterministic, instance-scoped 256 MiB quota.** The existing 10 MiB active + 10 MiB rotated file limit is a **maximum**, not an allocation promised to every Office when many Offices exist. Implement the following exact initial policy (tunable only after measurement):

- **Reservations:** Host 20 MiB (10 active + 10 `.log.1`), BFF 20 MiB (10 + 10), all Offices together 216 MiB. Noisy Office output cannot consume Host/BFF reserves. Budget charges actual on-disk active and rotated diagnostic-file sizes, not queue estimates. No audit/accounting/journal/organization data or unknown files count as reclaimable diagnostics.
- **Office allocation:** count N **known retained Office log sources**, including stopped Offices whose files are retained. For each, `allowance = min(20 MiB, floor(216 MiB / max(1,N)))` total, divided between active and `.log.1`. At N=50, each source is limited to about **4.32 MiB total**, roughly 2.16 MiB per file. If a share is smaller than the minimum safe event, count/drop new records rather than exceed the pool.
- **Single coordinator:** the trusted per-instance Host owns quota accounting for its own typed events, the BFF sink and Host-owned Office stderr writers. Reserve bytes **before appending/rotating** under a short quota lock, with separate per-file writer locks; never hold business, writer-custody, session or journal locks during file I/O. Reconcile actual sizes after failures. Capture per-source written/dropped bytes, full quota refusals, rotations and last successful write.
- **Reclamation:** delete/reclaim only the **oldest verified `.log.1` of that source** first, then safely rotate/truncate **that source's** active diagnostic file under its exclusive writer lock if its allowance shrinks. Keep a valid active filename, retain newest complete records where feasible, and never unlink an open current log or evict another source's current file to satisfy one noisy producer. When no safe room remains, drop new diagnostic writes and keep application work available.
- **Startup reconstruction:** after the Host lock, enumerate only allowlisted managed log basenames via owner-checked, `O_NOFOLLOW` regular-file handles. Include previously stopped/retained Offices. Calculate actual on-disk usage and reconcile valid pre-upgrade oversized rotations/active logs **before permitting new diagnostic appends**. If an unknown/foreign-owner/symlink file or permissions prevent safe reconciliation, leave it untouched, expose `quota_unenforced`/`over_budget` through safe local stderr/status, refuse additional managed diagnostic appends until repaired, and do **not** claim the physical cap is already enforced. Never delete or truncate another instance's files.
- **Fairness/retention:** recalculate shares when the retained Office set changes, but retain stopped Office logs until their defined diagnostic-retention cleanup authorizes removal. Support bundles do not bypass the budget; do not silently prefer recently active Offices or erase their peers' current files.

Test N=1, 50 and 1,000, oversize logs from older versions, symlinks, unknown names, disk-full/EACCES, a fast writer starving slow peers, process restarts and quota changes with simultaneous active writes. This is a proposed local-log retention policy, **not an implemented feature**.

Persistence here means **survives an ordinary process restart**, not synchronous fsync before every business acknowledgement. The disk logger must never lengthen business/shutdown deadlines. Separate business audit durability remains unchanged.

### 2.1.1 Separate mandatory secure layout from optional diagnostic storage (P2)

Current source creates `logs` twice on the startup path: registered `Instance::prepare_layout()` in `crates/org-host/src/instance/registry/instance_folder.rs` (owner-verified `office-state/logs` child), then `Layout::prepare()` in `crates/org-host/src/home.rs`, before `Host::start_with()` constructs the sink. Both currently propagate failures. Making only `LocalDiagnosticSink::open` nonfatal cannot satisfy the startup contract.

Separate these concerns at both entry points. Keep the existing owner, symlink, permissions, identity and custody checks for the **required** instance root, office-state, run/socket tree, offices, agents and protected data. Keep fail-closed core admission and acquire the existing HostLock. Remove diagnostic directory creation/validation from the mandatory layout steps; derive only its fixed relative name. Once trusted core layout and HostLock are established, acquire the diagnostic writer lease in §2.4.1 and open/create `logs` through the same trusted directory/descriptor-safe filesystem boundary. Do not weaken path validation or change required data-directory admission merely to allow diagnostics.

| Condition | Required behavior |
| --- | --- |
| Unsafe/missing mandatory core path, custody or identity | Existing fail-closed startup behavior |
| Diagnostic-only `logs` path missing | Create owner-only if safe after lease; creation failure becomes diagnostics unavailable |
| Diagnostic-only ENOSPC, EACCES, wrong owner, symlink, non-directory or failed secure open | Refuse that diagnostic destination; no follow, chmod, replacement or deletion of unsafe objects; disable **all** managed log-file writers for that instance, preserve safe stderr and drain children; core can start if required security checks passed |
| Diagnostic writer lease held by previous generation | Do not open, create, append, scan for quota, or rotate managed files; report `writer_busy`; continue business |

Apply this to registered **and** unregistered starts and any setup/foreground/prepared path that calls these layout routines. A diagnostic path returned for display is not permission to open it. Separate core-ready from diagnostic-ready status and test unsafe required paths still refuse, while cold-start diagnostic-only ENOSPC/EACCES/symlinks and missing logs leave core service available. If a parent security contract expressly makes a diagnostic directory mandatory, resolve that contract via the owning design/ADR before changing it; do not silently downgrade an invariant.

### 2.2 Event format and privacy

Write bounded, newline-delimited structured records (JSONL) for new approved events. Minimum fields:

~~~json
{"time":"2026-12-01T00:00:00Z","level":"ERROR","service":"agentic-org-web","instance_id":"<opaque>","event":"http.request.failed","code":"unexpected_error","error_id":"<opaque>","trace_id":"<optional>","span_id":"<optional>","process_generation":7,"message":"Request failed"}
~~~

Use fixed event names and approved message templates. Optional Office ID, release ID, duration and normalized status are permitted when vetted. **Never** emit raw prompt/tool content, request/response bodies, auth headers/proofs, cookies, env, SQL parameters, arbitrary URLs, employee names or untrusted exception messages. Apply strict allowlisting and then `org-redact` before queuing any record. Bound each local record (initial proposal: 16 KiB, rejecting/shortening oversize attributes) and escape control characters/newlines.

**P1 resolution — never persist arbitrary BFF stderr.** The Host must drain BFF stderr to EOF while retaining the original first 1,024 bytes for confinement/refusal parsing. It must NOT copy unknown free-text stderr, substrings or hashes to new managed files or OTLP. Unknown lines are dropped with bounded counters for discarded records, bytes and reason; no raw content survives in the managed sink.

Add a BFF-owned `diagnostic.v1` emitter using a fixed prefix, strict version and bounded (initial cap 4 KiB) JSON schema: allow only enumerated event codes, severities, vetted reason enums, safe numeric durations/statuses and opaque IDs. No unbounded message/details, exception, SQL, stack, prompt, path, credential or unknown keys. Host validates length before allocation, rejects malformed/unknown UTF-8/control text, and rebuilds each persisted line from Host-owned fixed message templates and admitted process identity. Existing refusal/TLS recognition stays untouched, but only vetted fixed reason/status goes to the new structured file.

`org_redact` remains defense in depth after structural allowlisting, never proof that unknown secrets are removed. A new arbitrary secret with no recognizable prefix must not be persisted even in debug mode. To preserve useful post-start failures, migrate key BFF runtime error call sites to the fixed emitter instead of persisting arbitrary stderr. Existing service-manager capture of stderr is a separate deployment privacy limitation.

Host `host_log::log(&str)` and the existing Office stderr writer can carry legacy dynamic text. Do NOT automatically tee their raw strings into new structured files or OTLP. Batch A adds a typed Host event path for approved critical events; existing Office raw logs remain owner-only and strictly local-only until emitter-by-emitter audit/migration. Test duplicate prevention, privacy sentinels, late (>1 KiB) approved BFF events and unchanged legacy refusal classification.

### 2.3 I/O mechanics and failure policy

- Keep the first 1 KiB BFF startup/refusal prefix unchanged. Feed subsequent stderr into a **strict allowlisted bounded decoder**, never a raw disk tee; drop unknown content with safe counters. The pipe reader must not wait on disk I/O.
- Host, BFF and Office diagnostic producers and pipe drains have independent bounded non-waiting enqueue paths; only disk-writer workers may do file I/O or wait on file/quota locks. See §2.3.1.
- Typed approved Host events go through the **instance-scoped** managed file sink; the original process-global free-text logger remains a separate stderr fallback. Office legacy stderr files remain local-only. Avoid duplicate structured events from stderr and the OTel bridge.
- Explicit process generation and service IDs prevent a BFF restart from overwriting/misattributing another generation's logs.
- Rotation, disk-full, EACCES, long/binary lines, truncated UTF-8, symlinks, a slow filesystem, and a hung stderr consumer are all tested without service deadlock.
- Log timestamps/severity/error codes are usable without an OTLP Collector. Outages and restarts do not require a collector, Traceway credentials or even a configured endpoint.

### 2.3.1 Isolate every child stderr pipe drain (P1)

Source evidence: `crates/org-host/src/supervisor/child.rs::copy_stderr()` currently calls `lock(log).write(...)` directly inside the pipe-reader loop. `RotatingLog::write` performs synchronous file open, write and rotation. `supervisor/mod.rs::log_for()` shares a mutex-protected writer across Office generations. Preserving the legacy file path/format must **not** preserve this blocking implementation. Batch A owns these source files, including their create/start/join/discard callers.

Replace direct reader-to-file writes with a bounded per-source ingress and per-instance aggregate memory budget. Initial proposal: 256 KiB queued bytes and at most 256 records/chunks per source, 8 MiB total queued bytes per instance; cap every record/chunk before copying. Use a non-waiting enqueue (try-send/try-lock or equivalently proven wait-free-with-respect-to-I/O mechanism); saturation or disabled sink drops/counts only diagnostic data. Bound per-source queue bytes, total bytes, worker count and active source state; reclaim idle drained entries. Use a bounded disk-writer pool with fair scheduling; a permanently stalled source must not allocate unbounded replacement workers. One source writer at a time owns its file/rotation state and lease. A stalled pool can lose diagnostics, never block the child. These starting budgets require load testing, not a new unbounded thread per Office.

Office legacy stderr remains a byte-oriented local-only stream; new Host/BFF approved JSONL writers preserve complete record boundaries and reject overlong records before queueing. A reader must not wait on disk, quota scanning, rotation, remote exporters or a synchronous fallback logger. The BFF keeps the independent 1 KiB refusal parser and TLS-renewal recognition; move any synchronous logging of renewal reasons out of the reader path into an isolated bounded diagnostic lane while preserving the existing coalesced control notification/retry semantics. A diagnostic queue failure must not discard a required TLS renewal notification. Keep business/control receipts entirely separate.

Fault test with an injectable writer stalled indefinitely, disk/quota lock contention, and a real Office and BFF emitting more than pipe capacity concurrently with authorized RPC/agent work and TLS renewal. Readers continue draining, bounded queues drop/count, normal work and the existing shutdown deadline remain responsive. Repeat with OFF, no endpoint, full disk, and multiple Office generations. No test may satisfy this by disabling the child emission.

### 2.4 P1 resolution — per-Host disk sink, never process-global routing

`crates/org-host/src/host_log.rs::writer()` currently uses a process-global `OnceLock` initialized at the first log. `Layout.logs` and instance identity are established later in `crates/org-host/src/host.rs::Host::start_with()`. **Never set a file path on that static writer**, or the first Host/test instance may capture other instances' log records.

1. **Bootstrap:** retain the current `host_log::log()` process-global **stderr-only** fallback with its 100 ms maximum caller wait. Early errors before the trusted layout/lock never attempt to write an unverified file.
2. **Initialize:** after mandatory trusted layout checks and successful `HostLock::acquire()`, obtain the separate diagnostics writer lease (§2.4.1), then validate/open/create the optional logs directory. Construct the per-Host `Arc<LocalDiagnosticSink>` bound immutably to `(verified Layout.logs directory handle, instance identity, Host generation, lease, quota coordinator)`. No writer opens files unless that lease is held. A diagnostic-only failure keeps stderr and core service available; existing core security refusal remains unchanged.
3. **Explicit ownership:** thread that Arc to approved Host lifecycle/error emitters, `web/image.rs::Configuration`, the BFF stderr reader and Host-owned Office log readers. No mutable global file sink, first-instance cache or thread-local routing. Untrusted BFF stdout/stderr may not choose a destination. New BFF generations append safely to their parent instance's log with verified generation metadata.
4. **Lifecycle:** at stop, revoke new intake and apply the existing absolute graceful deadline. Drop/count remaining queued records rather than extending it. Do not assume a blocking file syscall can be cancelled by dropping an Arc or timing out a join. An in-flight writer retains the independent lease until it actually closes its files and stops (§2.4.1). Fatal security exits never flush.

**Verification:** use two different temporary Host roots sequentially **and concurrently in the same process**; log before HostLock, on startup failure, after successful admission, across BFF restart and after Host drop. Verify no cross-instance records, correct `0700` directory/`0600` files, safe fallback, and no global `OnceLock` carrying a prior file path. Authorized settings may display sink health/drop counts, but must not disclose raw paths to unauthorized browser callers.

### 2.4.1 Fence old writers across same-home restart (P1)

`crates/org-host/src/host.rs::Host::stop()` intentionally releases HostLock after bounded waits, including cases where a thread did not finish. An old writer with an open FD may resume later. In addition to per-instance routing, enforce a **separate diagnostic-writer ownership lease** for each verified office-state root; HostLock alone is not the lifetime fence.

Use one stable, owner-only lock file (proposed `diagnostics.lock`) in the trusted **core** office-state root, not in the optional logs directory. Open/create it with descriptor-safe no-follow and owner/regular-file validation; reject suspicious hard-linked/nonregular lock objects, never unlink or replace the lock inode, mark close-on-exec. Use the existing platform advisory exclusive-lock mechanism with a nonblocking try-acquire; test contention for independent file opens in the same process and across processes on macOS and Linux. Use a process-local ownership check as needed in addition to the OS lock, not instead of it. Do not create a second mandatory HostLock.

Every file writer (including legacy Office streams), rotation, reclamation and quota reconstruction must own the same lease through an immutable handle and a diagnostic generation. One coordinator controls file ownership. Acquire only after HostLock; never wait for the lease under a business lock. No writer task may exist outside the lease. A worker holds its lease through its **last in-flight filesystem operation**, file closure and thread completion. Revoke intake on shutdown, discard queued work, and recheck cancellation before subsequent writes/rotation; do not promise to undo an already-running write. If a worker misses the existing stop deadline, let Host shutdown complete without an unbounded join, but the worker's ownership handle **retains the lock**. No late rotation/append by an old generation is permitted after the replacement has acquired ownership.

A replacement Host on the same home may serve business immediately. Until it can acquire the lease, it reports `writer_busy`/diagnostics unavailable, continues safe stderr and drains child pipes without disk writes. It must not enumerate/repair quota or open any managed log file for append/truncate/rotation. Retry acquisition with bounded, cancelable backoff outside business paths; once the lease is acquired, validate directory, reconstruct quota from real sizes and install a fresh sink/generation atomically. Do not replay old queued diagnostics. At process exit the OS closes FDs and releases locks; after a crash reconstruct before new writes. A stuck writer must not cause repeated uncontrolled worker creation.

**Mandatory regression:** hold a real/injected old writer inside write/rotation beyond Host shutdown, start a replacement Host at the **same root** in the same process and in a separate process, prove replacement RPC works but managed writes/quota mutation are refused while the old lease is held. Release the old syscall, confirm old writer stops/releases lease and a new generation acquires, reconciles and rotates correctly. Also test normal stop, crash, lock symlink/owner mismatch, and two distinct instances. This is the ownership proof missing from distinct-root tests.

### 2.5 Batch A acceptance demonstration

1. With **no OTel endpoint**, run a real Host and confined BFF in a temporary instance. Emit a typed Host error, typed BFF startup event and **more than 1 KiB of approved BFF runtime `diagnostic.v1` events**. Restart both; assert these approved events survive in the proper files, without confusing the existing 1 KiB refusal parser.
2. Send **novel arbitrary secrets** (without known token prefixes), prompt text, raw exceptions, invalid UTF-8, nested unknown JSON fields, binary content and long lines through the same BFF stderr pipe. None of their content or raw hashes may appear in newly managed files or OTLP; bounded safe discard counters must appear. Confirm the stderr reader still drains to EOF and existing Office legacy logs stay local-only.
3. Write >20 MiB per source. Exercise N=1, 50 and 1,000 retained Office logs, fair-share recalculation, 20/20/216 MiB reservations, rotation, quota-drop accounting, fast/slow concurrent writers, and startup reconciliation of valid oversized previous-version logs. Unknown files, symlinks, foreign ownership and unsafe over-budget files must not be deleted; report `quota_unenforced` truthfully.
4. Test two distinct temporary Host roots sequentially **and concurrently in one process**, and the same-root restart/old writer still in syscall regression in §2.4.1; demonstrate no cross-instance or cross-generation file mutation.
5. Cold-start diagnostic-only ENOSPC/EACCES/unsafe log path (§2.1.1), plus a blocked disk writer, quota contention and real Office/BFF output beyond pipe capacity (§2.3.1). Normal authorized requests, agent messages, TLS renewal and existing clean/fatal shutdown deadlines still hold; required core layout/custody admission still fails closed.
6. Verify existing confinement/refusal classification, TLS-renewal recognition, owner-only permissions/no-follow checks, the 100 ms Host stderr wait bound, current Office log tests and unchanged Agent OS stdout.
7. With network access monitored, confirm **no diagnostic export, DNS or implicit localhost collector attempt** under `off`.

## 3. Signal/transport contracts fixed before cross-service changes

### 3.1 Signal types and how they move

~~~mermaid
flowchart TD
    UI[Browser] -->|same-origin opt-in events| BFF[Confined Web BFF]
    BFF -->|admitted bounded telemetry FD| Host[Trusted Host relay]
    Office[Office and Agent runtime adapters] -->|admitted bounded telemetry FD| Host
    Host --> Disk[Always-on rotating local diagnostics]
    Host --> Gate{Explicit export enabled and endpoint valid?}
    Gate -->|no| Drop[No network export]
    Gate -->|yes| Collector[Optional OTLP Collector]
    Collector --> Viewer[Traceway or customer backend]
~~~

**Important:** Host local-file writes do not depend on `Gate`. The diagram represents only approved structured events, **not an opaque stderr mirror**. Unknown BFF stderr is drained/discarded with safe counters, and existing Office raw stderr remains in restricted local legacy files; neither is auto-exported. Raw stdout and business data do not enter this pipeline.

- **Logs:** structured approved `tracing` events through `opentelemetry-appender-tracing::OpenTelemetryTracingBridge` into `SdkLoggerProvider`. This bridge does **not** export spans.
- **Traces:** choose direct OTel span API behind a minimal facade. If using `tracing::span!`, add/test the separate `tracing-opentelemetry` bridge; never double-export.
- **Metrics:** independent `SdkMeterProvider` instruments, counters and histograms unaffected by trace sampling. Custom IPC `PushMetricExporter` selects delta temporality at the **producer**, not by simply setting an env var in Host.
- **Context:** install W3C `TraceContextPropagator` explicitly, copy context at thread/task enqueue, use poll-scoped context for async, never keep thread-local attach guards across `await`.
- **Export:** fixed `service.name`/version/process-generation/Office resource fields; permitted IDs on logs/traces, **no high-cardinality IDs** on metric labels. Host's authenticated admission overrides producer-supplied identity and destination.
- **Producer IPC:** bounded OTLP data through a dedicated **optional authenticated launch-time FD**, not a business channel or critical transfer receipt. No network client or filesystem writes enter BFF/Office SDK adapters; trusted Host owns OTLP/HTTP egress. See §3.3.
- **Office/federation/queues:** add optional, size-checked context to appropriate **transport** envelopes, never journaled business payloads, mailbox meta or signed digest fields. Keep retry causality via bounded links and fresh execution spans.
- **Errors:** one stable, sanitized OTLP exception log event even if the span was sampled out; group duplicate error types in Traceway while each occurrence has its own error ID.

### 3.2 Config resolution

New proposed configuration (must be implemented; not supported today):

~~~dotenv
ORG_TELEMETRY_MODE=off           # off | local | export; default off
ORG_LOG_LEVEL=info               # application-level local log filter, independent of export
# Optional, effective only in local/export mode:
OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
OTEL_EXPORTER_OTLP_METRICS_TEMPORALITY_PREFERENCE=delta
~~~

No endpoint or invalid endpoint = **no exporter**, with clear status; not a startup failure. Never default an absent URL to an SDK's loopback endpoint. No supplier-controlled cloud endpoints by default. Local diagnostic files remain on in every mode.

Precedence: administrator kill switch > deployment constraints > explicit service/environment overrides > persisted HQ admin settings > off defaults. Browser/Office/Agent environments receive only a validated **nonsecret policy snapshot**. Collector credentials stay in host protected custody or in the Collector's own secret store, never in the browser or a generic setting.

Changing the desired destination may be live at the trusted Host; do not restart running agents for an exporter-only change. Each producer reports applied revision or `restart_required`. An emergency stop revokes the active capture/export epoch **before** waiting for producer updates. An externally administered Collector can still flush data it previously accepted: disclose that limit instead of promising remote purge. Never replay a prior destination's queued data to a new URL. §3.2.1 is the required capture-time policy-fencing contract, starting in Batch B rather than deferring it to the UI.

### 3.2.1 Capture-time policy epochs and queued-data revocation (P1)

An applied settings revision alone is insufficient: a buffered span/log/metric or unread IPC frame may arrive after off→on or destination A→B. Enforce a **Host-issued, nonsecret capture epoch**, unique across Host restarts (boot nonce plus monotonically increasing applied sequence, or equivalent unpredictable identity), bound to the immutable approved destination identity, consent/signal selection, sampling and credential generation. Do not encode credentials in the epoch. A desired UI revision is not itself export permission.

State machine: `Off(epoch revoked) -> Prepared(new immutable policy/exporter) -> Active(epoch)`, with an explicit atomic revoke transition for disable/expiry/destination or signal policy/credential change. No configured endpoint or invalid candidate means no active exporter. Under the Host's single short policy/egress gate: invalidate the old epoch and stop its queue admission/retry scheduling, atomically make old queues inaccessible to the next exporter, cancel in-flight sends where possible, and discard old destination buffers; activate a validated new exporter only with a fresh epoch. An old queue is permanently bound to its old exporter/destination; never repurpose it. Check the epoch again at dispatch and register a cancellable **in-flight send ticket under the same gate** before network work is admitted. No new send may be admitted after revocation. Do not hold the gate during network or disk I/O; cancel previously admitted work where possible, report it as draining/in-flight until it ends, and acknowledge that already admitted or accepted bytes may still complete or flush at an external Collector. Do not claim to recall bytes or promise instantaneous transport cancellation.

**Producer capture binding:** attach the epoch when the event is captured, not when it reaches the exporter. Create per-epoch SDK processors/providers and bounded queues (or prove an equivalent immutable capture binding). A span retains its start epoch when it ends later; old log records, delayed spans, retained SDK batches, retry buffers and unread IPC frames retain their original epoch. Stop old providers/queues with **discard** semantics; no flush to a replacement destination. Reset metric readers/aggregations for the new epoch, preserve resource/start-time/temporality correctness, and do not emit previous-epoch cumulative totals or intervals as new observations. Local operational files and existing accounting remain independent of this gate. No endpoint means no optional collection queue accumulating for a future endpoint.

**Optional data channel:** define a small versioned, length-bounded two-way telemetry-only framing contract in Batch B: Host sends nonsecret effective policy+epoch; producer applies it and acknowledges epoch asynchronously on that dedicated channel; producer data frames carry their **capture** epoch plus signal and bounded OTLP payload. No arbitrary commands, endpoint URL/credential, grant, business receipt, or mandatory control messages. Bound independent policy/data queues, avoid a data flood blocking policy delivery, and close/disable the optional channel on malformed frames or transition timeout. Host derives producer identity from admitted capability/generation; accepts records only when the sender is live, its applied epoch is acknowledged and matches active policy, signal enabled and policy not expired. Late/wrong/missing/unknown-epoch data is discarded, never retagged by Host. No ACK required on business paths. An absent/dead optional FD is `restart_required` for later capture; turning export off never waits for a producer.

Browser policy is the authorized same-origin effective snapshot: bind the page adapter/its queue to the received epoch and current authenticated session/organization, discard and rebuild on transition/logout, carry the original epoch at browser capture and validate it at BFF ingress and Host. The BFF must never restamp older browser batches to a fresh epoch. Untrusted browser/child fields cannot authorize export or increase sampling. This is a cooperative-source provenance contract plus Host fail-closed gate, not a claim that a malicious producer can be trusted to assert arbitrary data.

**Required deterministic tests:** A→off→A; A→B; signal off/on; credential change; lease expiry; stale desired revision; stalled SDK/child/browser, delayed span end, unread IPC frame and metric collection across transition; old-epoch batch delivered after re-enable; Host crash/restart. Assert old events/metrics do not reach the new epoch's destination even when the new receiver is healthy, and local approved log files remain available. Record separately already in-flight/accepted external Collector data. Implement and test Host epoch+queue isolation in B, Office producer binding in C, BFF/browser binding in D, and HQ revision/revocation controls in E.

### 3.3 P1 resolution — independent Office telemetry data FD at verified startup

**Chosen transport:** do not call `Endpoint::ordinary_channel()` or `Endpoint::transfer_descriptor()` to offer telemetry: send/receipt errors on those security-critical paths may fail the endpoint, and bad transfers can terminate the Office. Instead allocate an optional separate `UnixStream::pair()` *before* the existing authenticated Office startup handoff; include the Office side as a second descriptor in the already-verified initial handoff. This changes neither ordinary `MAX_CHANNELS` nor the lifetime/writer-control streams.

1. Modify `crates/org-office-launch/src/contract/handoff.rs` on both peers to allow exactly `fds:["transfer"]` when disabled/unavailable or `fds:["transfer","telemetry"]` when enabled; `Discard` remains `[]`. Add `HandoffFd::Telemetry`, update `encode_{create,start,join}_handoff`, enforce the exact list/order/count, reject duplicates/unknown descriptors and retain the current strict launch version/security checks.
2. In `crates/org-host/src/supervisor/channels.rs`, first reserve **all mandatory launch descriptors and resources** (§3.3.1), including the currently later WriterControl pair and retained control/lifetime descriptors; only then preflight/create the optional socketpair, **before** sending any header. Optional allocation/headroom failure means omit telemetry and use the exact one-FD launch. The extra FD travels in the same authenticated initial `sendmsg` as required transfer FD, not over the later transfer datagram socket.
3. In `crates/org-office-server/src/startup.rs`, replace the current `fds.pop()` assumption with descriptor-index mapping: the *first* FD is always Transfer and the *second*, if named, is Telemetry. Preserve socket/CLOEXEC checks and the mandatory first `WriterControl` record **on the transfer socket**. Do not initialize optional processors until writer custody/startup fences have succeeded.
4. Bind the Host reader to verified process identity, instance, Office, release and generation. The dedicated optional FD carries only the bounded telemetry policy/epoch frames and data frames defined in §3.2.1, with no business authority or credentials. Close it at generation end.

| Failure | Required outcome |
| --- | --- |
| Telemetry pair allocation fails before handoff | Omit optional FD; normal Office startup proceeds, report `telemetry_unavailable` |
| Optional data queue overflows, reader closes, telemetry frame malformed, backend unavailable | Disable/drop/count **telemetry only**; no Office restart, no business lock or `Endpoint::fail()` |
| Mandatory handoff FD list/count/peer verification, `WriterControl`, or shared lifetime/transfer channel is invalid | Preserve existing **security-fatal** behavior; never reinterpret corruption as optional |
| Kernel failure sending the **combined mandatory startup handoff** | Startup still fails closed. Preflight omission limits the extra risk; do not claim a broken mandatory secure send is recoverable. |

If an Office starts with one FD under `off`, enabling **source capture** later can report `restart_required`, without automatically interrupting an agent. Host destination changes can be live; disable immediately gates Host export. Batch C must test one/two-FD launch, failed allocation fallback, wrong order/count, macOS close-on-exec fencing, no channel-budget impact, mandatory WriterControl first, and telemetry EOF/overflow without killing an already-admitted Office. No second unauthenticated listener or alternative secrets bootstrap is permitted.

### 3.3.1 Mandatory resources first, including the receiver (P1)

Current `Broker::accept()` allocates the **required WriterControl socketpair after** `handoff()`; `handoff()` also clones the required control/lifetime stream after sending. An optional socketpair can succeed first under FD pressure and starve these required operations. Optional failure isolation must begin before the secure launch header is committed.

Refactor launch preparation into an ownership bundle for required resources. Before optional allocation, allocate the required transfer datagram pair, WriterControl stream pair (still deliver it **first** on transfer socket after normal handoff), retained control/lifetime clones and any other required launch/receive handles and reservations. Keep existing admission checks, SPAWN_LOCK and close-on-exec fences. Reserve/setup required worker/service start capacity before attempting optional telemetry resources; do not start optional workers ahead of required startup. Bound optional resource usage per host and per child. Verify receiver-side FD capacity/headroom for the complete declared descriptor list **and subsequent mandatory WriterControl/startup descriptors** using the trusted platform startup resource checks; if safe headroom cannot be established or reserve is unavailable, omit telemetry. Do not trust a raw child field as proof. Reserve optional resources only with explicit remaining budget, never at the expense of mandatory resources.

After sending the authenticated header/FD marker, a count/order/ancillary/mandatory receipt error remains security-fatal; never retry an already-transmitted malformed handoff or fall back by accepting fewer named FDs. This is not an absolute guarantee under arbitrary OS-wide exhaustion or a failure of a combined secure send. The achievable invariant is **optional allocation does not take required reserved capacity**, and optional data-plane faults after admission do not kill business work.

Apply the same rule to the BFF: required transfer socket and browser listener, control clones and mandatory receive/serve headroom first. Explicitly version the current strict descriptor contract to accept exactly `["transfer","listener"]` or `["transfer","listener","telemetry"]` according to the authenticated handoff's declared capability; map by role, preserve existing verification/ACK and post-confinement startup. No extra listener, env propagation, or later fatal transfer offer. Use the early feasibility fixture in B to prove these exact variants and the selected SDK; complete production browser instrumentation in D.

Fault-inject allocation failure at every required and optional step; drive host and child FD limits to a state where required-only launch succeeds but optional launch would exhaust its reserve. Prove the optional FD is omitted and required startup succeeds, no business quota is consumed, no FD leaks on abort and failure of the **required** secure handoff still refuses. Run real macOS/Linux admission/receive tests, including wrong descriptor permutations and missing optional-vs-missing required FDs.

## 4. Delivery as five useful integration PRs

Start each work branch from current `origin/v1`, use one writer per file, merge into `v1` only after prescribed checks and fresh review. Coordinate shared protocol edits with active backend/UI leads. **Do not start all five PRs concurrently**: contract/order dependencies below are real. No PR needs to land on `main`.

### Batch A — Host, BFF and Office local persistent diagnostics

**Value shipped:** Even without Docker, collector, endpoint or UI settings, operators can troubleshoot locally and after a restart.

**Owned source seams:**
- `crates/org-host/src/logs.rs` — owner-verified record/chunk rotation, single per-instance 20/20/216 MiB quota coordinator, bounded queues/writer pool, independent diagnostic lease and restart accounting; preserve legacy Office paths.
- `crates/org-host/src/host_log.rs` — retain the global stderr-only fallback and add typed approved event emission to an explicitly passed per-Host disk sink.
- `crates/org-host/src/web/stderr.rs` — preserve exact refusal/TLS recognition, strictly parse `diagnostic.v1`, non-waiting enqueue to bounded disk lane, count/drop unknown text, separate renewal control from log emission.
- `crates/org-host/src/supervisor/child.rs::copy_stderr`, `supervisor/mod.rs::log_for` and create/start/join/discard callers — remove synchronous pipe-reader file writes; bounded non-waiting ingress and lease-owned writer lifecycle for **every** Office stderr stream.
- `crates/org-host/src/web/running.rs`, `web/image.rs`, `web/mod.rs` — pass an immutable Arc of trusted per-Host sink and verified child generation, never a path from stderr.
- `crates/org-host/src/instance/registry/instance_folder.rs`, `home.rs`, `host.rs` and applicable setup/prepared starts/tests — separate required layout from diagnostic-only open, obtain the independent lease after HostLock, retain it through actual writer completion, keep early stderr fallback, and migrate selected BFF lifecycle/error emitters.
- `docs/observability.md` — initially document local log locations, permissions, rotation and retrieval.

**Implementation sequence:** (1) lock schema, startup/lease and pipe-drain fault tests; (2) split mandatory layout from optional log storage and implement generation-fenced lease; (3) implement bounded non-waiting ingress, file workers, rotation and quota; (4) wire typed Host sink and safe BFF emitters/drain; (5) migrate **Office pipe readers** to the independent writer lane while keeping legacy local-only paths; (6) test same-root restart, blocked writer, distinct instances and cold-start failure. No OTel crates in Batch A.

**Must pass:** §2.5 and §§2.1.1/2.3.1/2.4.1: unknown-secret rejection; late safe BFF events; bounded drains under blocked disk for Office and BFF; same-root old-writer fencing; optional log-directory startup failure with core security preserved; fair share; zero diagnostic egress when off. No BFF filesystem permission increase.

### Batch B — Real Host logs, spans and metrics into local Collector/Traceway

**Value shipped:** Host produces a real log + trace + metric visible in a local viewer; disabled installs work exactly as in Batch A.

**Owned seams:**
- New `crates/org-observability/` facade: approved event catalogue, context, metric constants, no-op behavior.
- New `crates/org-observability-otel/`: SDK/bridge and bounded IPC support; **no network exporter or host dependency**.
- `crates/org-host/src/observability/` and Host composition: policy, Host-only HTTP OTLP exporter, lifecycle/drop metrics and disabled no-network path.
- Root `Cargo.toml`/`Cargo.lock` and relevant architecture checks. Validate combined Cargo feature graph.
- A small real BFF post-confinement feasibility fixture using `org-platform/src/confinement/`, `org-host-control/src/web.rs`, `org-host/src/web/running.rs`, `apps/agentic-org-web/src/process.rs` and the existing real-process/admission tests. Own the initial capability seam in B; hand it off to D after the fixture passes. No full browser telemetry feature yet.
- New `deploy/observability/`: pinned, opt-in Collector and Traceway DuckDB profile with real ingestion/retention checks. No untested YAML marked production-ready.

**Implementation sequence:** (1) prove all three signals with an in-memory sink; (2) **before freezing SDK/IPC APIs**, prove one log, one trace and one metric through the actual admitted BFF telemetry-only FD under real Linux seccomp/Landlock and macOS Seatbelt, with explicit resources/timers/randomness and no forbidden calls or SDK networking; test two/three-FD mandatory-first handoff. If this fails, use a small safe event/metric/span adapter and Host SDK translation; do not weaken confinement. (3) Implement Host-owned epoch gating and bounded exporter in §3.2.1; (4) off/local/export env policy; (5) pinned Collector/Traceway; (6) real signal and privacy/temporality tests; (7) outages, late epoch batches, restarts and no-egress. Freeze reviewed SDK contracts only after the feasibility gate.

**Must pass:** a real Host log, trace, counter/histogram in Traceway; early **real confined BFF** all-three-signal fixture on Linux and macOS and reviewed combined dependency/feature graph; capture epoch and old-queue isolation across policy changes; no diagnostic DNS/egress under off/no endpoint. Host local files continue; independent metrics/error logs survive trace sampling; no raw stderr forwarded; bounded failure. Pin and validate Collector/Traceway images and actual HTTP ingress. Collector remains external; do not expand four admitted binaries.

### Batch C — Office, agent runtime, queue and Agent OS telemetry

**Value shipped:** An Office's agent turn is diagnosable end to end from Office admission through queued work/tool and usage outcomes, without requiring the UI.

**Owned seams:**
- `crates/org-office-launch/src/contract/handoff.rs` and `crates/org-host/src/supervisor/channels.rs` — update initial authenticated handoff to optionally add a second telemetry FD, with no ordinary `ChannelKind` quota/receipt effects.
- `crates/org-office-server/src/startup.rs` and Office bootstrap/serve — consume FDs by exact validated role/order, preserve mandatory WriterControl and initialize noncritical bounded telemetry after admission; core `transfer.rs` behavior unchanged.
- `crates/org-office-sessions/src/pump/{events,queue}.rs` and `telemetry/` — instrument real session/turn lifecycle; reuse canonical token normalization.
- `crates/org-agent-cli/src/runtime/office.rs` — current-bound operation context only; no per-command exporter thread, network call or stdout changes.
- Applicable Office storage/federation service boundary diagnostics where owned by this batch; leave full cross-Office context to D.

**Implementation sequence:** (1) implement and test exact secure one/two-FD launch in §3.3 with mandatory resource reservation §3.3.1; (2) send a safe Office event through accepted telemetry FD, bind capture policy epoch and acknowledge asynchronously; (3) queue/turn spans and duration histograms; (4) normalized usage, supervision and error metrics; (5) Agent OS propagation with no hot-path regression; (6) Office offline/no HQ, stale-epoch frames, descriptor exhaustion and stop/restart.

**Must pass:** mandatory-first resource/headroom fault tests, exact descriptor order and existing WriterControl/security refusal; old-epoch delayed producer spans/metrics/frames never cross destination or consent transitions. Attempts and completed turns count separately, no double token counts or names/handles as labels. Optional data-plane failure never kills an admitted Office or consumes ordinary channel quota. Office local logging continues with export disabled; preserve machine-readable Agent OS stdout, latency budget, concurrent sessions and generation replacement.

### Batch D — BFF/browser instrumentation and cross-process trace continuity

**Value shipped:** Start from a browser action (or the CLI), follow one diagnostic trace through BFF, Host, Office and queued agent work, with safe browser errors linked.

**Owned seams:**
- `crates/org-host-control/src/web.rs`, `crates/org-host/src/web/running.rs` and `apps/agentic-org-web/src/process.rs` — post-confinement verified telemetry capability, exact descriptor contract updates and safe OTel initialization.
- `apps/agentic-org-web/src/service.rs` and API router — safe route-template server spans and independent request metrics; authenticated same-origin browser ingest with strict body/size/rate bounds.
- `crates/org-proto/src/wire.rs`, `crates/org-client/src/call.rs`, web local transport — optional validated trace context across threads/RPC.
- `crates/org-sync-proto/src/frame.rs` and `crates/org-federation/` — trace context in operational transport only, outside hashes; optional bounded causal links.
- `apps/agentic-org-ui/src/lib/platform/http/`, new `src/lib/platform/telemetry/` and `hooks.client.ts` — conditional browser capture, same-origin propagation, duplicate error suppression and redaction.

**Implementation sequence:** (1) build on B's real confined capability/SDK fixture and mandatory-first descriptor contract; (2) integrate producer policy-epoch binding and strict same-origin browser epoch handling; (3) request and RPC propagation; (4) queue/federation links; (5) opt-in browser errors/performance; (6) real cross-process trace plus delayed browser/IPC data under destination and consent change.

**Must pass:** Linux seccomp/Landlock and macOS Seatbelt unchanged; no BFF network exporter or forbidden dependency; UI CSP stays `connect-src 'self'`; browser sends no collector credentials; two concurrent requests have distinct contexts; malformed trace context cannot change auth/operation results; no prompt, cookie, request body or replay. Test POST-fetch event streams, stale browser session/organization/epoch rejection, no retagging of old data and no feedback loop.

### Batch E — HQ administrator controls, local viewer and release hardening

**Value shipped:** Administrators manage telemetry in HQ, inspect bounded local diagnostics, see exporter health, configure approved endpoints and stop export safely; customers can run without Traceway.

**Owned seams:**
- Host-owned revisioned policy, secret references and authorized config/status/test/disable operations in `crates/org-host/src/{service,host_secrets,observability}/` and typed `org-host-control` DTOs.
- BFF typed instance telemetry routes; never make a generic arbitrary-URL fetch/proxy or log-file path endpoint.
- `apps/agentic-org-ui/src/lib/modules/settings/features/telemetry/` — Settings → Diagnostics & telemetry, Off/Local/Export, log level, signal toggles, approved endpoint, sampling, masked credentials, desired/applied revision, test/send, drop/last-success status and viewer link.
- Read-only Host-local diagnostics view with a **bounded tail/cursor** from verified files; instance-admin access for infrastructure and authorized organization-scoped visibility for Office records. No client-supplied file paths, no unauthenticated pre-login logs.
- Documentation, operational test suite, release dependency/packaging verification; update parent feature checklist and Backlog tasks **through the Backlog CLI**, not hand-edited Markdown.

**Implementation sequence:** (1) stable host policy/API contracts and actor authorization; (2) persisted nonsecret settings + secret custody; (3) connect HQ desired/applied revisions, destination changes and support expiry to the existing B–D capture-epoch fence; (4) UI and bounded local log view/lease/quota health; (5) real macOS/Linux no-egress and privacy tests; (6) cutover/runbook docs.

**Must pass:** URL alone does not enable export; OFF does not remove local files; stop/export state is truthful about external Collector queues and in-flight bytes; no capture-time old epoch is replayed to a new destination or after re-enable; source-enable without an FD is `restart_required`, never a routine agent restart. Report disk sink `writer_busy`/unavailable separately from core readiness. Remote fleet authority is out of v1 scope unless separately accepted. Fail closed on missing endpoint or invalid credentials.

## 5. Ownership and dependency gates

~~~mermaid
flowchart LR
    A[A: Persistent local logs] --> B[B: Host OTLP and local Traceway]
    B --> C[C: Office + Agent metrics]
    C --> D[D: BFF + browser + distributed trace]
    B --> E[E: HQ controls + hardening]
    D --> E
~~~

**One writer per shared file.** Batch A owns Host logging, `supervisor/child.rs`, `supervisor/mod.rs`, layout/start/stop and BFF stderr. B owns SDK/Host policy and the early confined BFF handoff fixture; explicitly hands those web bootstrap seams to D after the platform gate. C owns Office launch handoff/startup and supervisor channels; core ordinary transfer semantics remain unchanged. D owns browser/BFF instrumentation and full causal propagation. E owns HQ policy/settings. Agree common epoch/capability interfaces in B before C/D; coordinate overlapping active v1 work and never edit a shared file concurrently.

**Safe parallelism:** After B fixes the wire/event contract, Office C and browser-only UI parts of D can proceed in separate branches without shared-file edits; final D integration depends on C's server trace points. The HQ UI mock/API client can be developed once E's types are agreed, but policy authority must ship with the actual Host API, not an inert toggle. Keep source work synchronized with active `v1` PRs, especially overlapping queue/federation work. For a backend/UI feature changing these same files, hand ownership off explicitly rather than racing the diff.

Each batch ends with a *real usable vertical slice*, not only new crates or empty adapters. An engineer must demonstrate the batch's headline outcome before asking to merge it.

## 6. Verification matrix and release gates

| Test fixture | A | B | C | D | E |
| --- | --- | --- | --- | --- | --- |
| Local files always on, fair-share 20/20/216 quota, instance isolation, rotation, restart, ENOSPC, symlink | **Required** | regression | regression | regression | regression |
| Unknown-secret stderr discarded, strict approved grammar and bounded binary/multiline input | **Required** | **Required** | **Required** | **Required** | **Required** |
| No collector/no URL and off mode causes zero telemetry DNS/egress | **Required** | **Required** | **Required** | **Required** | **Required** |
| OTLP log + trace + counter + histogram into pinned Traceway | — | **Required** | regression | regression | regression |
| Host/Office BFF sandbox and optional initial FD admission; mandatory WriterControl preserved | baseline | baseline | **Required** | **Required** | regression |
| Queue retries/causal links, concurrent contexts, normalized usage | — | baseline | **Required** | **Required** | regression |
| Browser error, same-origin CSP, no replay/body/token, streaming | — | — | — | **Required** | regression |
| HQ admin permission, optimistic policy revisions, expiry/disable | — | — | — | baseline | **Required** |
| Exporter outage, queue overflow, destination rotation, disk pressure | baseline | **Required** | regression | regression | **Required** |
| Cold-start optional log-path failure; blocked Office/BFF drain; same-home stalled old writer lease | **Required** | regression | regression | regression | regression |
| Capture-time epoch fence, old SDK/IPC/browser queues, delta metric reset | — | **Host required** | **Office required** | **Browser/BFF required** | regression + HQ |
| Mandatory resource reservation, optional FD exhaustion, strict handoff order | — | **BFF fixture required** | **Office required** | regression | regression |
| Native macOS and Linux end-to-end verified release build | local log path | **real confined BFF SDK spike + exporter smoke** | Office transport | BFF integration | **Full signoff** |

Run the repository's pinned tool check and relevant required gates before source changes: `.agents/check-tools.sh --codex` in a Codex checkout; `cargo fmt --all -- --check`, the prescribed production/all-target Clippy and workspace tests, architecture/engine/dependency-closure checks, secret scan, and the Svelte typecheck/tests/build/browser checks for UI work. Use `DEVELOPMENT.md` and `AGENTS.md` for the exact current commands/versions. Keep tests in temporary directories, never a real organization's data. Real macOS and Linux tests are essential for the admitted child and sandbox, not replaced by a mocked exporter. Record baseline failures honestly.

**Privacy network probe:** test strict unknown-stderr content suppression **and** run each mode with an egress observer or deny-all external firewall. Startup `off`, endpoint absent, customer local mode and temporary-support expiration must reveal **no unexpected DNS/external connection**. An SDK's implicit localhost default is a failure.

**Retention probe:** 1, 50 and 1,000 Office sources, simultaneous Host/BFF/Office writes, pre-upgrade oversized files, disk-full and crash/restart. Verify 20/20/216 MiB allocation, per-source fair shares, 256 MiB after safe reconciliation, truthful `quota_unenforced` otherwise, no symlink traversal, cross-instance deletion, audit-log eviction or BFF stdout changes.

**Traceway probe:** pin tested image digest, confirm exception event grouping, metric sums/temporality/reset, explicit and exponential histograms, actual trace-log correlation including child Consumer spans, and correct per-service/Office dimensions. Do not label the example Collector YAML as validated until its actual distribution accepts it.

**Shutdown probe:** no new multi-second flush allowance; graceful bounded drain and immediate fatal security exit. Block an actual/injected old writer past the stop deadline, prove same-home restart serves business while its lease is busy, then verify correct ownership and quota reconstruction after late release. Disk/exporter hang must not delay authorization, writer custody, task acknowledgement, CLI hot path, TLS renewal or supervision.

**Independent review:** new code requires author validation plus a fresh independent final review of the exact commit, with all confirmed findings addressed before integration. A docs-only PR needs content/link review but does not prove runtime correctness.

## 7. Rollback and change management

- **A:** preserve separate safe stderr fallback, keep unknown BFF content discarded, legacy Office logs local-only. A missing/unsafe diagnostic path or busy lease disables managed writes, never restores synchronous Office pipe I/O or weakens required core admission. Retain the old generation's lease until its last writer stops.
- **B:** use no-op SDK/exporter when disabled. A broken Collector can be stopped/removed without stopping Agentic Org; no Collector is bundled into the four-program release.
- **C/D:** reserve mandatory resources first; optional FD absence/data-plane failure disables telemetry only. Malformed **mandatory** secure handoffs remain security-fatal; no retries of a partially transmitted handoff and no ordinary transfer offer. Old capture epochs cannot be restamped. Update current v1 peers together; no speculative shims.
- **E:** revoke capture/export epoch immediately and independently of HQ UI or remote collector, discard old queues, reject late producer/browser batches, and keep local diagnostics available. Never release old queued data to a new destination or a re-enabled epoch.
- Stop after a failed gate and fix its batch; do not merge known privacy, sandbox, data-hash or latency regressions because another batch will repair them later.

## 8. Task handoff / next action

**Next implementation PR: Batch A only**, against then-current `origin/v1`. Claim the logging files listed in A, check active writers, publish privacy/instance/quota tests first, and deliver `host.log` and `web-<instance-id>.log` of **approved structured events** plus compatible existing Office logs. Include recognized **safe BFF post-start events**, not arbitrary stderr. Document legacy Office raw logs as local-only, never auto-export them.

The subsequent PRs are **B: Host OTLP + local Traceway**, **C: Office + Agent**, **D: BFF/browser trace continuity**, and **E: HQ control plane + release hardening**. The first customer-visible complete release needs A–E; A by itself already provides operationally valuable local troubleshooting.

Do not mark feature checklist items Done until their entire stated scope is implemented with evidence. Coordinate task creation/status and the checklist through the parent repository's Backlog CLI. The v1 work should not be confused with the separate future multi-tenant SaaS observability item in that backlog.

### 8.1 Parent authority reconciliation and merge dependency

The re-review found doc-115 §3.2/§9 still describes Office telemetry delivered by ordinary transfer records, whereas §3.3 above uses an extra FD in the **authenticated initial handoff**. Doc-65 also owns the exact Office/Web launch contracts. Before source batches that change those contracts, use the parent project's Backlog CLI to amend doc-115 and any owning doc-65 handoff descriptions to match this plan. Do not create competing canonical design files or hand-edit Backlog records. The [parent authority-sync draft PR #3](https://github.com/vgmello/agentic-org-project/pull/3) contains exact prepared replacement bodies for doc-115/doc-65 and a guarded Backlog CLI-only apply helper. It is preparation for the canonical update, **not already-adopted authority**: the pinned CLI could not be installed in this environment. Complete the CLI application, review canonical diffs, remove staging files and merge the parent correction before implementing changed launch/authority contracts. Do not merge the staging copies. Merge the canonical corrections before implementation handoff, particularly before finalizing Batch B/C transport interfaces.

Required parent changes: (i) local Host/BFF/Office diagnostics, optional diagnostic directory and lease-fenced nonblocking writers; (ii) strict safe event/schema and legacy Office local-only boundary; (iii) exact optional initial Office/Web FD ordering with mandatory resources reserved first, existing first WriterControl record and strict secure refusal unchanged; (iv) capture-time policy epochs and discard/revocation contract; (v) early real BFF feasibility in B (parent O1/O2) and coordinated A–E gates. Use Backlog CLI from parent root, retain existing document IDs, metadata and unrelated content, and get required security/design approval. Do not claim parent canonical reconciliation until that actual update is merged.

## References

- [Authoritative observability architecture (doc-115)](https://github.com/vgmello/agentic-org-project/blob/main/backlog/docs/design/doc-115%20-%20Design-v1-Observability-Architecture-and-Implementation-Plan.md)
- [Repository source: Host logger](../../crates/org-host/src/host_log.rs) · [Office rotating writer](../../crates/org-host/src/logs.rs) · [BFF stderr](../../crates/org-host/src/web/stderr.rs) · [BFF launch](../../crates/org-host/src/web/running.rs)
- [Security boundaries: BFF process](../../apps/agentic-org-web/src/process.rs) · [Web handoff](../../crates/org-host-control/src/web.rs) · [Office capability transfer](../../crates/org-office-launch/src/contract/transfer.rs)
- [Regression boundary: web dependencies](../../apps/agentic-org-web/tests/dependency_closure.rs) · [RPC carrier](../../crates/org-proto/src/wire.rs) · [Office metrics](../../crates/org-office-sessions/src/telemetry/mod.rs)
- [Traceway Rust OTLP guide](https://docs.tracewayapp.com/client/otel/rust) · [Traceway repository](https://github.com/tracewayapp/traceway) · [OTel Collector documentation](https://opentelemetry.io/docs/collector/)
