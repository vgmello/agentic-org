# Agentic Memory OS (Part 2): Complete JSON Schemas, Runtime Envelopes & Query-Side Benchmark Closers

## 1\. The `Retain` Background Extractor Envelope & Strict JSON Schema

### A. Runtime Input Context Envelope (Passed to `Retain` Worker)

Before invoking the background `Retain` LLM, the Rust Librarian queries SQLite for existing nodes and active neighbor edges mentioned in the episode and passes this exact JSON structure as the user message:

```json
{
  "reference_time_iso": "2026-11-24T04:30:00Z",
  "reference_epoch_ms": 1795494600000,
  "trust_ring": 0,
  "trajectory_id": "01935c00-0000-7000-8000-000000000042",
  "creator_model_id": "gemini-4-hydrogen",
  "creator_model_gen": 50,
  "active_stack_tags": ["rust@1.85", "svelte@5.0", "sqlite@3.47"],
  "existing_candidate_nodes": [
    { "id": "01935a10-0000-7000-8000-000000000001", "name": "Python_Runtime", "kind": "Runtime" },
    { "id": "01935a10-0000-7000-8000-000000000002", "name": "Auth_Service", "kind": "Service" }
  ],
  "active_neighbor_edges": [
    {
      "edge_id": "01935a10-0000-7000-8000-000000000099",
      "authority_tier": 3,
      "network": "world",
      "subject": "Auth_Service",
      "predicate": "USES_ALGORITHM",
      "object": "RS256",
      "canonical_claim": "Auth_Service signs JWT tokens using RS256."
    },
    {
      "edge_id": "01935a10-0000-7000-8000-000000000105",
      "authority_tier": 2,
      "network": "opinion",
      "confidence": 0.72,
      "subject": "User",
      "predicate": "PREFERS_QUERY_BUILDER",
      "object": "Explicit_SQL",
      "canonical_claim": "User prefers explicit SQL queries over heavy ORM abstractions."
    }
  ],
  "episode_transcript": "User: We migrated Auth_Service to EdDSA today. Also, freeze any production database migrations until Friday at 18:00 UTC. Someone suggested adding Docling-Wrapper for PDF parsing, what do you think?"
}
```

### B. Unabridged `retain_extraction_schema.json` (Constrained Decoding Schema)

```json
{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "title": "RetainMemoryExtraction",
  "type": "object",
  "additionalProperties": false,
  "required": [
    "upserted_nodes",
    "ontology_parent_links",
    "new_edges",
    "invalidated_edge_ids",
    "opinion_evidence_updates",
    "prospective_watchpoints"
  ],
  "properties": {
    "upserted_nodes": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["canonical_name", "entity_kind", "matched_existing_id", "aliases"],
        "properties": {
          "canonical_name": {
            "type": "string",
            "description": "Normalized Pascal_Snake_Case identifier, e.g., Auth_Service, Python_Runtime, Peanut"
          },
          "entity_kind": {
            "type": "string",
            "enum": ["Person", "Service", "Library", "Runtime", "Database", "Protocol", "Concept", "ConstraintTarget"]
          },
          "matched_existing_id": {
            "type": ["string", "null"],
            "description": "Exact UUID from existing_candidate_nodes if matched; otherwise null"
          },
          "aliases": {
            "type": "array",
            "items": { "type": "string" }
          }
        }
      }
    },
    "ontology_parent_links": {
      "type": "array",
      "description": "Mandatory taxonomic and runtime dependency edges for 3-hop transitive conflict detection",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["child_canonical_name", "structural_predicate", "parent_canonical_name", "rationale"],
        "properties": {
          "child_canonical_name": { "type": "string" },
          "structural_predicate": {
            "type": "string",
            "enum": ["IS_A", "CONTAINS", "REQUIRES_RUNTIME", "DEPENDS_ON", "USES_PROTOCOL"]
          },
          "parent_canonical_name": { "type": "string" },
          "rationale": { "type": "string" }
        }
      }
    },
    "new_edges": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "network",
          "authority_tier",
          "is_hard_negative",
          "subject_canonical_name",
          "predicate",
          "object_canonical_name",
          "canonical_claim",
          "is_foresight",
          "valid_at_ms",
          "invalid_at_ms",
          "initial_confidence",
          "stack_version_tag",
          "anchor_file_path",
          "anchor_ast_symbol"
        ],
        "properties": {
          "network": {
            "type": "string",
            "enum": ["world", "experience", "opinion", "observation"]
          },
          "authority_tier": {
            "type": "integer",
            "enum": [1, 2, 3, 4],
            "description": "4=SovereignInvariant, 3=EnvironmentFact, 2=DampedPreference, 1=ProceduralHeuristic"
          },
          "is_hard_negative": {
            "type": "boolean",
            "description": "True if this rule explicitly FORBIDS, BANS, or declares an ALLERGY/INCOMPATIBILITY"
          },
          "subject_canonical_name": { "type": "string" },
          "predicate": {
            "type": "string",
            "description": "UPPER_SNAKE_CASE verb, e.g., USES_ALGORITHM, FORBIDS_RUNTIME, FROZEN_UNTIL"
          },
          "object_canonical_name": { "type": "string" },
          "canonical_claim": { "type": "string" },
          "is_foresight": { "type": "boolean" },
          "valid_at_ms": { "type": "integer" },
          "invalid_at_ms": {
            "type": ["integer", "null"],
            "description": "Non-null Unix ms expiration when is_foresight is true"
          },
          "initial_confidence": {
            "type": "number",
            "minimum": 0.0,
            "maximum": 1.0
          },
          "stack_version_tag": {
            "type": ["string", "null"],
            "description": "Required when authority_tier == 1, e.g., svelte@5.0 or rust@1.85"
          },
          "anchor_file_path": {
            "type": ["string", "null"],
            "description": "Relative repository file path if this claim describes a concrete file"
          },
          "anchor_ast_symbol": {
            "type": ["string", "null"],
            "description": "Function, struct, or module symbol name if anchored to code"
          }
        }
      }
    },
    "invalidated_edge_ids": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["edge_id", "invalidation_reason", "superseded_at_ms"],
        "properties": {
          "edge_id": { "type": "string" },
          "invalidation_reason": { "type": "string" },
          "superseded_at_ms": { "type": "integer" }
        }
      }
    },
    "opinion_evidence_updates": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["edge_id", "is_supporting", "evidence_weight", "observation_note"],
        "properties": {
          "edge_id": { "type": "string" },
          "is_supporting": { "type": "boolean" },
          "evidence_weight": {
            "type": "number",
            "minimum": 0.05,
            "maximum": 0.50
          },
          "observation_note": { "type": "string" }
        }
      }
    },
    "prospective_watchpoints": {
      "type": "array",
      "description": "Event-Condition-Action tripwires for deferred obligations ('next time we touch X, do Y')",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["trigger_entity_name", "trigger_file_glob", "trigger_tool_name", "obligation_claim", "is_one_shot"],
        "properties": {
          "trigger_entity_name": { "type": ["string", "null"] },
          "trigger_file_glob": { "type": ["string", "null"] },
          "trigger_tool_name": { "type": ["string", "null"] },
          "obligation_claim": { "type": "string" },
          "is_one_shot": { "type": "boolean" }
        }
      }
    }
  }
}
```

