# Agentic Memory OS (Part 1): System Overview, Multi-Layer Topology, Concurrency Model & Implementation Roadmap

## 1\. Executive System Overview

The Agentic Memory Operating System is a standalone, embeddable single-binary Rust cognitive memory system and execution middleware (`agentic-memory-os`). It replaces external vector and graph database containers with an in-process, single-file WAL-mode SQLite kernel (`rusqlite` \+ `sqlite-vec` \+ `FTS5` \+ local `fastembed` ONNX models) coupled with a deterministic Context Firewall.

### Core Design Goals

- **Long-Horizon Intelligence Preservation:** Prevent context degradation, contradiction drift, and toxic procedural workarounds across multi-year agent lifetimes and LLM model upgrades.  
- **Sovereign Invariant Enforcement ("Peanut Allergy" Law):** Guarantee that local user laws and hard architectural mandates (`Tier 0 Sovereign Invariants`) unconditionally override general LLM pre-training weights, including transitive 3-hop dependency conflicts.  
- **High Token Efficiency & KV-Cache Stability:** Keep active per-turn prompts between 3,500 and 7,000 tokens (70% to 90% reduction vs. full-context or naive RAG) while maintaining an 85% to 95% KV prefix-cache hit rate.  
- **Sub-15ms In-Process Hybrid Recall:** Fuse lexical BM25 (`FTS5`), exact SIMD vector search (`sqlite-vec`), and vector-seeded 2-hop graph traversal inside a single read-only SQLite transaction with zero IPC or network serialization overhead.

---

## 2\. Five-Subsystem Rust Architecture & Concurrency Topology

```
┌──────────────────────────────────────────────────────────────────────────────────┐
│                 1. PRIMARY ORCHESTRATOR & CONTEXT FIREWALL                       │
│  - Zone 1 (Pinned KV Prefix): Static Instructions + Core Working Memory + Tier 0 │
│  - Pre-Inference Push Gate: Mandatory Tier 0 & 3-Hop Ontology Conflict Check     │
│  - Zone 2 (Dynamic Tail): Token-Budgeted <epistemic_memory_context> XML Framer   │
│  - Post-Turn Pruner: Zero-LLM backward tool-output clearing to SHA-256 pointers  │
└───────────────┬──────────────────────────────────────────────────┬───────────────┘
                │ spawns isolated task                             │ pushes completed turn
                ▼                                                  ▼
┌─────────────────────────────────────────┐      ┌─────────────────────────────────┐
│    2. STATELESS DELEGATE POOL           │      │  3. IN-FLIGHT RING BUFFER &     │
│  - tokio::spawn ephemeral sub-agents    │      │     ASYNC MPSC LIBRARIAN ACTOR  │
│  - Disposable Vec<ChatMessage> buffer   │      │  - Exposes uncommitted turns to │
│  - Absorbs 15k-40k raw search/tool      │      │    immediate subsequent reads   │
│    tokens in isolation                  │      │  - Serializes all SQLite writes │
│  - Returns 300-token typed serde JSON   │      │    via single-writer actor      │
└─────────────────────────────────────────┘      └─────────────────┬───────────────┘
                                                                   │ invokes
                                                                   ▼
┌──────────────────────────────────────────────────────────────────────────────────┐
│               4. EXTRACTION, AUDIT & VERIFICATION ENGINE                         │
│  - Local ONNX Embeddings (fastembed inside tokio::task::spawn_blocking)          │
│  - 3-Tier Entity Dedup: Exact Alias -> blake3 64-permutation MinHash             │
│    (3-gram Jaccard >= 0.82) across bank_id -> Batched LLM                        │
│  - Retain Extractor: 4-Network classification, AuthorityTier, Ontology links     │
│  - 2PC Commit Coordinator & Discounted Beta-Bernoulli Bandit Utility Updater     │
│  - Blind Counterfactual Model-Upgrade Auditor (purges stale Tier 3 workarounds)  │
└──────────────────────────────────────────────────────────────────┬───────────────┘
                                                                   │ commits / queries
                                                                   ▼
┌──────────────────────────────────────────────────────────────────────────────────┐
│                 5. EMBEDDED SINGLE-FILE SQLITE STORAGE KERNEL                    │
│  - Single-File SQLite (PRAGMA journal_mode = WAL; synchronous = NORMAL;)         │
│  - Single-Writer Connection (MPSC Actor) + Multi-Reader Pool (r2d2 / deadpool)   │
│  - Tables: nodes, node_aliases, mem_scenes, memory_edges, prospective_watchpoints│
│  - Virtual Indexes: fts_memory_edges (FTS5 BM25), vec_memory_edges (sqlite-vec)  │
│  - Cold Blob Store: Content-addressed raw tool payloads keyed by SHA-256         │
└──────────────────────────────────────────────────────────────────────────────────┘
```

