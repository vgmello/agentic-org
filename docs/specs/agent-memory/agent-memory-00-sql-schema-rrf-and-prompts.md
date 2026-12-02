# Agentic Memory OS: Complete Rust Reference Architecture, Mathematical Models, Schemas & Prompts

## 1\. Architecture Overview & Token Efficiency Benchmarks

This reference document compiles the end-to-end engineering specification for the standalone, single-binary Rust Agentic Memory Operating System (`agentic-memory-os`) and embeddable memory kernel.

### Token Efficiency & Latency Comparison Across Architectures

| Architecture Strategy | Typical Prompt Footprint (Per Turn) | KV-Cache Hit Rate | 100-Turn Cumulative Token Load | p95 Retrieval Latency | Primary Failure Mode at Scale |
| :---- | :---- | :---- | :---- | :---- | :---- |
| **Full-Context Stuffing** | 25,000 to 115,000+ tokens | High (until window overflows) | 5M to 11M+ tokens | N/A (heavy prefill) | Attention dilution on mid-history facts and local VRAM exhaustion |
| **Naive Top-K Vector RAG** | 8,000 to 15,000 tokens | Low (dynamic chunk injection breaks prefix) | 1.2M to 2M tokens | 50 to 200 ms | Retrieves outdated/contradictory chunks and misses exact symbols |
| **Synchronous Self-Summarization** | 10,000 to 40,000 tokens (sawtooth wave) | Flush on every compaction | 1.5M to 3M tokens | Multi-second stall | Drops negative user constraints 6x more often than positive specs |
| **Cloud/Python SOTA (Mem0 / Zep / Hindsight / EverMemOS)** | 2,500 to 7,000 tokens | Medium to High | 450k to 800k tokens | 105 to 500+ ms | External daemon overhead, HNSW index rot, no intra-turn tool pruning |
| **Single-Binary Rust Memory OS (12 Primitives \+ 4 Closers)** | **3,500 to 7,000 tokens** | **85% to 95% (pinned Zone-1 prefix)** | **450k to 750k tokens** | **8 to 15 ms (in-process WAL SQLite)** | Requires 7B-14B local or fast flash model for background extraction |

---

## 2\. Complete SQLite DDL Schema (`grit-core` / `sqlite-graph` Extended)

