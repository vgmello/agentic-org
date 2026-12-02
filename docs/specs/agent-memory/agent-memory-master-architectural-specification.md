# agent-memory: Master End-to-End Architectural & Implementation Specification

## 1\. System Overview, 5-Subsystem Topology & 4-Layer Memory Taxonomy

### 1.1 Executive Architecture & Performance Targets

- **Standalone Single-Binary Engine:** `agent-memory` operates as an independent, domain-agnostic Rust binary and embeddable library that any autonomous agent runtime, CLI harness, or multi-agent organization (including `agentic-org`) can invoke without Docker containers, external graph servers, or Python sidecars.  
- **Token Efficiency & KV-Cache Stability:** The architecture reduces active per-turn prompt consumption by 70% to 90% (maintaining 3,500 to 7,000 tokens per turn and 450k to 750k cumulative tokens across 100 turns) while achieving an 85% to 95% KV prefix-cache hit rate.  
- **Sub-15ms In-Process Hybrid Latency:** Lexical BM25 (`FTS5`), exact SIMD vector search (`sqlite-vec`), and vector-seeded 2-hop graph traversal execute inside a single read-only SQLite transaction in 8 to 15 ms at p95 across 100k+ nodes with deterministic `Recall = 1.0`.

### 1.2 Five-Subsystem Rust Concurrency Topology

- **Subsystem 1 (Primary Orchestrator & Context Firewall):**  
  - **Zone 1 (Pinned KV Prefix):** Pins static agent instructions, self-edited Core Working Memory (1,000 to 3,000 tokens), and global Tier 0 Sovereign Invariants at Token 0, followed by prior conversation turns with deterministically pruned tool outputs.  
  - **Pre-Inference Push Gate:** Executes a mandatory sub-2ms check prior to LLM token generation to match candidate domain entities against Tier 0 Sovereign Invariants, 3-hop ontological dependencies, and active Foresight rules.  
  - **Zone 2 (Dynamic Tail):** Injects the token-budgeted `<epistemic_memory_context>` XML block (capped at 2,200 tokens) and `<in_flight_unindexed_turns>` ephemerally into the in-flight inference request and strips them when committing the completed turn to Zone 1 history so historical KV cache tensors remain valid.  
  - **Post-Turn Backward Tool-Output Pruner:** Employs High/Low Watermark Hysteresis (`high_watermark_tokens = 8,000`, `low_watermark_tokens = 3,000`, protecting the last 2 heavy `>= 400`\-byte tool outputs and sanitizing preview quotes/brackets) so Zone 1 KV prefix tensors are compacted in batch hysteresis steps rather than mutating on every turn.  
- **Subsystem 2 (Stateless Execution Delegate Pool):**  
  - Spawns ephemeral Tokio tasks (`tokio::spawn`) with disposable `Vec<ChatMessage>` buffers for noisy multi-step file searches, diagnostics, and log inspections.  
  - Absorbs 15,000 to 40,000 raw tool tokens in isolation and returns only a compact (\~300-token) typed JSON or Markdown synthesis to the primary orchestrator.  
- **Subsystem 3 (In-Flight Turn Ring Buffer & Async MPSC Librarian Actor):**  
  - Maintains a thread-safe `Arc<RwLock<VecDeque<InFlightEpisode>>>` ring buffer (capacity: 8 episodes) backed by a crash-safe SQLite `episodes` queue table (`extraction_status IN (1=Queued, 2=ProcessingLease, 3=Committed, 4=FailedDeadLetter)`) with 60-second atomic PID lease recovery, exposing completed turns across both long-running daemon sessions and short-lived CLI calls for immediate read-after-write consistency.  
  - Serializes all SQLite write transactions through a dedicated single-writer Tokio `mpsc` actor owning the sole read-write connection (`PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;`), while concurrent readers pull from a read-only pool (`r2d2` or `deadpool-sqlite`, `max_size = 8`).  