---

## 2\. Unabridged `counterfactual_audit_schema.json` (Model-Upgrade Auditor)

```json
{
  "$schema": "http://json-schema.org/draft-07/schema#",
  "title": "ModelUpgradeCounterfactualAudit",
  "type": "object",
  "additionalProperties": false,
  "required": ["audited_heuristics"],
  "properties": {
    "audited_heuristics": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": [
          "edge_id",
          "problem_trigger",
          "blind_parametric_solution",
          "counterfactual_harm_analysis",
          "verdict",
          "replacement_claim",
          "replacement_predicate",
          "replacement_object_name",
          "replacement_stack_tag"
        ],
        "properties": {
          "edge_id": { "type": "string" },
          "problem_trigger": {
            "type": "string",
            "description": "Step 1: The underlying problem signature independent of the old workaround"
          },
          "blind_parametric_solution": {
            "type": "string",
            "description": "Step 2: How the current model solves this natively under active_stack_tags"
          },
          "counterfactual_harm_analysis": {
            "type": "string",
            "description": "Step 3: Whether injecting the old memory degrades, equals, or improves upon the blind baseline"
          },
          "verdict": {
            "type": "string",
            "enum": [
              "DEPRECATED_BY_PARAMETRIC",
              "REWRITE_FOR_NEW_EPOCH",
              "RETAIN_VERIFIED"
            ]
          },
          "replacement_claim": {
            "type": ["string", "null"],
            "description": "Required if verdict == REWRITE_FOR_NEW_EPOCH; otherwise null"
          },
          "replacement_predicate": {
            "type": ["string", "null"]
          },
          "replacement_object_name": {
            "type": ["string", "null"]
          },
          "replacement_stack_tag": {
            "type": ["string", "null"]
          }
        }
      }
    }
  }
}
```

---

## 3\. SQL & Rust Specifications for the 4 Query-Side Benchmark Closers

### Closer 1: Pre-Retrieval Intent Classifier & Structured SQL Aggregation Escape Hatch

Top-K RRF (`LIMIT 40`) fails on global counting ("how many times did migration fail?"), exhaustive listing ("list every deprecated service"), and strict chronological ordering.

- **Deterministic Rust Classifier:** Before running RRF, inspect the prompt for aggregation or timeline intent markers (`how many`, `count`, `every time`, `list all`, `chronological`, `timeline of`, `first time`, `last time`).  
- **Relational Aggregation Query (Bypassing Top-K Cutoffs):**

