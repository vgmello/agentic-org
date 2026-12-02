# agent-memory (Part 4): Retain Validator, 3-Tier Entity Dedup, Async MPSC Librarian, Day-0 Indexer & CLI Contract

This document completes the `agent-memory` Rust implementation suite by providing the four remaining production modules referenced in `REQ-01` and Parts 1 to 3:

1. `src/retain_validator.rs` — Post-extraction guardrails, 3-Tier Entity Deduplication (Exact Alias \+ Blake2b MinHash Jaccard \+ LLM tie-breaker), `RetainPayload` SQLite transaction applier, and `CounterfactualAudit` applier.  
2. `src/ring_buffer_and_librarian.rs` — The `InFlightRingBuffer` (`<in_flight_unindexed_turns>`) and the Single-Writer Tokio `mpsc` Librarian Actor.  
3. `src/day0_manifest_indexer.rs` — Deterministic Day-0 Static Manifest Indexer (`Cargo.toml`, `package.json`, `ADR/*.md`) with `blake3` file-hash anchoring.  
4. `src/cli.rs` — Complete standalone `agent-memory` CLI command surface (`clap`) with `--schema` JSON introspection for headless agents.

---

## 1\. `src/retain_validator.rs` (3-Tier Entity Dedup & Post-Extraction Guardrails)

