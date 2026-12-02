# REQ-01: agent-memory — Standalone Epistemic Storage Kernel & Context Firewall

## Overview

Define agent-memory as a standalone, single-binary Rust cognitive memory engine and context-firewall platform that can be embedded into or invoked by any autonomous agent runtime, CLI harness, or multi-agent organization (including agents running on agentic-org). Rather than treating memory as a flat vector store, agent-memory embeds a deterministic, multi-layered cognitive memory kernel backed by a single-file WAL-mode SQLite engine (rusqlite \+ sqlite-vec \+ FTS5). The system governs long-lived agents across multi-year horizons, prevents context pollution via stateless delegates and backward tool-output pruning, enforces sovereign architectural invariants over general LLM parametric weights, defends against untrusted data poisoning, verifies procedural learning via Two-Phase Commit (2PC) and Multi-Armed Bandit (MAB) utility scoring, and automatically audits or evicts stale heuristics across LLM model and framework upgrades.

## Core Mechanics

### 1\. Five-Subsystem Architecture & Rust Concurrency Topology

- **Subsystem 1 — Primary Orchestrator & Context Firewall:**  
  - **Zone 1 (Pinned KV Prefix):** Holds static agent instructions, self-edited Core Working Memory (1,000 to 3,000 tokens), and global Tier 0 Sovereign Invariants at Token 0, followed by prior conversation turns with pruned tool outputs—preserving an 85% to 95% KV prefix-cache hit rate.  
  - **Pre-Inference Push Gate:** Runs a mandatory sub-2ms check before LLM generation to match candidate entities against Tier 0 Sovereign Invariants, 3-hop ontological dependencies, and active Foresight rules.  
  - **Zone 2 (Dynamic Tail):** Injects the token-budgeted `<epistemic_memory_context>` XML block (capped at \~2,200 tokens) and `<in_flight_unindexed_turns>` directly ahead of the latest user turn as an ephemeral inference-only envelope. When the turn completes, only the raw user prompt and assistant response are appended to Zone 1 history so stale XML blocks never accumulate across turns.  
  - **Post-Turn Backward Tool-Output Pruner:** Uses High/Low Token-Watermark Hysteresis (triggering only when live tool tokens exceed `high_watermark_tokens = 8,000` and pruning oldest heavy tool payloads `>= 400 bytes` down to `low_watermark_tokens = 3,000` while protecting the last 2 heavy tool outputs) to replace older `Role::Tool` payloads with sanitized content-addressed SHA-256 pointers (`[Cleared tool_result | sha256=... | lines=...]`) backed by cold blob storage—avoiding per-turn sliding-window mutations that would thrash the Zone 1 KV cache.  
- **Subsystem 2 — Stateless Execution Delegate Pool:**  
  - Spawns ephemeral Tokio tasks (`tokio::spawn`) with disposable `Vec<ChatMessage>` buffers for noisy multi-step file searches, diagnostics, and log inspections.  
  - Absorbs 15,000 to 40,000 raw tool tokens in isolation and returns only a compact (\~300-token) typed JSON/Markdown synthesis to the primary orchestrator.  
- **Subsystem 3 — In-Flight Turn Ring Buffer & Async MPSC Librarian Actor:**  
  - Maintains an in-memory `Arc<RwLock<VecDeque<InFlightEpisode>>>` ring buffer backed by a persistent SQLite `episodes` queue table (`extraction_status IN (1=Queued, 2=ProcessingLease, 3=Committed, 4=FailedDeadLetter)`) with 60-second atomic PID lease recovery, guaranteeing immediate read-after-write consistency across both long-lived daemon sessions and stateless CLI invocations.  
  - Serializes all SQLite write mutations through a dedicated single-writer MPSC actor owning the sole read-write SQLite connection (`PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;`), while concurrent readers pull from a read-only connection pool (`r2d2` / `deadpool-sqlite`).  
- **Subsystem 4 — Extraction, Audit & Verification Engine:**  
  - Runs local ONNX embedding (`fastembed` with 384-dim `BGESmallENV15`, or 768-dim `NomicEmbedTextV15` with Matryoshka truncation to 384 dimensions and L2 re-normalization to match `float[384]` `sqlite-vec` tables) and optional top-20 cross-encoder reranking inside `tokio::task::spawn_blocking`.  
  - Executes cross-scope 3-tier entity resolution across the inherited scope chain \[`session`, `project`, `role`, `global_org`\] (exact canonical/alias lookup \-\> 64-permutation Blake3 MinHash 3-gram Jaccard similarity `>= 0.82` \-\> batched LLM tie-breaking), Retain 4-network extraction, 2PC commit/rollback coordination, Discounted Beta-Bernoulli Bandit updates, and Blind Counterfactual Model-Upgrade Auditing.  