### SQLite Concurrency Pattern in Rust

- **Write Path (Single-Writer Actor):** SQLite in WAL mode supports only one concurrent writer. Rather than wrapping a `rusqlite::Connection` in an async mutex across threads (which causes `SQLITE_BUSY` contention), a dedicated background Tokio task owns the sole read-write `Connection` and consumes mutation commands from a bounded `tokio::sync::mpsc::Receiver<StorageCommand>`.  
- **Read Path (Concurrent Reader Pool):** The Orchestrator and Delegate tasks checkout read-only connections (`SQLITE_OPEN_READ_ONLY`) from an `r2d2` or `deadpool-sqlite` pool (`max_size = 8`). Readers never block other readers or wait on the background Librarian's LLM extraction calls.  
- **CPU-Bound Tensor Isolation:** Local ONNX embedding (`fastembed`) and optional cross-encoder reranking run strictly inside `tokio::task::spawn_blocking` so SIMD matrix math never starves the async Tokio I/O reactor.

---

## 3\. Embedded Rust Crate Evaluation Matrix

| Subsystem / Layer | Recommended Crate Stack | Role in the Binary | Footprint & Trade-offs |
| :---- | :---- | :---- | :---- |
| **Bi-Temporal Graph \+ Hybrid Storage** | `grit-core` (`v0.5`) \+ `nacre-core` (`v0.4`) **OR** custom `rusqlite` (`bundled`) \+ `sqlite-vec` | Provides single-file SQLite bi-temporal property graph, `FTS5`, `sqlite-vec` static linking, UUIDv7 op-log, and blake3 64-permutation MinHash (3-gram Jaccard \>= 0.82) entity deduplication with cross-scope lookup across inherited `bank_id` scopes (`session -> project -> role -> global_org`). | `~3 to 5 MB` binary impact; deterministic `Recall = 1.0` via exact SIMD scan up to 100k+ nodes without HNSW index drift. |
| **Local Embeddings & Cross-Encoder** | `fastembed` (`v4`, ONNX Runtime) **OR** `candle-core` (pure Rust) | Generates 384-dim embeddings (natively via `BGESmallENV15`, or via 768-\>384 Matryoshka slicing and L2 re-normalization with `NomicEmbedTextV15` to match `float[384] vec0` tables) and optional top-20 cross-encoder reranking (`BGERerankerBase`). | `fastembed` offers turnkey quantized ONNX models; `candle` avoids C++ runtime linking if 100% pure Rust compilation is required. |
| **Hashing & Integrity** | `blake3` \+ `sha2` | `blake3` computes sub-millisecond file and AST content hashes for out-of-band IDE edit detection; `sha2` keys cold tool-output blobs. | Zero external dependencies; SIMD-accelerated. |
| **Async Runtime & Serialization** | `tokio` (`full`) \+ `serde` \+ `serde_json` \+ `uuid` (`v7`) | Drives the single-writer MPSC Librarian, stateless delegate pool, and time-ordered UUIDv7 primary keys. | Standard Rust async foundation. |

---

## 4\. Four-Level Lexical Scope Chains & Copy-on-Write (CoW) Promotion