- **Subsystem 4 (Extraction, Audit & Verification Engine):**  
  - Runs local ONNX embedding (`fastembed` with 384-dim `BGESmallENV15`, or 768-dim `NomicEmbedTextV15` with Matryoshka truncation to 384 dimensions and L2 re-normalization to match `float[384] vec0` tables) and optional top-20 cross-encoder reranking (`BGERerankerBase`) inside `tokio::task::spawn_blocking` so SIMD tensor math never blocks the async Tokio reactor.  
  - Executes 3-tier entity resolution (exact alias lookup across inherited scope chain \[`session`, `project`, `role`, `global_org`\] so project edges link directly to global Sovereign Invariant nodes \-\> 64-permutation `blake3` MinHash 3-gram Jaccard similarity `>= 0.82` \-\> batched LLM tie-breaking), `Retain` 4-network extraction, 2PC commit/rollback coordination, Discounted Beta-Bernoulli Bandit updates, and Blind Counterfactual Model-Upgrade Auditing.  
- **Subsystem 5 (Embedded Single-File SQLite Storage Kernel & Day-0 Indexer):**  
  - Unifies `nodes`, `node_aliases`, `mem_scenes`, `vec_mem_scenes`, `memory_edges`, `prospective_watchpoints`, `fts_memory_edges`, `vec_memory_edges`, `episodes`, `working_memory_blocks`, and `cold_tool_blobs` in one database file, where both `fts_memory_edges` and `vec_memory_edges` are auto-synchronized via SQLite triggers that purge expired, invalidated, or tombstoned edges so historical edges never starve the k=40 vector KNN window.  
  - Includes a Day-0 Static Manifest Indexer that parses `Cargo.toml`, `package.json`, `tsconfig.json`, `docker-compose.yml`, `.sqlx`, and `ADR/*.md` files on workspace attach to seed initial ontological edges (`DEPENDS_ON`, `REQUIRES_RUNTIME`) and `blake3` file hashes in under 2 seconds with zero LLM tokens.

### 1.3 Four-Layer Behavioral Memory Taxonomy

- **Core Working Memory (Pinned KV Prefix RAM):** Backed by `working_memory_blocks` using the Dual-Zone Snapshot & Delta Protocol: `committed_content` is frozen at Token 0 (Zone 1\) at session start, while mid-session agent edits write to `staged_delta_content` (rendered in Zone 2 `<working_memory_session_deltas>`) and fold into Zone 1 only on session boundaries or batch watermark compactions so Token 0 never invalidates the historical KV cache.  
- **Episodic Memory (Append-Only Event Log):** Backed by the `episodes` table with atomic worker lease acquisition (`claim_next_episode_lease`) and provenance linking (`source_episode_ids_json`).  
- **Semantic Memory (Bi-Temporal Epistemic Property Graph):** Distilled facts, entity profiles, relationships, and time-bounded Foresight windows tracking real-world validity (`valid_at_ms`, `invalid_at_ms`) and transaction history (`created_at_ms`, `expired_at_ms`).  
- **Procedural Memory (Outcome-Verified Heuristics & Skills):** Reusable coding patterns, error-recovery playbooks, and framework recipes tagged with `creator_model_gen`, `stack_version_tag`, and empirical bandit utility scores.

---

## 2\. The 12 Core & Multi-Year Resilience Primitives