- **Subsystem 5 — Embedded Single-File SQLite Storage Kernel & Day-0 Indexer:**  
  - Unifies `nodes`, `node_aliases`, `mem_scenes`, `vec_mem_scenes`, `memory_edges`, `prospective_watchpoints`, `fts_memory_edges`, `vec_memory_edges`, `episodes`, `working_memory_blocks`, and `cold_tool_blobs` in a single `.db` file, with automatic SQLite AFTER INSERT/UPDATE triggers that synchronize active edges and purge expired, invalidated, or tombstoned edges from both FTS5 and sqlite-vec virtual indexes so superseded records never starve top-K KNN recall windows.  
  - Includes a deterministic Day-0 Static Manifest Indexer that parses `Cargo.toml`, `package.json`, and `ADR/*.md` files on workspace attach to seed initial ontological edges (`DEPENDS_ON`, `REQUIRES_RUNTIME`) and Blake3 file hashes with zero LLM tokens.

### 2\. Four-Layer Behavioral Memory Taxonomy

- **Core Working Memory (Pinned KV Prefix RAM):** Backed by `working_memory_blocks` using the Dual-Zone Snapshot & Delta Protocol (`committed_content` frozen in Zone 1 at session start; mid-session edits staged in Zone 2 `<working_memory_session_deltas>` and compacted into Zone 1 on session boundaries or high-watermark pruning) so mid-session self-edits never invalidate the historical KV prefix cache.  
- **Episodic Memory (Append-Only Event Log):** Backed by the `episodes` table with atomic worker lease acquisition and edge provenance linking (`source_episode_ids_json`).  
- **Semantic Memory (Bi-Temporal Epistemic Property Graph):** Distilled facts, entity profiles, relationships, and time-bounded Foresight windows tracking real-world validity (`valid_at_ms`, `invalid_at_ms`) and transaction history (`created_at_ms`, `expired_at_ms`).  
- **Procedural Memory (Outcome-Verified Heuristics & Skills):** Reusable coding patterns, recovery playbooks, and framework recipes tagged with `creator_model_gen`, `stack_version_tag`, and empirical bandit utility scores.

### 3\. The 12 Core & Multi-Year Resilience Primitives

1. **Bi-Temporal Property Graph & EverMemOS Foresight Expiry:** Every edge tracks real-world validity (`valid_at_ms`, `invalid_at_ms`) alongside transaction history (`created_at_ms`, `expired_at_ms`). Prospective plans and temporary states (such as deployment freezes) set `is_foresight = 1` and an explicit `invalid_at_ms` boundary so SQLite automatically drops expired temporary states at the index level without requiring a follow-up invalidation turn.  
2. **Hindsight Four-Network Epistemic Classification:** Separates records into `World` (objective facts), `Experience` (first-person agent execution history), `Opinion` (evolving beliefs/preferences with damped confidence `c in [0.0, 1.0]`), and `Observation` (preference-neutral entity summaries) grouped into online `MemScene` centroid clusters (`O(D)` L2-normalized centroid assimilation).  
3. **Four-Way Hybrid Reciprocal Rank Fusion (RRF) Recall:** Executes parallel lexical (`FTS5` BM25), semantic (`sqlite-vec` exact SIMD scan), and 2-hop graph traversal passes inside a single SQLite read transaction in under 15ms, weighted by confidence, Foresight priority (`1.15x`), and bandit utility.  
4. **Defeasible Authority Tiers (Epistemic Precedence Hierarchy):**  
   - **Tier 0 (`authority_tier = 4`, Sovereign Invariant):** Hard user laws, safety mandates, and architectural bans ("Peanut Allergy" rules). Unconditionally overrides LLM parametric knowledge and is immune to model-upgrade decay or bandit eviction.  
   - **Tier 1 (`authority_tier = 3`, Environment Fact):** Verified bi-temporal system state and active Foresight intervals.  
   - **Tier 2 (`authority_tier = 2`, Damped Preference):** Soft stylistic and architectural priors that reinforce or decay with evidence.  
   - **Tier 3 (`authority_tier = 1`, Procedural Heuristic):** Model-era workarounds and framework patterns subject to model-upgrade quarantine and bandit eviction.  