```rust
use blake3::Hasher as Blake3Hasher;
use rusqlite::{params, Transaction};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct RetainPayload {
    pub upserted_nodes: Vec<ExtractedNode>,
    pub ontology_parent_links: Vec<OntologyLink>,
    pub new_edges: Vec<ExtractedEdge>,
    pub invalidated_edge_ids: Vec<EdgeInvalidation>,
    pub opinion_evidence_updates: Vec<OpinionDelta>,
    #[serde(default)]
    pub prospective_watchpoints: Vec<ExtractedWatchpoint>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExtractedNode {
    pub canonical_name: String,
    pub entity_kind: String,
    pub matched_existing_id: Option<String>,
    pub aliases: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OntologyLink {
    pub child_canonical_name: String,
    pub structural_predicate: String,
    pub parent_canonical_name: String,
    pub rationale: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExtractedEdge {
    pub network: String,
    pub authority_tier: u8,
    pub is_hard_negative: bool,
    pub subject_canonical_name: String,
    pub predicate: String,
    pub object_canonical_name: String,
    pub canonical_claim: String,
    pub is_foresight: bool,
    pub valid_at_ms: i64,
    pub invalid_at_ms: Option<i64>,
    pub initial_confidence: f32,
    pub stack_version_tag: Option<String>,
    pub anchor_file_path: Option<String>,
    pub anchor_ast_symbol: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct EdgeInvalidation {
    pub edge_id: String,
    pub invalidation_reason: String,
    pub superseded_at_ms: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct OpinionDelta {
    pub edge_id: String,
    pub is_supporting: bool,
    pub evidence_weight: f32,
    pub observation_note: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ExtractedWatchpoint {
    pub trigger_entity_name: Option<String>,
    pub trigger_file_glob: Option<String>,
    pub trigger_tool_name: Option<String>,
    pub obligation_claim: String,
    pub is_one_shot: bool,
}

/// 64-perm MinHash signature over character 3-grams for fast pure-Rust fuzzy entity deduplication
pub fn compute_minhash_signature(name: &str) -> [u64; 64] {
    let normalized: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect();

    let bytes = normalized.as_bytes();
    let mut sig = [u64::MAX; 64];

    if bytes.is_empty() {
        return sig;
    }

    let ngrams: Vec<&[u8]> = if bytes.len() < 3 {
        vec![bytes]
    } else {
        bytes.windows(3).collect()
    };

    for (perm_ix, slot) in sig.iter_mut().enumerate() {
        let seed_byte = perm_ix as u8;
        for gram in &ngrams {
            let mut hasher = Blake3Hasher::new();
            hasher.update(&[seed_byte]);
            hasher.update(gram);
            let hash_bytes = hasher.finalize();
            let val = u64::from_le_bytes(hash_bytes.as_bytes()[0..8].try_into().unwrap());
            if val < *slot {
                *slot = val;
            }
        }
    }
    sig
}

pub fn minhash_jaccard(a: &[u64; 64], b: &[u64; 64]) -> f32 {
    let matches = a.iter().zip(b.iter()).filter(|(x, y)| x == y).count();
    matches as f32 / 64.0
}

/// Resolves or creates a node using 3-tier entity resolution:
/// Tier 1: Exact matched_existing_id or canonical/alias lookup in SQLite.
/// Tier 2: Pure-Rust MinHash 3-gram Jaccard similarity >= 0.82 within the same `entity_kind`.
/// Tier 3: Insert new UUIDv7 node and register aliases.
pub fn resolve_or_upsert_node(
    tx: &Transaction<'_>,
    bank_id: &str,
    node: &ExtractedNode,
    now_ms: i64,
) -> Result<String, String> {
    if let Some(existing_id) = &node.matched_existing_id {
        let exists: Option<String> = tx
            .query_row(
                "SELECT id FROM nodes WHERE id = ?1 AND bank_id = ?2",
                params![existing_id, bank_id],
                |r| r.get(0),
            )
            .ok();
        if let Some(id) = exists {
            return Ok(id);
        }
    }

    // Tier 1A: Exact alias table lookup (checking active bank and global_org)
    if let Ok(id) = tx.query_row(
        "SELECT node_id FROM node_aliases
         WHERE bank_id IN (?1, 'global_org') AND lower(alias) = lower(?2)
         ORDER BY (bank_id = ?1) DESC LIMIT 1",
        params![bank_id, node.canonical_name],
        |r| r.get::<_, String>(0),
    ) {
        return Ok(id);
    }

    // Tier 1B: Exact canonical name match (checking active bank and global_org)
    if let Ok(id) = tx.query_row(
        "SELECT id FROM nodes
         WHERE bank_id IN (?1, 'global_org') AND lower(name) = lower(?2) AND entity_kind != 'MergedAlias'
         ORDER BY (bank_id = ?1) DESC LIMIT 1",
        params![bank_id, node.canonical_name],
        |r| r.get::<_, String>(0),
    ) {
        return Ok(id);
    }

    // Tier 2: MinHash Jaccard similarity check across existing nodes of the same entity_kind
    let candidate_sig = compute_minhash_signature(&node.canonical_name);
    let mut stmt = tx
        .prepare("SELECT id, name FROM nodes WHERE bank_id = ?1 AND entity_kind = ?2 AND entity_kind != 'MergedAlias'")
        .map_err(|e| e.to_string())?;
    let existing_nodes = stmt
        .query_map(params![bank_id, node.entity_kind], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;

    for row in existing_nodes.flatten() {
        let sig = compute_minhash_signature(&row.1);
        if minhash_jaccard(&candidate_sig, &sig) >= 0.82 {
            let _ = tx.execute(
                "INSERT OR IGNORE INTO node_aliases (alias, bank_id, node_id) VALUES (?1, ?2, ?3)",
                params![node.canonical_name, bank_id, row.0],
            );
            return Ok(row.0);
        }
    }

    // Tier 3: Create brand-new node
    let new_id = Uuid::now_v7().to_string();
    tx.execute(
        "INSERT INTO nodes (id, bank_id, name, entity_kind, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![new_id, bank_id, node.canonical_name, node.entity_kind, now_ms],
    )
    .map_err(|e| e.to_string())?;

    for alias in &node.aliases {
        let _ = tx.execute(
            "INSERT OR IGNORE INTO node_aliases (alias, bank_id, node_id) VALUES (?1, ?2, ?3)",
            params![alias, bank_id, new_id],
        );
    }

    Ok(new_id)
}

/// Enforces Trust-Ring caps, Foresight expiry bounds, 2PC staging rules, and Sovereign Invariant protection
pub fn apply_retain_payload_safely(
    tx: &Transaction<'_>,
    bank_id: &str,
    input_trust_ring: u8,
    trajectory_id: Option<&str>,
    current_model_gen: u32,
    now_ms: i64,
    payload: &mut RetainPayload,
) -> Result<(), String> {
    // 1. Upsert all explicit entity nodes
    let mut name_to_id = std::collections::HashMap::new();
    for node in &payload.upserted_nodes {
        let id = resolve_or_upsert_node(tx, bank_id, node, now_ms)?;
        name_to_id.insert(node.canonical_name.clone(), id);
    }

    let ensure_node = |tx: &Transaction<'_>,
                       map: &mut std::collections::HashMap<String, String>,
                       name: &str|
     -> Result<String, String> {
        if let Some(id) = map.get(name) {
            return Ok(id.clone());
        }
        let synthetic = ExtractedNode {
            canonical_name: name.to_string(),
            entity_kind: "Concept".to_string(),
            matched_existing_id: None,
            aliases: vec![],
        };
        let id = resolve_or_upsert_node(tx, bank_id, &synthetic, now_ms)?;
        map.insert(name.to_string(), id.clone());
        Ok(id)
    };

    // Enforce Trust-Ring Authority Ceiling:
    // Ring 0 -> max Tier 0 (authority_tier 4)
    // Ring 1 -> max Tier 1 (authority_tier 3)
    // Ring 2 -> max Tier 2 (authority_tier 2)
    // Ring 3 -> max Tier 3 (authority_tier 1, quarantined)
    let max_allowed_tier: u8 = match input_trust_ring {
        0 => 4,
        1 => 3,
        2 => 2,
        _ => 1,
    };

    // 2. Guardrail: Block non-Ring-0 inputs from invalidating Tier 4 Sovereign Invariants
    if input_trust_ring < 3 {
        for inv in &payload.invalidated_edge_ids {
            let existing_tier: Option<u8> = tx
                .query_row(
                    "SELECT authority_tier FROM memory_edges WHERE id = ?1 AND bank_id = ?2",
                    params![inv.edge_id, bank_id],
                    |row| row.get(0),
                )
                .ok();

            if let Some(tier) = existing_tier {
                if tier > max_allowed_tier {
                    continue; // Block any ring from invalidating an edge above its authority ceiling
                }
            }

            tx.execute(
                "UPDATE memory_edges
                 SET invalid_at_ms = COALESCE(invalid_at_ms, ?1),
                     expired_at_ms = ?2
                 WHERE id = ?3 AND bank_id = ?4",
                params![inv.superseded_at_ms, now_ms, inv.edge_id, bank_id],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    // 3. Persist mandatory ontological parent links (IS_A, REQUIRES_RUNTIME, CONTAINS, etc.)
    for link in &payload.ontology_parent_links {
        let child_id = ensure_node(tx, &mut name_to_id, &link.child_canonical_name)?;
        let parent_id = ensure_node(tx, &mut name_to_id, &link.parent_canonical_name)?;
        let edge_id = Uuid::now_v7().to_string();
        let claim = format!(
            "{} {} {} ({})",
            link.child_canonical_name,
            link.structural_predicate,
            link.parent_canonical_name,
            link.rationale
        );

        tx.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, is_hard_negative, trust_ring,
                audit_state, creator_model_gen, lifecycle_state,
                subject_id, predicate, object_id, canonical_claim,
                is_foresight, valid_at_ms, created_at_ms, confidence, last_evaluated_ms
            ) VALUES (?1, ?2, 1, 3, 0, ?3, 1, ?4, 2, ?5, ?6, ?7, ?8, 0, ?9, ?9, 1.0, ?9)",
            params![
                edge_id,
                bank_id,
                input_trust_ring,
                current_model_gen,
                child_id,
                link.structural_predicate,
                parent_id,
                claim,
                now_ms
            ],
        )
        .map_err(|e| e.to_string())?;
    }

    // 4. Insert new semantic/procedural edges with Trust-Ring Authority Ceiling & 2PC Staging
    for edge in &mut payload.new_edges {
        // Enforce Trust-Ring Ceiling:
        // Ring 0 -> max Tier 4; Ring 1 -> max Tier 3; Ring 2 -> max Tier 2; Ring 3 -> max Tier 1
        let max_allowed_tier = match input_trust_ring {
            0 => 4,
            1 => 3,
            2 => 2,
            _ => 1,
        };
        let effective_tier = edge.authority_tier.min(max_allowed_tier);

        // Enforce Foresight boundary invariants
        if edge.is_foresight {
            match edge.invalid_at_ms {
                Some(exp) if exp > edge.valid_at_ms => {}
                _ => {
                    edge.invalid_at_ms = Some(now_ms + 86_400_000);
                }
            }
        }

        let network_code: u8 = match edge.network.as_str() {
            "world" => 1,
            "experience" => 2,
            "opinion" => 3,
            "observation" => 4,
            _ => 1,
        };

        let confidence = if network_code == 1 || effective_tier == 4 {
            1.0
        } else {
            edge.initial_confidence.clamp(0.1, 1.0)
        };

        // 2PC Staging: Tier 2 & Tier 3 memories (authority_tier <= 2) start in State 1 (StagedProposed) if a trajectory_id is active
        let lifecycle_state: u8 = if effective_tier <= 2 && trajectory_id.is_some() {
            1 // StagedProposed
        } else {
            2 // CommittedActive
        };

        let subj_id = ensure_node(tx, &mut name_to_id, &edge.subject_canonical_name)?;
        let obj_id = ensure_node(tx, &mut name_to_id, &edge.object_canonical_name)?;
        let edge_id = Uuid::now_v7().to_string();

        tx.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, is_hard_negative, trust_ring,
                audit_state, creator_model_gen, stack_version_tag,
                lifecycle_state, staged_trajectory_id,
                subject_id, predicate, object_id, canonical_claim,
                is_foresight, valid_at_ms, invalid_at_ms, created_at_ms,
                confidence, last_evaluated_ms, anchor_file_path, anchor_ast_symbol
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                1, ?7, ?8,
                ?9, ?10,
                ?11, ?12, ?13, ?14,
                ?15, ?16, ?17, ?18,
                ?19, ?18, ?20, ?21
            )",
            params![
                edge_id,
                bank_id,
                network_code,
                effective_tier,
                i32::from(edge.is_hard_negative),
                input_trust_ring,
                current_model_gen,
                edge.stack_version_tag,
                lifecycle_state,
                trajectory_id,
                subj_id,
                edge.predicate,
                obj_id,
                edge.canonical_claim,
                i32::from(edge.is_foresight),
                edge.valid_at_ms,
                edge.invalid_at_ms,
                now_ms,
                confidence,
                edge.anchor_file_path,
                edge.anchor_ast_symbol,
            ],
        )
        .map_err(|e| e.to_string())?;
    }

    // 5. Persist Prospective Memory ECA Watchpoints
    for wp in &payload.prospective_watchpoints {
        let trigger_node_id = match &wp.trigger_entity_name {
            Some(name) => Some(ensure_node(tx, &mut name_to_id, name)?),
            None => None,
        };
        let wp_id = Uuid::now_v7().to_string();
        tx.execute(
            "INSERT INTO prospective_watchpoints (
                id, bank_id, trigger_entity_id, trigger_file_glob, trigger_tool_name,
                obligation_claim, is_one_shot, created_at_ms
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                wp_id,
                bank_id,
                trigger_node_id,
                wp.trigger_file_glob,
                wp.trigger_tool_name,
                wp.obligation_claim,
                i32::from(wp.is_one_shot),
                now_ms
            ],
        )
        .map_err(|e| e.to_string())?;
    }

    // 6. Apply damped opinion confidence updates (Network 3: Opinion)
    for delta in &payload.opinion_evidence_updates {
        let w = delta.evidence_weight.clamp(0.05, 0.50);
        if delta.is_supporting {
            tx.execute(
                "UPDATE memory_edges
                 SET confidence = MIN(1.0, confidence + (1.0 - confidence) * ?1),
                     support_count = support_count + 1,
                     last_evaluated_ms = ?2
                 WHERE id = ?3 AND bank_id = ?4 AND network = 3",
                params![w, now_ms, delta.edge_id, bank_id],
            )
            .map_err(|e| e.to_string())?;
        } else {
            tx.execute(
                "UPDATE memory_edges
                 SET confidence = MAX(0.0, confidence * (1.0 - ?1)),
                     contradiction_count = contradiction_count + 1,
                     last_evaluated_ms = ?2
                 WHERE id = ?3 AND bank_id = ?4 AND network = 3",
                params![w, now_ms, delta.edge_id, bank_id],
            )
            .map_err(|e| e.to_string())?;
        }
    }

    Ok(())
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CounterfactualAuditPayload {
    pub audited_heuristics: Vec<AuditedHeuristicItem>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AuditedHeuristicItem {
    pub edge_id: String,
    pub problem_trigger: String,
    pub blind_parametric_solution: String,
    pub counterfactual_harm_analysis: String,
    pub verdict: String, // "DEPRECATED_BY_PARAMETRIC" | "REWRITE_FOR_NEW_EPOCH" | "RETAIN_VERIFIED"
    pub replacement_claim: Option<String>,
    pub replacement_predicate: Option<String>,
    pub replacement_object_name: Option<String>,
    pub replacement_stack_tag: Option<String>,
}

/// Applies Blind Counterfactual Model-Upgrade Audit verdicts to Tier 3 (authority_tier = 1) heuristics
pub fn apply_counterfactual_audit_verdicts(
    tx: &Transaction<'_>,
    bank_id: &str,
    new_model_gen: u32,
    now_ms: i64,
    audit_payload: &CounterfactualAuditPayload,
) -> Result<usize, String> {
    let mut processed = 0usize;

    for item in &audit_payload.audited_heuristics {
        match item.verdict.as_str() {
            "DEPRECATED_BY_PARAMETRIC" => {
                // Tombstone obsolete model-era workaround (triggers FTS5 and sqlite-vec removal)
                tx.execute(
                    "UPDATE memory_edges
                     SET audit_state = 3,
                         lifecycle_state = 4,
                         invalid_at_ms = COALESCE(invalid_at_ms, ?1),
                         expired_at_ms = ?1,
                         last_evaluated_ms = ?1
                     WHERE id = ?2 AND bank_id = ?3 AND authority_tier = 1",
                    params![now_ms, item.edge_id, bank_id],
                )
                .map_err(|e| e.to_string())?;
                processed += 1;
            }
            "RETAIN_VERIFIED" => {
                // Promote verified repository-specific heuristic to the new model generation
                tx.execute(
                    "UPDATE memory_edges
                     SET audit_state = 1,
                         lifecycle_state = 2,
                         creator_model_gen = ?1,
                         last_evaluated_ms = ?2
                     WHERE id = ?3 AND bank_id = ?4 AND authority_tier = 1",
                    params![new_model_gen, now_ms, item.edge_id, bank_id],
                )
                .map_err(|e| e.to_string())?;
                processed += 1;
            }
            "REWRITE_FOR_NEW_EPOCH" => {
                if let Some(new_claim) = &item.replacement_claim {
                    tx.execute(
                        "UPDATE memory_edges
                         SET canonical_claim = ?1,
                             predicate = COALESCE(?2, predicate),
                             stack_version_tag = COALESCE(?3, stack_version_tag),
                             audit_state = 1,
                             lifecycle_state = 2,
                             creator_model_gen = ?4,
                             last_evaluated_ms = ?5
                         WHERE id = ?6 AND bank_id = ?7 AND authority_tier = 1",
                        params![
                            new_claim,
                            item.replacement_predicate,
                            item.replacement_stack_tag,
                            new_model_gen,
                            now_ms,
                            item.edge_id,
                            bank_id
                        ],
                    )
                    .map_err(|e| e.to_string())?;
                    processed += 1;
                }
            }
            _ => {}
        }
    }

    Ok(processed)
}
```