```sql
-- Executes deterministic counting and timeline aggregation across the bi-temporal log
SELECT
    n_subj.name AS subject_name,
    e.predicate,
    n_obj.name AS object_name,
    e.canonical_claim,
    e.valid_at_ms,
    e.invalid_at_ms,
    COUNT(*) OVER (PARTITION BY e.predicate) AS predicate_occurrence_count
FROM memory_edges e
JOIN nodes n_subj ON n_subj.id = e.subject_id
JOIN nodes n_obj  ON n_obj.id  = e.object_id
WHERE e.bank_id IN (:session_bank, :project_bank, :role_bank, :global_bank)
  AND e.lifecycle_state IN (2, 3)
  AND (
      e.id IN (SELECT edge_id FROM fts_memory_edges WHERE fts_memory_edges MATCH :anchor_fts_query)
      OR n_subj.name = :target_entity_name
      OR n_obj.name  = :target_entity_name
  )
ORDER BY e.valid_at_ms ASC
LIMIT 250;
```

### Closer 2: Two-Stage Relative Temporal Anchor Resolution

When a user asks *"What library did we test the week after we rolled back Redis?"*, standard `WHERE valid_at_ms <= :now_ms` filters miss the historical window.

- **Pass 1 (Resolve Anchor Timestamp `t_anchor`):**

```sql
SELECT
    e.id,
    e.canonical_claim,
    COALESCE(e.invalid_at_ms, e.valid_at_ms) AS anchor_timestamp_ms
FROM fts_memory_edges f
JOIN memory_edges e ON e.id = f.edge_id
WHERE fts_memory_edges MATCH :anchor_clause_query
  AND e.bank_id IN (:project_bank, :global_bank)
ORDER BY bm25(fts_memory_edges) ASC
LIMIT 1;
```

- **Pass 2 (Bounded Window Recall `[t_anchor + offset_start_ms, t_anchor + offset_end_ms]`):** Re-runs the 4-Way RRF query with `valid_claims` modified to remove `expired_at_ms IS NULL` and instead filter: `WHERE e.valid_at_ms BETWEEN :window_start_ms AND :window_end_ms`.

### Closer 3: Background Connected-Component Entity Alias Consolidation (`MERGED_INTO`)

Over millions of tokens (`BEAM 10M`), synonyms like `Auth_Service` and `JWT_Auth_API` can fragment the graph. During periodic `Reflect` runs, the Librarian finds candidate node pairs sharing the same `entity_kind` (excluding already-merged nodes with `WHERE entity_kind != 'MergedAlias'`) with embedding cosine similarity `> 0.88` and merges them inside a single SQLite transaction, marking the duplicate node as `'MergedAlias'` in Step 4 to prevent infinite re-merge loops:

```sql
-- 1. Register old node name and aliases under the canonical survivor node
INSERT OR IGNORE INTO node_aliases (alias, bank_id, node_id)
SELECT name, bank_id, :survivor_node_id FROM nodes WHERE id = :duplicate_node_id;

UPDATE OR IGNORE node_aliases
SET node_id = :survivor_node_id
WHERE bank_id = :bank_id AND node_id = :duplicate_node_id;

-- 2. Repoint active inbound and outbound edges to the canonical survivor
UPDATE memory_edges SET subject_id = :survivor_node_id
WHERE bank_id = :bank_id AND subject_id = :duplicate_node_id;

UPDATE memory_edges SET object_id = :survivor_node_id
WHERE bank_id = :bank_id AND object_id = :duplicate_node_id;

-- 3. Record a Graph Lineage Morphism edge so historical audits trace the merge
INSERT INTO memory_edges (
    id, bank_id, network, authority_tier, trust_ring, lifecycle_state,
    subject_id, predicate, object_id, canonical_claim,
    valid_at_ms, created_at_ms, last_evaluated_ms
) VALUES (
    :new_morphism_edge_id, :bank_id, 1, 3, 1, 2,
    :duplicate_node_id, 'MERGED_INTO', :survivor_node_id,
    'Entity ' || :duplicate_name || ' was consolidated into canonical entity ' || :survivor_name,
    :now_ms, :now_ms, :now_ms
);

-- 4. Tombstone the duplicate node's kind to 'MergedAlias' so Tier 1 lookup and future Reflect passes skip it
UPDATE nodes
SET entity_kind = 'MergedAlias',
    updated_at_ms = :now_ms
WHERE id = :duplicate_node_id;
```

### Closer 4: Prospective ECA Watchpoint Trigger & Merkle File-Hash Drift Check

```sql
-- 1. Fire Prospective Memory Watchpoints whenever an agent touches an entity, file path, or tool
SELECT id, obligation_claim, is_one_shot
FROM prospective_watchpoints
WHERE bank_id IN (:project_bank, :global_bank)
  AND fulfilled_at_ms IS NULL
  AND (
      trigger_entity_id = :touched_entity_id
      OR (:touched_file_path IS NOT NULL AND :touched_file_path GLOB trigger_file_glob)
      OR trigger_tool_name = :invoked_tool_name
  );

-- 2. Fetch active file-anchored memories to verify Blake3 hashes against the local filesystem
SELECT id, canonical_claim, anchor_file_path, anchor_ast_symbol, anchor_blake3_hash
FROM memory_edges
WHERE bank_id = :project_bank
  AND expired_at_ms IS NULL
  AND anchor_file_path IS NOT NULL
  AND anchor_blake3_hash IS NOT NULL;
```