1. **Bi-Temporal Property Graph & EverMemOS Foresight Expiry:** Every edge tracks real-world domain validity (`valid_at_ms`, `invalid_at_ms`) alongside database transaction time (`created_at_ms`, `expired_at_ms`). Temporary plans or freezes set `is_foresight = 1` and an explicit `invalid_at_ms` timestamp so read queries automatically exclude expired states (`invalid_at_ms IS NULL OR invalid_at_ms > :now_ms`) while boosting active Foresight edges by `1.15x`.  
2. **Hindsight Four-Network Epistemic Classification & MemScenes:** Categorizes edges into `World` (`1`, objective facts), `Experience` (`2`, first-person agent actions), `Opinion` (`3`, evolving preferences with damped confidence `c in [0.0, 1.0]`), and `Observation` (`4`, preference-neutral entity summaries). Related facts assimilate into `MemScene` clusters via online `O(D)` L2-normalized centroid updates when `sqlite-vec` cosine distance `d(u, v) = 1.0 - cos(u, v) <= 0.22` (cosine similarity `>= 0.78`) after applying unit L2 re-normalization (`||v||_2 = 1.0`) to 384-dim vectors.  
3. **Four-Way Hybrid Reciprocal Rank Fusion (RRF) Recall:** Fuses lexical BM25 (`FTS5`, weight `1.15`), semantic vector similarity (`sqlite-vec`, weight `1.00`), and 2-hop graph traversal (`weight 1.20`) using RRF (`k = 60`) multiplied by confidence, bandit utility, Foresight boost, and lifecycle penalties.  
4. **Defeasible Authority Tiers (Epistemic Precedence Hierarchy):**  
   - **Tier 0 (`authority_tier = 4`, Sovereign Invariant):** Hard user laws, allergies, security mandates, and architectural bans (`ABSOLUTE_OVERRIDE`) that unconditionally override LLM parametric knowledge and are immune to model-upgrade decay or bandit eviction.  
   - **Tier 1 (`authority_tier = 3`, Environment Fact):** Verified bi-temporal system state and active Foresight intervals (`GROUND_TRUTH`).  
   - **Tier 2 (`authority_tier = 2`, Damped Preference):** Soft stylistic and architectural priors (`WEIGHTED_PRIOR`).  
   - **Tier 3 (`authority_tier = 1`, Procedural Heuristic):** Model-era workarounds and framework patterns (`ADVISORY` or `CRITICAL_EVALUATION_REQUIRED`) subject to model-upgrade quarantine and bandit eviction.  
5. **Push-Based Pre-Inference Constraint Gating:** Runs a mandatory pre-inference check before token generation to pin matching Tier 0 Sovereign Invariants and active Foresight rules into the prompt even when the LLM has high parametric confidence.  
6. **Transitive Ontological Subsumption ("The New Peanut Detector"):** Requires every newly introduced tool, library, service, or concept to link to parent ontology nodes via structural predicates (`IS_A`, `CONTAINS`, `REQUIRES_RUNTIME`, `DEPENDS_ON`, `USES_PROTOCOL`). A 3-hop recursive SQLite CTE resolves ontological hops across the inherited scope chain (session, project, role, global\_org) by `node_id` and normalized canonical entity name, matching strictly against the forbidden target entity (`inv.object_id = n_target.id`) on active invariants (`lifecycle_state = 2`) to prevent false-positive blocks when a module depends on the protected subject service itself, connecting project dependencies transitively to `global_org` Tier 0 Sovereign Invariants (`is_hard_negative = 1`) and injecting `<transitive_conflict_alerts precedence="HARD_BLOCK">`.  
7. **Epoch-Tagged Leases & Blind Counterfactual Model-Upgrade Auditing:** Tags Tier 3 heuristics with `creator_model_gen` and `stack_version_tag`. On an LLM or stack upgrade, older Tier 3 rows transition to `SuspectStaleEpoch` (`audit_state = 2`) and `ProbationDecayed` (`lifecycle_state = 3`). A background Counterfactual Auditor forces the upgraded model to generate a blind zero-shot baseline solution first, evaluates the counterfactual harm delta, and either tombstones (`DeprecatedByUpgrade`, `audit_state = 3`), rewrites (`REWRITE_FOR_NEW_EPOCH`), or retains (`RETAIN_VERIFIED`) the heuristic.  
8. **Epistemic Trust Rings & Provenance Taint Tracking:** Enforces hardware-style protection rings on all ingested inputs:  
   - **Ring 0 (`trust_ring = 0`, Authenticated Human Principal):** Max `authority_tier = 4`; sole authority able to create, modify, or revoke Tier 0 Sovereign Invariants.  
   - **Ring 1 (`trust_ring = 1`, Deterministic System Oracle):** Max `authority_tier = 3`; compiler, test runner, and git/DB introspection; mutates Tier 1 facts and drives 2PC commit/abort transitions.  
   - **Ring 2 (`trust_ring = 2`, Internal Agent Synthesis):** Max `authority_tier = 2`; capped at Tier 2 Preferences and Tier 3 Procedural Heuristics.  
   - **Ring 3 (`trust_ring = 3`, Untrusted External Content):** Max `authority_tier = 1`; web scrapes, external docs, and logs; barred from invalidating Ring 0, 1, or 2 edges.  