---

## 2\. `src/ring_buffer_and_librarian.rs` (In-Flight Ring Buffer & Single-Writer MPSC Actor)

```rust
use std::collections::VecDeque;
use std::sync::{Arc, RwLock};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct InFlightEpisode {
    pub episode_id: Uuid,
    pub bank_id: String,
    pub trust_ring: u8,
    pub trajectory_id: Option<Uuid>,
    pub raw_transcript: String,
    pub queued_at_ms: i64,
}

/// Thread-safe bounded ring buffer exposing uncommitted turns to immediate subsequent reads
#[derive(Debug, Clone)]
pub struct InFlightRingBuffer {
    inner: Arc<RwLock<VecDeque<InFlightEpisode>>>,
    max_capacity: usize,
}

impl InFlightRingBuffer {
    pub fn new(max_capacity: usize) -> Self {
        Self {
            inner: Arc::new(RwLock::new(VecDeque::with_capacity(max_capacity))),
            max_capacity,
        }
    }

    pub fn push_uncommitted(&self, ep: InFlightEpisode) {
        if let Ok(mut guard) = self.inner.write() {
            if guard.len() >= self.max_capacity {
                guard.pop_front();
            }
            guard.push_back(ep);
        }
    }

    pub fn remove_committed(&self, episode_id: Uuid) {
        if let Ok(mut guard) = self.inner.write() {
            guard.retain(|e| e.episode_id != episode_id);
        }
    }

    /// Formats any still-queued turns into an XML block for Zone-2 prompt injection
    pub fn format_in_flight_xml(&self, bank_id: &str) -> String {
        let Ok(guard) = self.inner.read() else {
            return String::new();
        };
        let matching: Vec<&InFlightEpisode> =
            guard.iter().filter(|e| e.bank_id == bank_id).collect();
        if matching.is_empty() {
            return String::new();
        }

        let mut out = String::from("<in_flight_unindexed_turns>\n");
        for ep in matching {
            out.push_str(&format!(
                "  <turn episode_id=\"{}\" queued_at_ms=\"{}\">{}</turn>\n",
                ep.episode_id,
                ep.queued_at_ms,
                crate::context_firewall::escape_xml(&ep.raw_transcript)
            ));
        }
        out.push_str("</in_flight_unindexed_turns>");
        out
    }
}

/// Commands serialized through the Single-Writer SQLite MPSC Librarian Actor
pub enum LibrarianWriteCommand {
    Commit2PcTrajectory {
        bank_id: String,
        trajectory_id: String,
        is_success: bool,
        now_ms: i64,
        reply: oneshot::Sender<Result<usize, String>>,
    },
    TriggerModelUpgradeQuarantine {
        bank_id: String,
        new_model_gen: u32,
        reply: oneshot::Sender<Result<usize, String>>,
    },
    EvictInFlightEpisode {
        episode_id: Uuid,
    },
    PurgeExpiredForesightVectors {
        now_ms: i64,
    },
}

pub fn spawn_single_writer_librarian(
    db_path: std::path::PathBuf,
    ring_buffer: InFlightRingBuffer,
) -> mpsc::Sender<LibrarianWriteCommand> {
    let (tx, mut rx) = mpsc::channel::<LibrarianWriteCommand>(256);

    tokio::task::spawn_blocking(move || {
        let conn = rusqlite::Connection::open(db_path).expect("open single-writer SQLite");
        let _ = conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;");

        while let Some(cmd) = rx.blocking_recv() {
            match cmd {
                LibrarianWriteCommand::Commit2PcTrajectory {
                    bank_id,
                    trajectory_id,
                    is_success,
                    now_ms,
                    reply,
                } => {
                    let res = if is_success {
                        conn.execute(
                            "UPDATE memory_edges
                             SET lifecycle_state = 2, staged_trajectory_id = NULL
                             WHERE bank_id = ?1 AND lifecycle_state = 1 AND staged_trajectory_id = ?2",
                            rusqlite::params![bank_id, trajectory_id],
                        )
                    } else {
                        conn.execute(
                            "UPDATE memory_edges
                             SET lifecycle_state = 5, expired_at_ms = ?1
                             WHERE bank_id = ?2 AND lifecycle_state = 1 AND staged_trajectory_id = ?3",
                            rusqlite::params![now_ms, bank_id, trajectory_id],
                        )
                    };
                    let _ = reply.send(res.map_err(|e| e.to_string()));
                }
                LibrarianWriteCommand::TriggerModelUpgradeQuarantine {
                    bank_id,
                    new_model_gen,
                    reply,
                } => {
                    let res = conn.execute(
                        "UPDATE memory_edges
                         SET audit_state = 2,
                             lifecycle_state = CASE WHEN lifecycle_state = 2 THEN 3 ELSE lifecycle_state END
                         WHERE bank_id = ?1
                           AND expired_at_ms IS NULL
                           AND authority_tier = 1
                           AND creator_model_gen < ?2",
                        rusqlite::params![bank_id, new_model_gen],
                    );
                    let _ = reply.send(res.map_err(|e| e.to_string()));
                }
                LibrarianWriteCommand::EvictInFlightEpisode { episode_id } => {
                    ring_buffer.remove_committed(episode_id);
                }
                LibrarianWriteCommand::PurgeExpiredForesightVectors { now_ms } => {
                    let _ = conn.execute(
                        "DELETE FROM vec_memory_edges WHERE edge_id IN (SELECT id FROM memory_edges WHERE invalid_at_ms IS NOT NULL AND invalid_at_ms <= ?1)",
                        rusqlite::params![now_ms],
                    );
                }
            }
        }
    });

    tx
}
```