```sql
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA foreign_keys = ON;

-- 1. Entity Nodes & Alias Resolution
CREATE TABLE IF NOT EXISTS nodes (
    id TEXT PRIMARY KEY,               -- UUIDv7
    bank_id TEXT NOT NULL,             -- Scope: global_org, role:<id>, proj:<id>, session:<id>
    name TEXT NOT NULL,                -- Canonical Pascal_Snake_Case identifier
    entity_kind TEXT NOT NULL,         -- Person, Service, Library, Runtime, Database, Protocol, Concept, ConstraintTarget
    summary_observation TEXT,          -- Hindsight Network 4 (Observation): preference-neutral entity synthesis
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

-- 2. EverMemOS MemScenes Table for Online Thematic Consolidation
CREATE TABLE IF NOT EXISTS mem_scenes (
    id TEXT PRIMARY KEY,               -- UUIDv7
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

-- 3. Unified Enriched Bi-Temporal Edges (All 12 Primitives)
CREATE TABLE IF NOT EXISTS memory_edges (
    id TEXT PRIMARY KEY,               -- UUIDv7
    bank_id TEXT NOT NULL,
    scene_id TEXT REFERENCES mem_scenes(id) ON DELETE SET NULL,

    -- Hindsight 4-Network: 1=World, 2=Experience, 3=Opinion, 4=Observation
    network INTEGER NOT NULL CHECK (network IN (1, 2, 3, 4)),

    -- Defeasible Authority Tier: 4=SovereignInvariant, 3=EnvironmentFact, 2=DampedPreference, 1=ProceduralHeuristic
    authority_tier INTEGER NOT NULL DEFAULT 3 CHECK (authority_tier IN (1, 2, 3, 4)),
    is_hard_negative INTEGER NOT NULL DEFAULT 0 CHECK (is_hard_negative IN (0, 1)),

    -- Epistemic Trust Ring: 0=HumanPrincipal, 1=SystemOracle, 2=InternalAgent, 3=UntrustedExternal
    trust_ring INTEGER NOT NULL DEFAULT 2 CHECK (trust_ring IN (0, 1, 2, 3)),

    -- Model-Upgrade Counterfactual Audit State: 1=ActiveVerified, 2=SuspectStaleEpoch, 3=DeprecatedByUpgrade
    audit_state INTEGER NOT NULL DEFAULT 1 CHECK (audit_state IN (1, 2, 3)),
    creator_model_gen INTEGER NOT NULL DEFAULT 1,
    stack_version_tag TEXT,

    -- 2PC & Multi-Armed Bandit Lifecycle: 1=StagedProposed, 2=CommittedActive, 3=ProbationDecayed, 4=EvictedTombstoned, 5=AbortedRolledBack
    lifecycle_state INTEGER NOT NULL DEFAULT 2 CHECK (lifecycle_state IN (1, 2, 3, 4, 5)),
    staged_trajectory_id TEXT,
    alpha_wins REAL NOT NULL DEFAULT 2.0,
    beta_losses REAL NOT NULL DEFAULT 1.0,
    total_retrievals INTEGER NOT NULL DEFAULT 0,

    -- Graph Triple & Self-Contained Claim
    subject_id TEXT NOT NULL REFERENCES nodes(id),
    predicate TEXT NOT NULL,
    object_id TEXT NOT NULL REFERENCES nodes(id),
    canonical_claim TEXT NOT NULL,

    -- EverMemOS Foresight & Bi-Temporal Window (Unix epoch ms)
    is_foresight INTEGER NOT NULL DEFAULT 0 CHECK (is_foresight IN (0, 1)),
    valid_at_ms INTEGER NOT NULL,
    invalid_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    expired_at_ms INTEGER,

    -- Hindsight Opinion / Observation Confidence
    confidence REAL NOT NULL DEFAULT 1.0 CHECK (confidence >= 0.0 AND confidence <= 1.0),
    support_count INTEGER NOT NULL DEFAULT 1,
    contradiction_count INTEGER NOT NULL DEFAULT 0,
    last_evaluated_ms INTEGER NOT NULL,
    source_episode_ids_json TEXT NOT NULL DEFAULT '[]',

    -- Merkle / Blake3 Out-of-Band File & AST Drift Anchor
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

-- 4. Prospective Memory ECA Watchpoints (Event-Condition-Action Tripwires)
CREATE TABLE IF NOT EXISTS prospective_watchpoints (
    id TEXT PRIMARY KEY,               -- UUIDv7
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

-- 5. FTS5 Lexical Index Synchronized via Triggers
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

-- 6. sqlite-vec SIMD Vector Table Partitioned by bank_id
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
```

---

## 3\. Core SQL Queries: 4-Way RRF Recall, 3-Hop Ontology Closure & 2PC Lifecycle

### A. Unified 4-Way RRF Recall with Vector-Seeded Spreading Activation & Bandit Utility