9. **Two-Phase Commit (2PC) Staging & Discounted Beta-Bernoulli Bandit Eviction:**  
   - **2PC Write Staging:** New Tier 2/3 memories enter SQLite in `StagedProposed` (`lifecycle_state = 1`) bound to `staged_trajectory_id`, promoting to `CommittedActive` (`2`) only on Ring 0/1 verification success, or rolling back to `AbortedRolledBack` (`5`) on failure or 30-minute timeout.  
   - **Discounted Beta-Bernoulli Mathematical Model:**  
     - Base Laplace prior floor: `alpha_base = 1.0, beta_base = 1.0`; optimistic commit initialization: `alpha_0 = 2.0, beta_0 = 1.0 => mu_0 = 0.667`.  
     - Exponentially discounted update toward Laplace floor (decay `gamma = 0.97`, asymmetric loss penalty `kappa = 1.50`, attribution `a_m in {0.0, 0.25, 1.0}`, outcome `y in {0, 1}`): `alpha_m(t) = 1.0 + gamma * (alpha_m(t-1) - 1.0) + a_m * ybeta_m(t)  = 1.0 + gamma * (beta_m(t-1)  - 1.0) + a_m * (1 - y) * kappa`  
     - Effective post-commit sample weight, posterior mean, and standard error: `n_eff = max(0.0, (alpha_m + beta_m) - 3.0)mu_m = alpha_m / (alpha_m + beta_m)sigma_m = sqrt((alpha_m * beta_m) / ((alpha_m + beta_m)^2 * (alpha_m + beta_m + 1)))`  
     - UCB retrieval utility multiplier (`c_explore = 0.80`): `U_UCB(m) = clamp(mu_m + c_explore * sigma_m * sqrt(ln(1 + T_scene)), 0.10, 1.35)`  
     - Probation demotion (`State 2 -> State 3`): triggers when `n_eff >= 2.0 AND mu_m < 0.45` (applies a `0.50x` RRF penalty; promotes back to State 2 after 2 consecutive wins with `mu_m >= 0.45`).  
     - Hard 80% one-sided survival bound eviction (`State 2/3 -> State 4 [EvictedTombstoned]`): triggers when `authority_tier <= 2 AND n_eff >= 4.0 AND UCB_survive(m) = mu_m + 0.8416 * sigma_m < 0.40` (evicting a newly committed memory on its 3rd consecutive full loss where `n_eff = 4.28` and `UCB_survive = 0.3915`).  
10. **Merkle / Blake3 File & AST Content-Hash Anchoring:** Attaches `(anchor_file_path, anchor_ast_symbol, anchor_blake3_hash)` pointers to code facts so sub-millisecond filesystem checks during recall detect out-of-band IDE edits.  
11. **Prospective Memory via Event-Condition-Action (ECA) Watchpoints:** Stores deferred obligations ("next time we touch module X, do Y") in `prospective_watchpoints` keyed on `trigger_entity_id`, `trigger_file_glob`, or `trigger_tool_name`.  
12. **Four-Level Lexical Scope Chains & Graph Lineage Morphisms:**  
    - **Lexical Scope Hierarchy:** Partitions `bank_id` across `global_org -> role:<archetype_id> -> proj:<project_id> -> session:<trajectory_id>` with single-query `IN (...)` read overlays and Copy-on-Write (CoW) promotion of verified project heuristics (`alpha_wins >= 6.0, mu_m >= 0.80`, zero hardcoded project entity names) up to `Role_Skill` scope.  
    - **Graph Lineage Morphisms:** Tracks multi-year architectural refactors via `SPLIT_INTO`, `MERGED_INTO`, and `RENAMED_TO` edges so historical multi-hop queries resolve cleanly across service splits and renames.