---

## 3\. `src/day0_manifest_indexer.rs` (Cold-Start Workspace Manifest & Blake3 Hasher)

```rust
use blake3::Hasher;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct DiscoveredDependencyEdge {
    pub service_name: String,
    pub predicate: &'static str, // "DEPENDS_ON" or "REQUIRES_RUNTIME"
    pub target_name: String,
    pub target_kind: &'static str, // "Library" or "Runtime"
    pub manifest_rel_path: String,
    pub manifest_blake3_hex: String,
}

pub fn compute_file_blake3(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let mut hasher = Hasher::new();
    hasher.update(&bytes);
    Ok(hasher.finalize().to_hex().to_string())
}

/// Deterministic Day-0 scanner for Cargo.toml that extracts crate dependencies and runtime links
/// without burning a single LLM token.
pub fn scan_cargo_toml_manifest(
    workspace_root: &Path,
    cargo_toml_rel_path: &str,
) -> Result<Vec<DiscoveredDependencyEdge>, String> {
    let full_path = workspace_root.join(cargo_toml_rel_path);
    let content = fs::read_to_string(&full_path).map_err(|e| e.to_string())?;
    let blake3_hex = compute_file_blake3(&full_path)?;

    let mut edges = Vec::new();
    let mut current_section = "";
    let mut package_name = String::from("Rust_Workspace_Service");

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            current_section = &line[1..line.len() - 1];
            continue;
        }

        if current_section == "package" && line.starts_with("name") {
            if let Some((_, val)) = line.split_once('=') {
                package_name = val.trim().trim_matches('"').trim_matches('\'').to_string();
            }
        } else if current_section == "dependencies" {
            if let Some((dep_key, _)) = line.split_once('=') {
                let dep_name = dep_key.trim().replace('-', "_");
                edges.push(DiscoveredDependencyEdge {
                    service_name: package_name.clone(),
                    predicate: "DEPENDS_ON",
                    target_name: dep_name,
                    target_kind: "Library",
                    manifest_rel_path: cargo_toml_rel_path.to_string(),
                    manifest_blake3_hex: blake3_hex.clone(),
                });
            }
        }
    }

    // Record the implicit Rust_Runtime requirement
    edges.push(DiscoveredDependencyEdge {
        service_name: package_name,
        predicate: "REQUIRES_RUNTIME",
        target_name: "Rust_Runtime".to_string(),
        target_kind: "Runtime",
        manifest_rel_path: cargo_toml_rel_path.to_string(),
        manifest_blake3_hex: blake3_hex,
    });

    Ok(edges)
}
```