5. **Push-Based Pre-Inference Constraint Gating:** Mandatory pre-inference hook matching candidate domain entities against Tier 0 Sovereign Invariants and active Foresight rules before token generation.  
6. **Transitive Ontological Subsumption ("The New Peanut Detector"):** Links newly introduced libraries, tools, services, or concepts to parent taxonomic nodes (`IS_A`, `CONTAINS`, `REQUIRES_RUNTIME`, `DEPENDS_ON`, `USES_PROTOCOL`). A 3-hop recursive SQLite CTE joins across the active scope chain (session, project, role, global\_org) by both node\_id and normalized canonical entity name so project-scoped dependencies automatically resolve against global\_org Tier 0 Sovereign Invariants (`authority_tier = 4`) and fire a Pre-Action Conflict Interrupt (`<transitive_conflict_alerts>`).  
7. **Epoch-Tagged Leases & Blind Counterfactual Model-Upgrade Auditing:** Tier 3 heuristics store `creator_model_gen` and `stack_version_tag`. Upon an LLM or framework upgrade, older Tier 3 rows flip to `SuspectStaleEpoch` (`audit_state = 2`). A background Counterfactual Auditor forces the upgraded model to generate a blind zero-shot baseline solution first, evaluates the counterfactual harm delta, and tombstones obsolete workarounds (`DeprecatedByUpgrade`, `audit_state = 3`).  
8. **Epistemic Trust Rings & Provenance Taint Tracking:** Assigns protection rings to all ingested inputs:  
   - **Ring 0 (Authenticated Human Principal):** Sole authority able to create, modify, or revoke Tier 0 Sovereign Invariants.  
   - **Ring 1 (Deterministic System Oracle):** Trusted local compiler, test runner, and git/DB introspection; mutates Tier 1 Environment Facts and drives 2PC commit/abort transitions.  
   - **Ring 2 (Internal Agent Synthesis):** Capped at Tier 2 Preferences and Tier 3 Procedural Heuristics.  
   - **Ring 3 (Untrusted External Content):** Web scrapes, external docs, and logs; quarantined from invalidating Ring 0, 1, or 2 state.  
9. **Two-Phase Commit (2PC) Staging & Multi-Armed Bandit Utility Eviction:**  
   - **2PC Write Staging:** New Tier 2/3 memories enter SQLite in `StagedProposed` (`lifecycle_state = 1`) bound to `staged_trajectory_id`. They promote to `CommittedActive` (`2`) only when a Ring 1 or Ring 0 verification oracle passes, or roll back to `AbortedRolledBack` (`5`) on failure or timeout.  
   - **Discounted Beta-Bernoulli Bandit:** Initializes newly committed memories at an optimistic prior (`alpha_0 = 2.0`, `beta_0 = 1.0` \=\> `mu_0 = 0.667`) and decays accumulated evidence toward the uninformative Laplace prior floor (`alpha_base = 1.0`, `beta_base = 1.0`) with decay `gamma = 0.97` and asymmetric loss penalty `kappa = 1.50`: `alpha_m(t) = 1.0 + gamma * (alpha_m(t-1) - 1.0) + a_m * y` and `beta_m(t) = 1.0 + gamma * (beta_m(t-1) - 1.0) + a_m * (1 - y) * kappa`. Tracks effective post-commit sample weight `n_eff = max(0.0, (alpha_m + beta_m) - 3.0)`, multiplies RRF scores by an Upper Confidence Bound (`U_UCB`), demotes underperforming memories (`n_eff >= 2.0` and `mu < 0.45`) to `ProbationDecayed` (`3`), and permanently evicts (`EvictedTombstoned`, `4`) any Tier 2/3 memory where `authority_tier <= 2`, `n_eff >= 4.0`, and the 80% one-sided survival bound `UCB_survive = mu + 0.8416 * sigma < 0.40` (deterministically evicting a failing heuristic on its 3rd consecutive full loss).  