---

## 3\. Complete SQLite DDL Schema & Core Queries

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS nodes (
    id TEXT PRIMARY KEY,
    bank_id TEXT NOT NULL,
    name TEXT NOT NULL,
    entity_kind TEXT NOT NULL,
    summary_observation TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_nodes_bank_name ON nodes(bank_id, name);

CREATE TABLE IF NOT EXISTS node_aliases (
    alias TEXT NOT NULL,
    bank_id TEXT NOT NULL,
    node_id TEXT NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
    PRIMARY KEY (bank_id, alias)
);

CREATE TABLE IF NOT EXISTS mem_scenes (
    id TEXT PRIMARY KEY,
    bank_id TEXT NOT NULL,
    theme_summary TEXT NOT NULL,
    member_count INTEGER NOT NULL DEFAULT 1,
    total_scene_trials INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_mem_scenes_bank
    ON mem_scenes(bank_id, updated_at_ms DESC);

CREATE VIRTUAL TABLE IF NOT EXISTS vec_mem_scenes USING vec0(
    scene_id TEXT PRIMARY KEY,
    bank_id TEXT PARTITION KEY,
    centroid float[384] distance_metric=cosine
);

CREATE TABLE IF NOT EXISTS memory_edges (
    id TEXT PRIMARY KEY,
    bank_id TEXT NOT NULL,
    scene_id TEXT REFERENCES mem_scenes(id) ON DELETE SET NULL,
    network INTEGER NOT NULL CHECK (network IN (1, 2, 3, 4)),
    authority_tier INTEGER NOT NULL DEFAULT 3 CHECK (authority_tier IN (1, 2, 3, 4)),
    is_hard_negative INTEGER NOT NULL DEFAULT 0 CHECK (is_hard_negative IN (0, 1)),
    trust_ring INTEGER NOT NULL DEFAULT 2 CHECK (trust_ring IN (0, 1, 2, 3)),
    audit_state INTEGER NOT NULL DEFAULT 1 CHECK (audit_state IN (1, 2, 3)),
    creator_model_gen INTEGER NOT NULL DEFAULT 1,
    stack_version_tag TEXT,
    lifecycle_state INTEGER NOT NULL DEFAULT 2 CHECK (lifecycle_state IN (1, 2, 3, 4, 5)),
    staged_trajectory_id TEXT,
    alpha_wins REAL NOT NULL DEFAULT 2.0,
    beta_losses REAL NOT NULL DEFAULT 1.0,
    total_retrievals INTEGER NOT NULL DEFAULT 0,
    subject_id TEXT NOT NULL REFERENCES nodes(id),
    predicate TEXT NOT NULL,
    object_id TEXT NOT NULL REFERENCES nodes(id),
    canonical_claim TEXT NOT NULL,
    is_foresight INTEGER NOT NULL DEFAULT 0 CHECK (is_foresight IN (0, 1)),
    valid_at_ms INTEGER NOT NULL,
    invalid_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    expired_at_ms INTEGER,
    confidence REAL NOT NULL DEFAULT 1.0 CHECK (confidence >= 0.0 AND confidence <= 1.0),
    support_count INTEGER NOT NULL DEFAULT 1,
    contradiction_count INTEGER NOT NULL DEFAULT 0,
    last_evaluated_ms INTEGER NOT NULL,
    source_episode_ids_json TEXT NOT NULL DEFAULT '[]',
    anchor_file_path TEXT,
    anchor_ast_symbol TEXT,
    anchor_blake3_hash TEXT
);

CREATE INDEX IF NOT EXISTS idx_edges_active_bitemporal
    ON memory_edges(bank_id, lifecycle_state, authority_tier, subject_id, object_id, valid_at_ms, invalid_at_ms)
    WHERE expired_at_ms IS NULL;

CREATE INDEX IF NOT EXISTS idx_edges_active_foresight
    ON memory_edges(bank_id, invalid_at_ms)
    WHERE expired_at_ms IS NULL AND is_foresight = 1;

CREATE TABLE IF NOT EXISTS prospective_watchpoints (
    id TEXT PRIMARY KEY,
    bank_id TEXT NOT NULL,
    trigger_entity_id TEXT REFERENCES nodes(id),
    trigger_file_glob TEXT,
    trigger_tool_name TEXT,
    obligation_claim TEXT NOT NULL,
    is_one_shot INTEGER NOT NULL DEFAULT 1 CHECK (is_one_shot IN (0, 1)),
    created_at_ms INTEGER NOT NULL,
    fulfilled_at_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_watchpoints_active
    ON prospective_watchpoints(bank_id, trigger_entity_id, trigger_tool_name)
    WHERE fulfilled_at_ms IS NULL;

CREATE VIRTUAL TABLE IF NOT EXISTS fts_memory_edges USING fts5(
    edge_id UNINDEXED,
    bank_id UNINDEXED,
    predicate,
    canonical_claim,
    tokenize = 'porter unicode61'
);


CREATE TRIGGER IF NOT EXISTS trg_edges_ai AFTER INSERT ON memory_edges

WHEN new.expired_at_ms IS NULL AND new.lifecycle_state IN (1, 2, 3) AND new.audit_state IN (1, 2) BEGIN
    INSERT INTO fts_memory_edges(edge_id, bank_id, predicate, canonical_claim)
    VALUES (new.id, new.bank_id, new.predicate, new.canonical_claim);
END;


CREATE TRIGGER IF NOT EXISTS trg_edges_au AFTER UPDATE OF canonical_claim, expired_at_ms, lifecycle_state, audit_state ON memory_edges BEGIN
    DELETE FROM fts_memory_edges WHERE edge_id = old.id;
    INSERT INTO fts_memory_edges(edge_id, bank_id, predicate, canonical_claim)
    SELECT new.id, new.bank_id, new.predicate, new.canonical_claim

    WHERE new.expired_at_ms IS NULL AND new.lifecycle_state IN (1, 2, 3) AND new.audit_state IN (1, 2);
END;

CREATE VIRTUAL TABLE IF NOT EXISTS vec_memory_edges USING vec0(
    edge_id TEXT PRIMARY KEY,
    bank_id TEXT PARTITION KEY,
    embedding float[384] distance_metric=cosine
);
CREATE TRIGGER IF NOT EXISTS trg_vec_edges_au_cleanup
AFTER UPDATE OF expired_at_ms, lifecycle_state, audit_state ON memory_edges
WHEN new.expired_at_ms IS NOT NULL OR new.lifecycle_state IN (4, 5) OR new.audit_state = 3 BEGIN
    DELETE FROM vec_memory_edges WHERE edge_id = old.id;
END;


CREATE TABLE IF NOT EXISTS episodes (
    id TEXT PRIMARY KEY,
    bank_id TEXT NOT NULL,
    trajectory_id TEXT,
    trust_ring INTEGER NOT NULL DEFAULT 2 CHECK (trust_ring IN (0, 1, 2, 3)),
    raw_transcript TEXT NOT NULL,
    extraction_status INTEGER NOT NULL DEFAULT 1 CHECK (extraction_status IN (1, 2, 3, 4)),
    retry_count INTEGER NOT NULL DEFAULT 0,
    claimed_by_pid INTEGER,
    claimed_at_ms INTEGER,
    last_error TEXT,
    created_at_ms INTEGER NOT NULL,
    indexed_at_ms INTEGER
);

CREATE INDEX IF NOT EXISTS idx_episodes_inflight_queue
    ON episodes(bank_id, extraction_status, created_at_ms ASC)
    WHERE extraction_status IN (1, 2, 4);

CREATE TABLE IF NOT EXISTS working_memory_blocks (
    bank_id TEXT NOT NULL,
    section_key TEXT NOT NULL,
    committed_content TEXT NOT NULL DEFAULT '',
    staged_delta_content TEXT,
    committed_tokens INTEGER NOT NULL DEFAULT 0,
    staged_tokens INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (bank_id, section_key)
);

CREATE TABLE IF NOT EXISTS cold_tool_blobs (
    sha256_hex TEXT PRIMARY KEY,
    bank_id TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    tool_call_id TEXT,
    raw_byte_len INTEGER NOT NULL,
    line_count INTEGER NOT NULL,
    raw_content TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    expires_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_cold_blobs_expiry
    ON cold_tool_blobs(expires_at_ms);
```

---

## 4\. The 4 Query-Side Benchmark Closers

1. **Closer 1 (Structured SQL Aggregation Escape Hatch):** Routes prompts containing global counting, exhaustive listing, or timeline intent markers (`how many`, `count`, `every time`, `list all`, `chronological`, `timeline of`) to relational SQLite `COUNT(*) OVER (PARTITION BY e.predicate)` and `ORDER BY e.valid_at_ms ASC` queries rather than Top-K RRF chunks.  
2. **Closer 2 (Two-Stage Relative Temporal Anchor Resolution):** Resolves relative temporal clauses ("the week after the Redis rollback") by querying `fts_memory_edges` for the anchor timestamp `t_anchor` in Pass 1 and executing bounded temporal window recall `WHERE e.valid_at_ms BETWEEN :window_start_ms AND :window_end_ms` in Pass 2\.  
3. **Closer 3 (Vector-Seeded Spreading Activation):** Seeds the 2-hop graph CTE directly from `subject_id` and `object_id` of the top-5 `sqlite-vec` semantic matches whenever a prompt describes symptoms with zero explicit entity names.  
4. **Closer 4 (Background Connected-Component Entity Consolidation):** Periodic `Reflect` jobs merge synonym nodes sharing the same `entity_kind` (`cosine > 0.88`), repoint active edges, register old names in `node_aliases`, and insert a `MERGED_INTO` lineage morphism edge.

---

## 5\. Rust Traits, Domain Structs & Verification Canaries

- **Core Traits & Types:**`TokenEstimator`, `AuthorityTier` (`1..=4`), `UpgradeAuditState` (`1..=3`), `MemoryLifecycleState` (`1..=5`), `EpistemicNetwork` (`1..=4`), `ExtractionLlmClient`, `WorkingMemoryManager`, `VirtualSimClock`, `KvCacheTurnTelemetry`, `QueryEvalMetrics`, and `AgentMemoryCliCommand` (`recall`, `check-conflicts`, `retain`, `commit-2pc`, `watchpoint`, `working-memory`, `inspect-blob`, `audit-upgrade`, `bootstrap-manifest`, `daemon`, `worker`, `bench`).  
- **Eight Zero-LLM `cargo test` CI Canaries:**  
  1. `canary_1_transitive_new_peanut_conflict_detection`  
  2. `canary_2_foresight_auto_expiry_without_write_mutation`  
  3. `canary_3_bitemporal_contradiction_and_point_in_time_history_audit`  
  4. `canary_4_model_upgrade_quarantines_heuristics_but_preserves_sovereign_invariants`  
  5. `canary_5_bandit_three_loss_eviction_and_no_subject_false_positive`  
  6. `canary_6_dual_zone_working_memory_delta_isolation_and_compaction`  
  7. `canary_7_crash_safe_episode_lease_recovery_and_matryoshka_l2_norm`  
  8. `canary_8_compaction_bench_kv_prefix_stability_and_bitemporal_purity`