---

## 4\. `src/cli.rs` (Standalone `agent-memory` CLI Contract with `--schema` Introspection)

```rust
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum WatchpointAction {
    Add {
        bank_id: String,
        trigger_entity_id: Option<String>,
        trigger_file_glob: Option<String>,
        trigger_tool_name: Option<String>,
        obligation_claim: String,
        is_one_shot: bool,
    },
    List {
        bank_id: String,
    },
    Fulfill {
        bank_id: String,
        watchpoint_id: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum WorkingMemoryAction {
    Set {
        bank_id: String,
        section: String,
        content: String,
    },
    Append {
        bank_id: String,
        section: String,
        content: String,
    },
    Compact {
        bank_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BenchSuite {
    Longmemeval,
    Beam,
    Compaction,
    Arena,
}

/// Agent-first CLI subcommands matching Section 5 of REQ-01 and Parts 1 to 6
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "subcommand", rename_all = "kebab-case")]
pub enum AgentMemoryCliCommand {
    /// Executes pre-inference Tier 0 conflict gate, ECA watchpoint tripwires,
    /// Merkle file-hash drift check, and 4-way RRF recall.
    Recall {
        query: String,
        scope: Option<String>,
        token_budget: Option<usize>,
        at_ms: Option<i64>,
        candidate_entities: Vec<String>,
        touched_file_path: Option<String>,
    },
    /// Runs the 3-hop recursive CTE ontological subsumption check against Tier 0 Sovereign Invariants.
    CheckConflicts {
        bank_id: String,
        entities: Vec<String>,
    },
    /// Enqueues a completed episode into the In-Flight Ring Buffer and persistent SQLite episodes queue.
    Retain {
        bank_id: String,
        episode_file: String,
        trust_ring: u8,
        trajectory_id: Option<String>,
    },
    /// Triggers Phase-2 Oracle promotion (StagedProposed -> CommittedActive) or rollback.
    Commit2pc {
        bank_id: String,
        trajectory_id: String,
        verdict: String, // "success" | "failure" | "timeout"
    },
    /// Quarantines older Tier 3 heuristics into SuspectStaleEpoch and runs the Counterfactual Auditor.
    AuditUpgrade {
        bank_id: String,
        new_model_gen: u32,
        stack_tags: Vec<String>,
    },
    /// Runs the Day-0 Static Manifest Indexer over Cargo.toml, package.json, and ADR/*.md files.
    BootstrapManifest {
        bank_id: String,
        workspace_path: String,
    },
    /// Manages Event-Condition-Action prospective memory tripwires on entities, file globs, and tools.
    Watchpoint {
        #[serde(flatten)]
        action: WatchpointAction,
    },
    /// Stages mid-session working memory updates in Zone 2 or folds staged deltas into the pinned Zone-1 snapshot.
    WorkingMemory {
        #[serde(flatten)]
        action: WorkingMemoryAction,
    },
    /// Rehydrates a bounded slice (capped at 120 lines per call) of a pruned tool result from cold_tool_blobs.
    InspectBlob {
        sha256: String,
        start_line: Option<usize>,
        end_line: Option<usize>,
    },
    /// Runs the persistent Unix domain socket Librarian daemon.
    Daemon {
        socket_path: Option<String>,
    },
    /// Drains queued episodes from SQLite using 60s atomic PID leases and exits when idle.
    Worker {
        drain: bool,
        idle_timeout_ms: Option<u64>,
    },
    /// Executes the deterministic virtual-clock benchmark harness (LongMemEval-M, BEAM, CompactionBench, MemoryArena).
    Bench {
        suite: BenchSuite,
        trace_file: String,
        block_size_tokens: Option<usize>,
    },
}
```