To support multiple collaborating specialist agents across multiple projects without cross-project data leakage, `bank_id` is partitioned into a four-level lexical environment hierarchy modeled on OverlayFS:

```
┌─────────────────────────────────────────────────────────────────────────┐
│ Level 1: Global_Org Scope (bank_id = "global_org")                      │
│ - Universal Tier 0 Sovereign Invariants & company-wide standards        │
│ - Read-only to all execution agents; mutable only by Ring 0 Human       │
└───────────────────────────────────▲─────────────────────────────────────┘
                                    │ inherits
┌───────────────────────────────────┴─────────────────────────────────────┐
│ Level 2: Role_Skill Scope (bank_id = "role:<archetype_id>")             │
│ - Reusable discipline heuristics (e.g., role:rust-architect,            │
│   role:principal-ui-designer) shared across all projects                │
│ - Populated via Copy-on-Write (CoW) promotion of verified project skills│
└───────────────────────────────────▲─────────────────────────────────────┘
                                    │ inherits
┌───────────────────────────────────┴─────────────────────────────────────┐
│ Level 3: Project_Workspace Scope (bank_id = "proj:<project_id>")        │
│ - Project-specific Tier 1 environment facts, service topology,          │
│   active Foresight freezes, and project-scoped Tier 0 overrides         │
└───────────────────────────────────▲─────────────────────────────────────┘
                                    │ inherits
┌───────────────────────────────────┴─────────────────────────────────────┐
│ Level 4: Ephemeral_Session Scope (bank_id = "session:<trajectory_id>")  │
│ - Active task scratchpad and 2PC StagedProposed (State 1) observations  │
│ - Either committed to Project_Workspace on Oracle pass or rolled back   │
└─────────────────────────────────────────────────────────────────────────┘
```

### Read Precedence & Copy-on-Write (CoW) Promotion Rules

1. **Single-Query Read Overlay:** Every `Recall` query filters `WHERE bank_id IN (:session_bank, :project_bank, :role_bank, :global_bank)`. If a project-level fact contradicts a role-level default, the `Project_Workspace` edge takes precedence for that project while leaving `Global_Org` Tier 0 invariants inviolable.  
2. **Copy-on-Write (CoW) Skill Promotion:** Agents write new procedural heuristics to `Ephemeral_Session` (`StagedProposed`), which promote to `Project_Workspace` (`CommittedActive`) upon passing the Phase-2 verification oracle. During periodic background `Reflect` runs, any `Project_Workspace` procedural heuristic that achieves `alpha_wins >= 6.0`, `posterior_mean >= 0.80`, and zero project-specific hardcoded entity names is generalized and cloned upward into `Role_Skill` scope so all future projects benefit from the learned pattern.  
3. **Cross-Scope Canonical Node Resolution & Ontological Subsumption:** During 3-tier entity resolution and 3-hop recursive CTE conflict detection, entity lookup searches the active scope chain (`[session, project, role, global_org]`) and bridges canonical entity names across scopes. This guarantees that a dependency introduced in `proj:<project_id>` (e.g., `Docling_PDF_Wrapper -> [REQUIRES_RUNTIME] -> Python_Runtime`) transitively resolves against a `global_org` Tier 0 Sovereign Invariant (`authority_tier = 4`) forbidding `Python_Runtime`.

---

## 5\. Epistemic Trust Rings & Information Flow Control (Taint Tracking)

To prevent indirect prompt injections or external documentation from poisoning long-term memory, every ingestion source is assigned a hardware-style protection ring (`trust_ring`):