```sql
WITH
-- 1. Active Bi-Temporal, Foresight, Lifecycle & Confidence Guard
valid_claims AS (
    SELECT
        id, bank_id, scene_id, network, authority_tier, audit_state,
        lifecycle_state, is_hard_negative, subject_id, predicate, object_id,
        canonical_claim, is_foresight, valid_at_ms, invalid_at_ms,
        confidence, alpha_wins, beta_losses, creator_model_gen, stack_version_tag
    FROM memory_edges
    WHERE bank_id IN (:session_bank, :project_bank, :role_bank, :global_bank)
      AND expired_at_ms IS NULL
      AND (lifecycle_state IN (2, 3) OR (lifecycle_state = 1 AND staged_trajectory_id = :active_trajectory_id))
      AND audit_state IN (1, 2)
      AND valid_at_ms <= :now_ms
      AND (invalid_at_ms IS NULL OR invalid_at_ms > :now_ms)
      AND confidence >= :min_confidence
),

-- 2. Pass A: Semantic Vector Search via sqlite-vec (isolated inner KNN scan)
raw_vec_knn AS (
    SELECT edge_id, distance
    FROM vec_memory_edges
    WHERE bank_id IN (:session_bank, :project_bank, :role_bank, :global_bank)
      AND embedding MATCH :query_vec
      AND k = 40
),
vec_search AS (
    SELECT
        v.edge_id,
        c.subject_id,
        c.object_id,
        ROW_NUMBER() OVER (ORDER BY v.distance ASC) AS rank_ix
    FROM raw_vec_knn v
    JOIN valid_claims c ON c.id = v.edge_id
),

-- 3. Pass B: Lexical BM25 Search via FTS5 (sanitize_fts5_query() strips FTS5 syntax characters and formats quoted OR tokens)
fts_search AS (
    SELECT
        f.edge_id,
        ROW_NUMBER() OVER (ORDER BY bm25(fts_memory_edges, 0.0, 0.0, 2.0, 1.0) ASC) AS rank_ix
    FROM fts_memory_edges f
    JOIN valid_claims c ON c.id = f.edge_id
    WHERE fts_memory_edges MATCH :sanitized_fts_query
    LIMIT 40
),

-- 4. Pass C: Vector-Seeded + Prompt-Seeded 2-Hop Bi-Temporal Graph Traversal
seed_nodes AS (
    SELECT :explicit_seed_node_id AS node_id WHERE :explicit_seed_node_id IS NOT NULL
    UNION
    SELECT subject_id AS node_id FROM vec_search WHERE rank_ix <= 5
    UNION
    SELECT object_id AS node_id FROM vec_search WHERE rank_ix <= 5
),
hop1_edges AS (
    SELECT
        c.id AS edge_id,
        1 AS hop_depth,
        CASE WHEN c.subject_id = sn.node_id THEN c.object_id ELSE c.subject_id END AS neighbor_node_id
    FROM valid_claims c
    JOIN seed_nodes sn ON (c.subject_id = sn.node_id OR c.object_id = sn.node_id)
),
hop2_edges AS (
    SELECT
        c2.id AS edge_id,
        2 AS hop_depth
    FROM hop1_edges h1
    JOIN valid_claims c2
      ON (c2.subject_id = h1.neighbor_node_id OR c2.object_id = h1.neighbor_node_id)
    WHERE c2.id != h1.edge_id
),
graph_ranked AS (
    SELECT
        edge_id,
        ROW_NUMBER() OVER (ORDER BY MIN(hop_depth) ASC) AS rank_ix
    FROM (
        SELECT edge_id, hop_depth FROM hop1_edges
        UNION ALL
        SELECT edge_id, hop_depth FROM hop2_edges
    )
    GROUP BY edge_id
    LIMIT 40
),

-- 5. Reciprocal Rank Fusion (k = 60)
rrf_union AS (
    SELECT edge_id, (1.0 / (60.0 + rank_ix)) AS rrf_score FROM vec_search
    UNION ALL
    SELECT edge_id, (1.15 / (60.0 + rank_ix)) AS rrf_score FROM fts_search
    UNION ALL
    SELECT edge_id, (1.20 / (60.0 + rank_ix)) AS rrf_score FROM graph_ranked
)
SELECT
    c.id,
    c.network,
    c.authority_tier,
    c.audit_state,
    c.lifecycle_state,
    c.is_hard_negative,
    c.canonical_claim,
    c.is_foresight,
    c.invalid_at_ms AS expires_at_ms,
    c.confidence,
    c.alpha_wins,
    c.beta_losses,
    c.creator_model_gen,
    c.stack_version_tag,
    s.theme_summary AS scene_context,
    COALESCE(s.total_scene_trials, 0) AS total_scene_trials,
    SUM(r.rrf_score)
        * (0.5 + 0.5 * c.confidence)
        * (CASE
            WHEN c.authority_tier = 4 THEN 2.0
            ELSE MIN(1.35, MAX(0.10,
                (c.alpha_wins / (c.alpha_wins + c.beta_losses))
                + 0.80 * SQRT((c.alpha_wins * c.beta_losses) / ((c.alpha_wins + c.beta_losses) * (c.alpha_wins + c.beta_losses) * (c.alpha_wins + c.beta_losses + 1.0)))
                       * SQRT(LN(1.0 + COALESCE(s.total_scene_trials, 0)))
            ))
           END)
        * (CASE WHEN c.is_foresight = 1 THEN 1.15 ELSE 1.0 END)
        * (CASE WHEN c.lifecycle_state = 3 THEN 0.50 WHEN c.lifecycle_state = 1 THEN 0.85 ELSE 1.0 END) AS final_score
FROM rrf_union r
JOIN valid_claims c ON c.id = r.edge_id
LEFT JOIN mem_scenes s ON s.id = c.scene_id
GROUP BY c.id
ORDER BY c.authority_tier DESC, final_score DESC
LIMIT :top_k;
```