10. **Merkle / Blake3 File & AST Content-Hash Anchoring:** Attaches `(anchor_file_path, anchor_ast_symbol, anchor_blake3_hash)` pointers to code facts; sub-millisecond filesystem checks during recall detect out-of-band IDE edits.  
11. **Prospective Memory via Event-Condition-Action (ECA) Watchpoints:** Stores deferred obligations ("next time we touch the billing module, update the rounding mode") as deterministic tripwires keyed on `trigger_entity_id`, `trigger_file_glob`, or `trigger_tool_name`.  
12. **Four-Level Lexical Scope Chains & Graph Lineage Morphisms:**  
    - **Lexical Scope Chain:** Partitions `bank_id` across `Global_Org -> Role_Skill -> Project_Workspace -> Ephemeral_Session` with single-query read overlays and Copy-on-Write (CoW) promotion of high-win (`alpha_wins >= 6.0`, `mu >= 0.80`) generalized project heuristics up to reusable `Role_Skill` scope.  
    - **Graph Lineage Morphisms:** Tracks multi-year architectural refactors via `SPLIT_INTO`, `MERGED_INTO`, and `RENAMED_TO` edges so historical multi-hop queries resolve cleanly across service splits and renames.

### 4\. Query-Side Benchmark Closers

- **Structured SQL Aggregation Escape Hatch:** Pre-retrieval intent classification routes counting, exhaustive listing, and chronological timeline queries to deterministic read-only SQLite aggregations (`COUNT`, `GROUP BY`, `ORDER BY valid_at_ms ASC`) rather than fixed Top-K RRF chunks.  
- **Two-Stage Relative Temporal Anchor Resolution:** Queries with relative temporal clauses ("the week after the Redis rollback") resolve the anchor timestamp `t_anchor` in Pass 1 and execute bounded window recall `[t_anchor - delta, t_anchor + delta]` in Pass 2\.  
- **Vector-Seeded Spreading Activation:** Automatically seeds the 2-hop graph CTE from the subject and object endpoints of the top-5 `sqlite-vec` semantic hits when the prompt describes symptoms without explicit entity names.  
- **Background Connected-Component Entity Consolidation:** Periodic `Reflect` jobs merge fragmented entity aliases (`cosine > 0.88` within the same `entity_kind`) using `MERGED_INTO` lineage edges.

### 5\. Standalone CLI Surface (`agent-memory`)

This requirement introduces a dedicated `agent-memory` CLI surface and embeddable Rust library API with on-demand `--schema` introspection:

- `agent-memory recall --query <text> [--scope <session|project|role|global>] [--token-budget <tokens>] [--at-ms <timestamp>]`: Executes the pre-inference conflict gate, ECA watchpoint tripwire check, Merkle file-hash drift verification, and 4-way RRF recall, returning the framed `<epistemic_memory_context>` payload.  
- `agent-memory check-conflicts --entities <csv_names>`: Runs the 3-hop recursive CTE ontological subsumption check against Tier 0 Sovereign Invariants and outputs any transitive conflict chains.  
- `agent-memory retain --episode-file <path> --trust-ring <0|1|2|3> [--trajectory-id <uuid>]`: Enqueues a completed episode into the In-Flight Ring Buffer and async MPSC Librarian for extraction, ontological linking, and 2PC staging.  
- `agent-memory commit-2pc --trajectory-id <uuid> --verdict <success|failure|timeout>`: Triggers Phase-2 Oracle promotion (`StagedProposed -> CommittedActive`) or rollback (`AbortedRolledBack`) and records attributed bandit win/loss outcomes.  
- `agent-memory watchpoint add|list|fulfill`: Manages Event-Condition-Action prospective memory tripwires on entities, file globs, and tools.  
- `agent-memory audit-upgrade --new-model-gen <int> [--stack-tags <csv>]`: Quarantines older Tier 3 procedural heuristics into `SuspectStaleEpoch` and runs the Blind Counterfactual Upgrade Auditor.  
- `agent-memory bootstrap-manifest --workspace <path>`: Runs the Day-0 Static Manifest Indexer over `Cargo.toml`, `package.json`, and `ADR/*.md` files.  
- `agent-memory working-memory set|append|compact --section <key> [--content <text>]`: Stages mid-session working memory updates in Zone 2 or folds staged deltas into the pinned Zone-1 snapshot.  
- `agent-memory inspect-blob --sha256 <hex> [--start-line <n>] [--end-line <m>]`: Rehydrates a bounded slice (capped at 120 lines per call) of a pruned tool result from `cold_tool_blobs`.  
- `agent-memory daemon [--socket <path>]` / `agent-memory worker --drain`: Runs the persistent Unix socket Librarian daemon or drains queued `episodes` in background CLI auto-drain mode.  
- `agent-memory bench --suite <longmemeval|beam|compaction|arena> --trace-file <path> [--block-size-tokens <16|64>]`: Runs the deterministic VirtualSimClock evaluation harness and outputs block-aligned KV-Cache Hit Rate (`CHR`), Cost-Weighted Token Load (`CWTL`), Authority-Weighted `NDCG@K`, Sovereign Invariant Recall (`SIR`), Bi-Temporal Purity Score (`BPS`), and `p50/p95/p99` recall latencies.