| Protection Ring | Input Source Examples | Maximum Allowed `authority_tier` | Can Invalidate Existing Edges? | Storage & Framing Rule |
| :---- | :---- | :---- | :---- | :---- |
| **Ring 0 (`trust_ring = 0`)** | Direct authenticated human principal commands | **Tier 0 (`SovereignInvariant`, `4`)** | Yes (all tiers, including revoking Tier 0 laws) | Full authority across all scopes. |
| **Ring 1 (`trust_ring = 1`)** | Deterministic local system oracles (`cargo test`, compiler exit codes, DB schema introspection, git diff) | **Tier 1 (`EnvironmentFact`, `3`)** | Yes (Tier 1 facts, 2PC commit/abort transitions, and Merkle file drift) | Trusted ground-truth state updater. |
| **Ring 2 (`trust_ring = 2`)** | Internal agent and delegate synthesis (`Retain` / `Reflect` inferences) | **Tier 2 (`DampedPreference`, `2`)** & **Tier 3 (`ProceduralHeuristic`, `1`)** | Only Tier 2/3 edges (never Tier 0 Sovereign Invariants) | Subject to 2PC staging and Bandit eviction. |
| **Ring 3 (`trust_ring = 3`)** | Untrusted external content (web scrapes, third-party READMEs, external tickets, log dumps) | **Quarantined External Claim** (`authority_tier = 1`, `trust_ring = 3`) | **No.** Structurally barred from invalidating Ring 0, 1, or 2 edges. | Framed with `<external_untrusted_context>` tag; never promoted to procedural rules. |

---

## 6\. Operational Continuity: In-Flight Ring Buffer & Day-0 Bootstrapping

### A. In-Flight Uncommitted Turn Ring Buffer (Zero Consistency Lag)

Because the background `Retain` worker runs out-of-band over an async MPSC queue (taking 1 to 3 seconds for LLM extraction), rapid multi-turn agent loops could otherwise query SQLite before Turn `N` finishes indexing.

- **Mechanism:** The Orchestrator keeps an `Arc<RwLock<VecDeque<InFlightEpisode>>>` (capacity: 8 episodes). When Turn `N` completes, the raw transcript is pushed to both the ring buffer and the MPSC channel with `episode_id`.  
- **Read-Path Merge:** During Turn `N+1`, `EpistemicPromptFramer` reads any remaining entries in the ring buffer and appends an `<in_flight_unindexed_turns>` block to Zone 2\. As soon as the background Librarian commits `episode_id` to SQLite, it evicts that entry from the ring buffer.

### B. Day-0 Static Manifest Indexer (Cold-Start Bootstrapping)

When attaching the memory engine to an existing repository, a deterministic Rust scanner parses workspace manifests before the first chat turn:

- **Manifest Targets:** `Cargo.toml`, `package.json`, `tsconfig.json`, `docker-compose.yml`, `.sqlx`, and `ADR/*.md` / `docs/**/*.md`.  
- **Automatic Graph Seeding:** Populates initial `nodes` (`Service`, `Library`, `Runtime`, `Database`), structural ontology edges (`DEPENDS_ON`, `REQUIRES_RUNTIME`), Merkle `blake3` file hashes, and Tier 1 environment facts in under 2 seconds with zero LLM token burn.

---

## 7\. Four-Stage Vertical Slice Implementation Roadmap

1. **Slice 1 (Deterministic Storage Kernel):** Implement the single-file WAL SQLite bootstrap, single-writer MPSC actor, multi-reader pool, 3-hop recursive CTE ontology conflict checker, 4-way RRF recall query, and local `fastembed` wrapper.  
2. **Slice 2 (Zero-LLM Canary Suite):** Pass the 4 deterministic `cargo test` canaries (Transitive "New Peanut" Conflict, Foresight Auto-Expiry, Bi-Temporal Contradiction & History Audit, and Model-Upgrade Quarantine) plus 2PC Bandit eviction tests without an LLM in the loop.  
3. **Slice 3 (Context Firewall Middleware):** Integrate `EpistemicPromptFramer`, `BackwardToolPruner`, `KvCacheMessageBuilder`, the In-Flight Ring Buffer, and stateless Tokio delegate task runners into the primary agent execution harness.  
4. **Slice 4 (Async Librarian & Query Closers):** Wire the `Retain` extractor, `Reflect` entity/scene consolidator, `Model-Upgrade Counterfactual Auditor`, and the 4 query-side benchmark closers (SQL aggregation router, 2-stage temporal anchors, vector-seeded spreading activation, and ECA watchpoints).