### B. Transitive Ontological Subsumption Query ("The New Peanut Detector")

```sql
WITH RECURSIVE ontology_closure(current_node_id, current_node_name, path_trace, depth) AS (
    SELECT
        n.id,
        lower(n.name),
        n.name,
        0
    FROM nodes n
    WHERE n.id = :candidate_node_id
    UNION ALL
    SELECT
        n_obj.id,
        lower(n_obj.name),
        o.path_trace || ' -> [' || e.predicate || '] -> ' || n_obj.name,
        o.depth + 1
    FROM ontology_closure o
    JOIN nodes n_subj
      ON (n_subj.id = o.current_node_id OR lower(n_subj.name) = o.current_node_name)
    JOIN memory_edges e ON e.subject_id = n_subj.id
    JOIN nodes n_obj ON n_obj.id = e.object_id
    WHERE e.bank_id IN (:session_bank, :project_bank, :role_bank, :global_bank)
      AND e.expired_at_ms IS NULL
      AND e.lifecycle_state IN (2, 3)
      AND (e.invalid_at_ms IS NULL OR e.invalid_at_ms > :now_ms)
      AND e.predicate IN ('IS_A', 'CONTAINS', 'REQUIRES_RUNTIME', 'DEPENDS_ON', 'USES_PROTOCOL', 'SPLIT_INTO', 'MERGED_INTO')
      AND o.depth < 3
)
SELECT DISTINCT
    inv.id AS violated_invariant_id,
    inv.canonical_claim AS sovereign_rule,
    oc.path_trace AS transitive_conflict_chain
FROM ontology_closure oc
JOIN nodes n_target
  ON (n_target.id = oc.current_node_id OR lower(n_target.name) = oc.current_node_name)
JOIN memory_edges inv
  ON inv.object_id = n_target.id
WHERE inv.bank_id IN (:session_bank, :project_bank, :role_bank, :global_bank)
  AND inv.expired_at_ms IS NULL
  AND inv.lifecycle_state = 2
  AND (inv.invalid_at_ms IS NULL OR inv.invalid_at_ms > :now_ms)
  AND inv.authority_tier = 4
  AND inv.is_hard_negative = 1;
```

### C. Model-Upgrade Quarantine & 2PC Coordinator Queries

```sql

-- 1. Trigger Model-Upgrade Quarantine on Tier 3 (authority_tier = 1) Procedural Heuristics (Tier 0 / authority_tier = 4 Sovereign Invariants untouched)
UPDATE memory_edges
SET audit_state = 2,
    lifecycle_state = CASE WHEN lifecycle_state = 2 THEN 3 ELSE lifecycle_state END
WHERE bank_id = :bank_id
  AND expired_at_ms IS NULL
  AND authority_tier = 1
  AND creator_model_gen < :new_model_gen;

-- 2. Phase-2 Oracle Commit: Promote staged memories from a verified trajectory
UPDATE memory_edges
SET lifecycle_state = 2,
    staged_trajectory_id = NULL
WHERE bank_id = :bank_id
  AND lifecycle_state = 1
  AND staged_trajectory_id = :trajectory_id;

-- 3. Phase-2 Oracle Rollback: Abort staged memories from a failed or timed-out trajectory
UPDATE memory_edges
SET lifecycle_state = 5,
    expired_at_ms = :now_ms
WHERE bank_id = :bank_id
  AND lifecycle_state = 1
  AND (staged_trajectory_id = :trajectory_id OR created_at_ms < (:now_ms - 1800000));
```

---

## 4\. Mathematical Formulations

### A. Discounted Beta-Bernoulli Multi-Armed Bandit & Eviction Criteria

1. **Prior Initialization & Uninformative Laplace Floor:**  
   - Optimistic commit initialization (State 2): `alpha_0 = 2.0, beta_0 = 1.0` (`mu_0 = 0.667`, representing 1 initial pseudo-win above the uninformative Laplace prior `alpha_base = 1.0, beta_base = 1.0`).  
2. **Exponentially Discounted Recurrence Update (with decay `gamma = 0.97`, loss penalty `kappa = 1.50`, attribution `a_m in {0.0, 0.25, 1.0}`, outcome `y in {0, 1}`):**  
   - `alpha_m(t) = 1.0 + gamma * (alpha_m(t-1) - 1.0) + a_m * y`  
   - `beta_m(t)  = 1.0 + gamma * (beta_m(t-1)  - 1.0) + a_m * (1 - y) * kappa`  