### 6\. Verification, Testing & Benchmark Suite

- **Eight Deterministic `cargo test` Canaries (Zero-LLM CI Gate):**  
  1. *Transitive "New Peanut" Conflict Canary:* Verifies 3-hop recursive CTE interception when a newly proposed tool transitively requires a forbidden Tier 0 runtime.  
  2. *Foresight Auto-Expiry Canary:* Verifies `1.15x` priority boost before `invalid_at_ms` and zero leakage the millisecond `now_ms` passes expiry.  
  3. *Bi-Temporal Contradiction & History Audit Canary:* Verifies write-time invalidation of superseded edges (and automatic `FTS5` removal via trigger) alongside point-in-time historical recovery.  
  4. *Model-Upgrade Quarantine Canary:* Verifies instant transition of older Tier 3 heuristics to `SuspectStaleEpoch` upon model generation bump while Tier 0 Sovereign Invariants remain `ActiveVerified`.  
  5. *Bandit Three-Loss Eviction & Subject False-Positive Canary:* Verifies deterministic eviction on the 3rd consecutive full loss under the Laplace-floor Bandit model and confirms edges pointing to a protected subject service do not trigger false-positive Tier 0 blocks.  
  6. *Dual-Zone Working Memory Delta Isolation Canary:* Verifies mid-session working memory edits appear in Zone 2 `<working_memory_session_deltas>` while keeping the pinned Zone-1 snapshot byte-for-byte unchanged until explicit compaction.  
  7. *Crash-Safe Episode Lease Recovery & Matryoshka L2 Norm Canary:* Verifies 60-second atomic lease recovery after a worker crash, XML escaping in `<in_flight_unindexed_turns>`, and unit L2 re-normalization after 768-to-384 Matryoshka vector truncation.  
  8. *CompactionBench KV-Prefix Stability & Bi-Temporal Purity Canary:* Verifies `>= 85%` cumulative block-aligned Longest Common Prefix (`LCP_16`) KV-cache hit rate across 20 tool-heavy coding turns and enforces quadratic Bi-Temporal Purity Score (`BPS`) penalties whenever a superseded historical edge leaks into active recall.  
- **Target KPIs & Benchmarks:** Cuts active prompt footprint by 70% to 90% (3,500 to 7,000 tokens per turn), maintains sub-15ms p95 hybrid retrieval latency at 100k+ nodes, and targets 95%+ recall and action guidance across `LongMemEval-M` (1.5M tokens), `BEAM` (10M tokens), `CompactionBench`, and `MemoryArena`.

## User Experience & Elegance

- **Zero-Daemon Single-Binary Simplicity:** The entire memory engine compiles directly into the Rust binary with bundled SQLite, `FTS5`, `sqlite-vec`, and local ONNX embeddings (`fastembed`), requiring zero Docker containers, external graph servers, or Python sidecars.  
- **Invisible Zero-Latency Ingestion:** All entity extraction, ontology linking, opinion confidence updates, and scene clustering execute asynchronously over a bounded single-writer Tokio `mpsc` actor backed by an In-Flight Ring Buffer so user interactions never stall on memory writes.  
- **Calm, Sovereign Predictability:** Users state a hard architectural rule or preference once and trust that it will never be forgotten after context compaction, never be silently overridden by an LLM's pre-training weights, and never poison future model upgrades with obsolete workarounds.  
- **Transparent Epistemic Framing:** When an agent blocks a dependency due to a transitive conflict or flags a legacy heuristic after a model upgrade, it cites the exact sovereign rule and transitive path trace (`Candidate -> [REQUIRES_RUNTIME] -> Forbidden_Runtime`), making agent reasoning inspectable and trustworthy.