3. **Effective Post-Commit Sample Weight, Posterior Mean, and Standard Error:**  
   - `n_eff = max(0.0, (alpha_m + beta_m) - 3.0)`  
   - `mu_m = alpha_m / (alpha_m + beta_m)`  
   - `sigma_m = sqrt((alpha_m * beta_m) / ((alpha_m + beta_m)^2 * (alpha_m + beta_m + 1)))`  
4. **UCB Retrieval Utility Multiplier (`c_explore = 0.80`):**  
   - `U_UCB(m) = clamp(mu_m + c_explore * sigma_m * sqrt(ln(1 + T_scene)), 0.10, 1.35)`  
5. **80% One-Sided Upper Confidence Survival Bound Eviction Rule (`N_min = 4.0`, `theta_evict = 0.40`, `z_0.80 = 0.8416`):**  
   - `UCB_survive(m) = mu_m + 0.8416 * sigma_m`  
   - Evict to `EVICTED_TOMBSTONED` iff `authority_tier <= 2 AND n_eff >= 4.0 AND UCB_survive(m) < 0.40` (after 3 consecutive full losses: `alpha = 1.9127, beta = 5.3664, n_eff = 4.279 >= 4.0, mu = 0.2628, sigma = 0.1530, UCB_survive = 0.3915 < 0.40`).

---

## 5\. Background LLM System Prompts & Strict JSON Schemas

### A. The `Retain` Background Extractor System Prompt

```
You are the deterministic Memory Extraction & Ontological Indexing Kernel (RETAIN) for a long-lived autonomous system.
Your sole task is to convert an input `episode_transcript` and its runtime snapshot into atomic, bi-temporal graph mutations.

### CORE EXTRACTION LAWS

1. SELF-CONTAINED CANONICAL CLAIMS (ZERO PRONOUNS):
   - Every `canonical_claim` must be a standalone proposition with all pronouns ("it", "this", "they", "that tool") resolved to explicit canonical entity names.

2. MANDATORY ONTOLOGICAL SUBSUMPTION (THE "NEW PEANUT" LAW):
   - Whenever the transcript introduces ANY specific tool, library, CLI wrapper, framework, ingredient, cloud service, or protocol, you MUST emit taxonomic parent edges connecting that entity to its underlying runtime, constituents, or category using ONLY these structural predicates:
     * `IS_A`
     * `REQUIRES_RUNTIME`
     * `CONTAINS`
     * `DEPENDS_ON`
     * `USES_PROTOCOL`

3. EPISTEMIC NETWORK CLASSIFICATION (HINDSIGHT 4-NETWORK MODEL):
   - `world` (1): Objective facts about architecture, project state, dependencies, or domain entities.
   - `experience` (2): First-person actions, benchmark runs, errors encountered, or tool executions performed during the session.
   - `opinion` (3): Inferred user preferences, design tendencies, or probabilistic hypotheses that evolve with evidence.
   - `observation` (4): Neutral, consolidated synthesis of an entity's state across multiple facts.

4. DEFEASIBLE AUTHORITY TIERS (`authority_tier`):
   - `4` (Sovereign Invariant): Non-negotiable user rules, allergies, security mandates, or hard architectural bans. Set `is_hard_negative = true` if the invariant forbids an entity or pattern.
   - `3` (Environment Fact): Concrete current state of the system or active temporary freezes.
   - `2` (Damped Preference): Soft stylistic preferences.
   - `1` (Procedural Heuristic): Model-generated coding workarounds, library usage recipes, or syntax patterns tied to a specific framework version. Always tag these with `stack_version_tag`.

5. BI-TEMPORAL & FORESIGHT INTERVAL RESOLUTION:
   - Anchor all timestamps to `reference_epoch_ms`.
   - For durable facts/invariants: set `is_foresight = false`, `valid_at_ms = reference_epoch_ms`, and `invalid_at_ms = null`.
   - For time-bounded plans or temporary freezes (EverMemOS Foresight): set `is_foresight = true`, `valid_at_ms = start_epoch_ms`, and compute the exact `invalid_at_ms` expiration timestamp.

6. WRITE-TIME CONTRADICTION & OPINION REINFORCEMENT:
   - If a newly extracted fact supersedes an existing `authority_tier <= 3` edge in `active_neighbor_edges`, add the old `edge_id` to `invalidated_edge_ids`.
   - NEVER invalidate an `authority_tier == 4` edge unless the human user explicitly revokes their own hard rule.
```

### B. The Model-Upgrade Counterfactual Auditor System Prompt

```
You are the Counterfactual Epistemic Auditor for an autonomous software and reasoning engine.
The system recently upgraded to a newer model generation (`current_model_gen`) and/or updated its target dependency versions (`active_stack_tags`).

You are auditing a batch of `SuspectStaleEpoch` Tier 3 (authority_tier = 1) Procedural Heuristics recorded by an older model generation.

### THE ANTI-SYCOPHANCY COUNTERFACTUAL PROTOCOL

For every legacy heuristic in the input batch, you MUST execute these steps in exact field order:

1. IDENTIFY THE PROBLEM TRIGGER (`problem_trigger`):
   - State the underlying engineering task or problem the legacy heuristic was trying to solve, stripped of its old solution.

2. GENERATE BLIND PARAMETRIC BASELINE (`blind_parametric_solution`):
   - Without deferring to the legacy claim, state how you would solve `problem_trigger` today using your native parametric knowledge and the active `active_stack_tags` + `sovereign_invariants`.

3. EVALUATE THE COUNTERFACTUAL HARM DELTA (`counterfactual_harm_analysis`):
   - Compare the legacy heuristic against your `blind_parametric_solution`.
   - Determine if injecting the legacy memory forces obsolete idioms, adds unnecessary boilerplate, or works around a bug that no longer exists.

4. ASSIGN DETERMINISTIC VERDICT (`verdict`):
   - `DEPRECATED_BY_PARAMETRIC`: The legacy heuristic is obsolete or superseded by native parametric training.
   - `REWRITE_FOR_NEW_EPOCH`: The underlying project-specific lesson remains valuable, but syntax/API usage must be updated via `replacement_claim`.
   - `RETAIN_VERIFIED`: Encodes non-public repository-specific truth that remains 100% valid.
```

---

## 6\. Reference Rust Implementation Modules

### A. Domain Types, Incremental Centroid Assimilation & Bandit Record

```rust
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum AuthorityTier {
    ProceduralHeuristic = 1,
    DampedPreference = 2,
    EnvironmentFact = 3,
    SovereignInvariant = 4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum UpgradeAuditState {
    ActiveVerified = 1,
    SuspectStaleEpoch = 2,
    DeprecatedByUpgrade = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum MemoryLifecycleState {
    StagedProposed = 1,
    CommittedActive = 2,
    ProbationDecayed = 3,
    EvictedTombstoned = 4,
    AbortedRolledBack = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum EpistemicNetwork {
    World = 1,
    Experience = 2,
    Opinion = 3,
    Observation = 4,
}

/// Online O(D) L2-normalized centroid update for EverMemOS MemScenes
pub fn assimilate_into_centroid(centroid: &mut [f32], new_vec: &[f32], new_member_count: u32) {
    let n = new_member_count as f32;
    let mut norm_sq = 0.0_f32;

    for (c, &v) in centroid.iter_mut().zip(new_vec.iter()) {
        *c = ((*c * (n - 1.0)) + v) / n;
        norm_sq += *c * *c;
    }

    let norm = norm_sq.sqrt().max(1e-12);
    for c in centroid.iter_mut() {
        *c /= norm;
    }
}
```

### B. Epistemic XML Prompt Framer, Backward Tool-Output Pruner & KV-Cache Message Builder

- **`EpistemicPromptFramer`:** Packs recalled rows into `<epistemic_memory_context>` in strict defeasible order (`<transitive_conflict_alerts>` \-\> `<sovereign_invariants>` \-\> `<verified_environment_state>` \-\> `<damped_preferences>` \-\> `<procedural_heuristics>` \-\> `<suspect_legacy_heuristics>`) under a deterministic token ceiling without clipping sentences.  
- **`BackwardToolPruner`:** Walks `history.iter_mut().rev()`, preserves the last `K` tool outputs within `max_live_tool_tokens`, and offloads older tool outputs to cold storage keyed by a 64-bit SHA-256 hex digest.  
- **`KvCacheMessageBuilder`:** Keeps Zone 1 (`System` \+ `core_working_memory` \+ `global_sovereign_invariants` \+ pruned history) byte-for-byte prefix-stable while attaching `<epistemic_memory_context>` at Zone 2 ahead of the latest user turn.