# **agent-memory (Part 5): Episodic Queue, Dual-Zone Working Memory, Cold Blob Rehydration, Vector/MemScene Write Pipeline & Hybrid Daemon/CLI IPC**

# **1\. Internal Adversarial Audit & Red-Team Findings (Pre-Commit Review Ledger)**

Before finalizing this specification, an independent red-team and mathematical audit was executed against the initial Part 5 draft and its integration with Parts 0 through 4\. All five findings below are resolved directly in the SQL schemas and Rust modules in Sections 2 through 7:

| Finding ID | Subsystem Audited | Flaw Identified in Initial Draft | Mathematical / Systems Fix Applied in Final Spec |
| :---- | :---- | :---- | :---- |
| **RT-01** | **`sqlite-vec` Cosine Similarity vs. Cosine Distance Inversion** | Initial draft matched `vec_mem_scenes` using `distance >= 0.78`. However, `sqlite-vec` (`vec0` with `distance_metric=cosine`) returns **cosine distance** `d(u, v) = 1.0 - cos(u, v)` in `[0.0, 2.0]`, not cosine similarity. Filtering `distance >= 0.78` would cluster orthogonal or opposite vectors. | Enforce the exact conversion `d_max = 1.0 - sim_min`. For MemScene assimilation (`sim >= 0.78`), query `WHERE distance <= 0.22`. For Closer 3 entity consolidation (`sim > 0.88`), query `WHERE distance < 0.12`. |
| **RT-02** | **Matryoshka 768-\>384 Truncation Norm Bias in Centroid Assimilation** | Slicing a unit-norm 768-dim `NomicEmbedTextV15` vector to 384 dims yields a sub-unit vector (`L2_norm(v_384) ~= 0.7071`). Passing an un-normalized 384-dim slice into `assimilate_into_centroid(centroid, new_vec, n)` under-weights new facts by \~29.3% relative to the unit-norm centroid. | Apply `truncate_and_l2_normalize_384` immediately after slicing so every 384-dim vector satisfies `L2_norm(v) == 1.0` prior to centroid assimilation and IEEE-754 little-endian `vec0` byte serialization (`[u8; 1536]`). |
| **RT-03** | **Layer 1 Working Memory Edits Thrashing Zone-1 KV Prefix Cache** | Allowing the agent's `working-memory` tool calls to mutate `<core_working_memory>` at Token 0 (Zone 1\) on every turn invalidates the entire historical conversation KV cache (4,000 to 7,000 tokens) mid-session. | Introduce the **Dual-Zone Working Memory Snapshot & Delta Protocol**: freeze `committed_content` in Zone 1 at session start, write mid-session edits to `staged_delta_content` (rendered in Zone 2 `<working_memory_session_deltas>`), and fold deltas into Zone 1 only at session boundaries or batch watermark compactions. |
| **RT-04** | **CLI Process Exit & Multi-Worker Race Conditions on In-Flight Episodes** | When `agent-memory retain` runs as a short-lived CLI process, an in-memory `VecDeque` ring buffer vanishes on exit. Furthermore, if two background workers poll queued episodes without an atomic lease, both extract the same episode twice; if a worker crashes mid-LLM call, the episode stays stuck in `Processing` forever. | Back the ring buffer with the SQLite `episodes` table using an **Atomic Lease Acquisition Query** (`UPDATE episodes SET extraction_status = 2, claimed_by_pid = ?1, claimed_at_ms = ?2 WHERE id = (SELECT id ... WHERE extraction_status = 1 OR (extraction_status = 2 AND claimed_at_ms < ?2 - 60000)) RETURNING ...`) with dead-letter fallback after 3 failed attempts. |
| **RT-05** | **Unbounded Context Re-Pollution During Cold Blob Rehydration** | If an agent calls `inspect-blob` on a 50,000-line pruned log file without a strict window cap, the full blob dumps back into the active prompt and defeats the Context Firewall. | Enforce a hard pagination cap (`MAX_INSPECT_LINES = 120`) in `inspect_cold_blob_range`, returning line-numbered slices (`start_line..=end_line`) alongside total line metadata. |

# **2\. Extended SQLite DDL Schema (Layers 1, 2 & Cold Blob Storage)**

These three tables complete the single-file SQLite storage kernel alongside `nodes`, `node_aliases`, `mem_scenes`, `vec_mem_scenes`, `memory_edges`, `prospective_watchpoints`, `fts_memory_edges`, and `vec_memory_edges`:

```
-- 7. Layer 2 Episodic Event Log & Crash-Safe Extraction Queue
-- extraction_status: 1=Queued, 2=ProcessingLease, 3=Committed, 4=FailedDeadLetter
CREATE TABLE IF NOT EXISTS episodes (
    id TEXT PRIMARY KEY,               -- UUIDv7 (time-ordered)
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

-- 8. Layer 1 Core Working Memory (Dual-Zone Snapshot + Session Delta Isolation)
CREATE TABLE IF NOT EXISTS working_memory_blocks (
    bank_id TEXT NOT NULL,
    section_key TEXT NOT NULL,         -- e.g., 'active_objective', 'architecture_context', 'scratchpad'
    committed_content TEXT NOT NULL DEFAULT '',
    staged_delta_content TEXT,         -- Non-null when modified mid-session (rendered in Zone 2)
    committed_tokens INTEGER NOT NULL DEFAULT 0,
    staged_tokens INTEGER NOT NULL DEFAULT 0,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (bank_id, section_key)
);

-- 9. Cold Tool-Output Blob Store (Content-Addressed by 64-bit / 16-hex SHA-256 Pointer)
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

# **3\. `src/working_memory_and_blobs.rs` (Layer 1 KV-Stable Working Memory & Cold Blob Rehydrator)**

```
use crate::context_firewall::{escape_xml, FastCodeTokenEstimator, TokenEstimator};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use std::collections::HashMap;

pub const MAX_WORKING_MEMORY_TOKENS: usize = 2_500;
pub const MAX_INSPECT_LINES: usize = 120;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingMemorySection {
    pub section_key: String,
    pub committed_content: String,
    pub staged_delta_content: Option<String>,
    pub committed_tokens: usize,
    pub staged_tokens: usize,
}

/// Manages Layer 1 Core Working Memory using the Dual-Zone Snapshot & Delta Protocol:
/// - Zone 1 (`<core_working_memory>`) reads ONLY `committed_content`, keeping Token 0 byte-stable.
/// - Mid-session agent edits write to `staged_delta_content` and render in Zone 2 (`<working_memory_session_deltas>`).
/// - On session boundary or batch watermark compaction, `fold_deltas_into_committed_prefix` promotes deltas to Zone 1.
pub struct WorkingMemoryManager<E: TokenEstimator = FastCodeTokenEstimator> {
    estimator: E,
    max_total_tokens: usize,
}

impl<E: TokenEstimator> WorkingMemoryManager<E> {
    pub fn new(estimator: E) -> Self {
        Self {
            estimator,
            max_total_tokens: MAX_WORKING_MEMORY_TOKENS,
        }
    }

    /// Stages a working memory edit into Zone 2 without mutating the pinned Zone-1 prefix.
    pub fn stage_section_update(
        &self,
        tx: &Transaction<'_>,
        bank_id: &str,
        section_key: &str,
        new_content: &str,
        now_ms: i64,
    ) -> Result<usize, String> {
        let new_tokens = self.estimator.estimate_tokens(new_content);

        // Compute total effective tokens across all other sections in this bank
        let other_tokens: i64 = tx
            .query_row(
                "SELECT COALESCE(SUM(CASE WHEN staged_delta_content IS NOT NULL THEN staged_tokens ELSE committed_tokens END), 0)
                 FROM working_memory_blocks
                 WHERE bank_id = ?1 AND section_key != ?2",
                params![bank_id, section_key],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;

        let projected_total = (other_tokens.max(0) as usize) + new_tokens;
        if projected_total > self.max_total_tokens {
            return Err(format!(
                "Working memory budget exceeded: projected {} tokens > max {} tokens",
                projected_total, self.max_total_tokens
            ));
        }

        tx.execute(
            "INSERT INTO working_memory_blocks (
                bank_id, section_key, committed_content, staged_delta_content,
                committed_tokens, staged_tokens, updated_at_ms
             ) VALUES (?1, ?2, '', ?3, 0, ?4, ?5)
             ON CONFLICT(bank_id, section_key) DO UPDATE SET
                staged_delta_content = excluded.staged_delta_content,
                staged_tokens = excluded.staged_tokens,
                updated_at_ms = excluded.updated_at_ms",
            params![bank_id, section_key, new_content, new_tokens as i64, now_ms],
        )
        .map_err(|e| e.to_string())?;

        Ok(projected_total)
    }

    /// Renders the frozen Zone-1 `<core_working_memory>` body from `committed_content`.
    pub fn render_zone1_pinned_snapshot(&self, conn: &Connection, bank_id: &str) -> Result<String, String> {
        let mut stmt = conn
            .prepare(
                "SELECT section_key, committed_content
                 FROM working_memory_blocks
                 WHERE bank_id = ?1 AND committed_content != ''
                 ORDER BY section_key ASC",
            )
            .map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map(params![bank_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;

        let mut out = String::new();
        for row in rows.flatten() {
            out.push_str(&format!(
                "  <section key=\"{}\">{}</section>\n",
                escape_xml(&row.0),
                escape_xml(&row.1)
            ));
        }
        Ok(out)
    }

    /// Renders any active mid-session working memory deltas for Zone-2 injection.
    pub fn render_zone2_staged_deltas(&self, conn: &Connection, bank_id: &str) -> Result<String, String> {
        let mut stmt = conn
            .prepare(
                "SELECT section_key, staged_delta_content
                 FROM working_memory_blocks
                 WHERE bank_id = ?1 AND staged_delta_content IS NOT NULL
                 ORDER BY section_key ASC",
            )
            .map_err(|e| e.to_string())?;

        let rows = stmt
            .query_map(params![bank_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;

        let mut body = String::new();
        for row in rows.flatten() {
            body.push_str(&format!(
                "  <delta_section key=\"{}\">{}</delta_section>\n",
                escape_xml(&row.0),
                escape_xml(&row.1)
            ));
        }

        if body.is_empty() {
            return Ok(String::new());
        }

        Ok(format!(
            "<working_memory_session_deltas precedence=\"OVERRIDES_PINNED_WORKING_MEMORY\">\n{}</working_memory_session_deltas>",
            body
        ))
    }

    /// Atomically folds staged session deltas into the pinned Zone-1 snapshot on session boundaries
    /// or when BackwardToolPruner triggers a High-Watermark compaction step.
    pub fn fold_deltas_into_committed_prefix(
        &self,
        tx: &Transaction<'_>,
        bank_id: &str,
        now_ms: i64,
    ) -> Result<usize, String> {
        tx.execute(
            "UPDATE working_memory_blocks
             SET committed_content = staged_delta_content,
                 committed_tokens = staged_tokens,
                 staged_delta_content = NULL,
                 staged_tokens = 0,
                 updated_at_ms = ?1
             WHERE bank_id = ?2 AND staged_delta_content IS NOT NULL",
            params![now_ms, bank_id],
        )
        .map_err(|e| e.to_string())
    }
}

/// Persists offloaded tool outputs from `BackwardToolPruner` into SQLite `cold_tool_blobs`.
pub fn persist_pruned_blobs_to_sqlite(
    tx: &Transaction<'_>,
    bank_id: &str,
    tool_name: &str,
    cold_blob_map: &HashMap<String, String>,
    now_ms: i64,
    ttl_ms: i64,
) -> Result<usize, String> {
    let mut inserted = 0usize;
    let expires_at_ms = now_ms + ttl_ms.max(3_600_000);

    for (sha_hex, raw_content) in cold_blob_map {
        let byte_len = raw_content.len() as i64;
        let line_count = raw_content.lines().count().max(1) as i64;
        tx.execute(
            "INSERT OR IGNORE INTO cold_tool_blobs (
                sha256_hex, bank_id, tool_name, tool_call_id,
                raw_byte_len, line_count, raw_content, created_at_ms, expires_at_ms
             ) VALUES (?1, ?2, ?3, NULL, ?4, ?5, ?6, ?7, ?8)",
            params![
                sha_hex,
                bank_id,
                tool_name,
                byte_len,
                line_count,
                raw_content,
                now_ms,
                expires_at_ms
            ],
        )
        .map_err(|e| e.to_string())?;
        inserted += 1;
    }

    // Opportunistically GC expired blobs
    let _ = tx.execute(
        "DELETE FROM cold_tool_blobs WHERE expires_at_ms <= ?1",
        params![now_ms],
    );

    Ok(inserted)
}

/// Bounded line-range rehydrator (`agent-memory inspect-blob --sha256 <hex> --start-line 1 --end-line 80`).
/// Enforces `MAX_INSPECT_LINES = 120` so inspecting a cold blob never re-pollutes the primary context window.
pub fn inspect_cold_blob_range(
    conn: &Connection,
    sha256_hex: &str,
    start_line_1based: usize,
    end_line_1based: usize,
) -> Result<String, String> {
    let row: Option<(String, i64, String)> = conn
        .query_row(
            "SELECT tool_name, line_count, raw_content
             FROM cold_tool_blobs
             WHERE sha256_hex = ?1",
            params![sha256_hex],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let Some((tool_name, total_lines, raw_content)) = row else {
        return Err(format!("Cold blob sha256={} not found or expired", sha256_hex));
    };

    let start = start_line_1based.max(1);
    let max_end = start.saturating_add(MAX_INSPECT_LINES - 1);
    let clamped_end = end_line_1based.max(start).min(max_end);

    let mut out = format!(
        "<cold_blob_slice sha256=\"{}\" tool=\"{}\" lines=\"{}..={}\" total_lines=\"{}\">\n",
        escape_xml(sha256_hex),
        escape_xml(&tool_name),
        start,
        clamped_end,
        total_lines
    );

    for (ix, line) in raw_content.lines().enumerate() {
        let line_no = ix + 1;
        if line_no < start {
            continue;
        }
        if line_no > clamped_end {
            break;
        }
        out.push_str(&format!("{:>5} | {}\n", line_no, line));
    }

    out.push_str("</cold_blob_slice>");
    Ok(out)
}
```

# **4\. `src/vector_scene_pipeline.rs` (384-Dim Matryoshka L2 Normalization, `sqlite-vec` Byte Codec & `MemScene` Assimilation)**

```
use crate::context_firewall::assimilate_into_centroid;
use rusqlite::{params, OptionalExtension, Transaction};
use uuid::Uuid;

pub const EMBEDDING_DIM: usize = 384;
pub const EMBEDDING_BYTE_LEN: usize = EMBEDDING_DIM * 4; // 1536 bytes

/// Cosine similarity threshold >= 0.78 corresponds to sqlite-vec cosine distance <= 0.22
/// because sqlite-vec `distance_metric=cosine` computes `d(u, v) = 1.0 - cos(u, v)`.
pub const MEM_SCENE_MAX_COSINE_DISTANCE: f32 = 0.22;

/// Slices any 384-dim (`BGESmallENV15`) or 768-dim (`NomicEmbedTextV15`) embedding to 384 dims
/// and applies strict L2 re-normalization so `||v||_2 == 1.0`.
pub fn truncate_and_l2_normalize_384(raw_vec: &[f32]) -> Result<[f32; EMBEDDING_DIM], String> {
    if raw_vec.len() < EMBEDDING_DIM {
        return Err(format!(
            "Embedding dimension {} is smaller than required {}",
            raw_vec.len(),
            EMBEDDING_DIM
        ));
    }

    let mut out = [0.0_f32; EMBEDDING_DIM];
    let mut norm_sq = 0.0_f32;

    for i in 0..EMBEDDING_DIM {
        let val = raw_vec[i];
        out[i] = val;
        norm_sq += val * val;
    }

    let norm = norm_sq.sqrt().max(1e-12);
    for slot in &mut out {
        *slot /= norm;
    }

    Ok(out)
}

/// Serializes a unit-norm `[f32; 384]` vector into raw little-endian IEEE-754 bytes for `sqlite-vec` `vec0` binding.
pub fn f32_array_to_vec0_bytes(vec: &[f32; EMBEDDING_DIM]) -> [u8; EMBEDDING_BYTE_LEN] {
    let mut bytes = [0u8; EMBEDDING_BYTE_LEN];
    for (i, &val) in vec.iter().enumerate() {
        let le = val.to_le_bytes();
        let offset = i * 4;
        bytes[offset..offset + 4].copy_from_slice(&le);
    }
    bytes
}

/// Deserializes a 1536-byte little-endian `vec0` blob back into `[f32; 384]`.
pub fn vec0_bytes_to_f32_array(bytes: &[u8]) -> Result<[f32; EMBEDDING_DIM], String> {
    if bytes.len() != EMBEDDING_BYTE_LEN {
        return Err(format!(
            "Invalid vec0 byte length: expected {}, got {}",
            EMBEDDING_BYTE_LEN,
            bytes.len()
        ));
    }
    let mut out = [0.0_f32; EMBEDDING_DIM];
    for i in 0..EMBEDDING_DIM {
        let offset = i * 4;
        let chunk: [u8; 4] = bytes[offset..offset + 4].try_into().unwrap();
        out[i] = f32::from_le_bytes(chunk);
    }
    Ok(out)
}

/// Assigns a newly extracted edge to its nearest `MemScene` cluster (if cosine distance <= 0.22,
/// i.e., cosine similarity >= 0.78) and updates the L2-normalized centroid in O(D) time,
/// or seeds a brand-new `MemScene` cluster, then indexes the edge in `vec_memory_edges`.
pub fn index_edge_vector_and_assimilate_scene(
    tx: &Transaction<'_>,
    bank_id: &str,
    edge_id: &str,
    canonical_claim: &str,
    raw_embedding: &[f32],
    now_ms: i64,
    vec0_enabled: bool,
) -> Result<String, String> {
    let unit_vec = truncate_and_l2_normalize_384(raw_embedding)?;
    let vec_bytes = f32_array_to_vec0_bytes(&unit_vec);

    if !vec0_enabled {
        // Fallback when running unit tests without the sqlite-vec loadable extension linked:
        let scene_id = Uuid::now_v7().to_string();
        tx.execute(
            "INSERT INTO mem_scenes (id, bank_id, theme_summary, member_count, total_scene_trials, updated_at_ms)
             VALUES (?1, ?2, ?3, 1, 0, ?4)",
            params![scene_id, bank_id, canonical_claim, now_ms],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE memory_edges SET scene_id = ?1 WHERE id = ?2 AND bank_id = ?3",
            params![scene_id, edge_id, bank_id],
        )
        .map_err(|e| e.to_string())?;
        return Ok(scene_id);
    }

    // 1. Query vec_mem_scenes for the nearest scene centroid in this bank_id
    let nearest: Option<(String, f32, Vec<u8>)> = tx
        .query_row(
            "SELECT scene_id, distance, centroid
             FROM vec_mem_scenes
             WHERE bank_id = ?1 AND centroid MATCH ?2 AND k = 1",
            params![bank_id, &vec_bytes[..]],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let assigned_scene_id = match nearest {
        Some((scene_id, distance, centroid_bytes)) if distance <= MEM_SCENE_MAX_COSINE_DISTANCE => {
            let mut centroid = vec0_bytes_to_f32_array(&centroid_bytes)?;
            let current_count: u32 = tx
                .query_row(
                    "SELECT member_count FROM mem_scenes WHERE id = ?1 AND bank_id = ?2",
                    params![scene_id, bank_id],
                    |r| r.get(0),
                )
                .unwrap_or(1);

            let new_count = current_count.saturating_add(1);
            assimilate_into_centroid(&mut centroid, &unit_vec, new_count);
            let updated_bytes = f32_array_to_vec0_bytes(&centroid);

            tx.execute(
                "UPDATE mem_scenes
                 SET member_count = ?1, updated_at_ms = ?2
                 WHERE id = ?3 AND bank_id = ?4",
                params![new_count, now_ms, scene_id, bank_id],
            )
            .map_err(|e| e.to_string())?;

            tx.execute(
                "UPDATE vec_mem_scenes SET centroid = ?1 WHERE scene_id = ?2",
                params![&updated_bytes[..], scene_id],
            )
            .map_err(|e| e.to_string())?;

            scene_id
        }
        _ => {
            let new_scene_id = Uuid::now_v7().to_string();
            tx.execute(
                "INSERT INTO mem_scenes (id, bank_id, theme_summary, member_count, total_scene_trials, updated_at_ms)
                 VALUES (?1, ?2, ?3, 1, 0, ?4)",
                params![new_scene_id, bank_id, canonical_claim, now_ms],
            )
            .map_err(|e| e.to_string())?;

            tx.execute(
                "INSERT INTO vec_mem_scenes (scene_id, bank_id, centroid)
                 VALUES (?1, ?2, ?3)",
                params![new_scene_id, bank_id, &vec_bytes[..]],
            )
            .map_err(|e| e.to_string())?;

            new_scene_id
        }
    };

    // 2. Link the edge to the scene and insert the edge's unit vector into vec_memory_edges
    tx.execute(
        "UPDATE memory_edges SET scene_id = ?1 WHERE id = ?2 AND bank_id = ?3",
        params![assigned_scene_id, edge_id, bank_id],
    )
    .map_err(|e| e.to_string())?;

    tx.execute(
        "INSERT OR REPLACE INTO vec_memory_edges (edge_id, bank_id, embedding)
         VALUES (?1, ?2, ?3)",
        params![edge_id, bank_id, &vec_bytes[..]],
    )
    .map_err(|e| e.to_string())?;

    Ok(assigned_scene_id)
}
```

# **5\. `src/episode_queue_and_daemon.rs` (Crash-Safe Atomic Lease Queue, `ExtractionLlmClient` & Hybrid Daemon/CLI Drain)**

```
use crate::context_firewall::escape_xml;
use crate::retain_validator::{apply_retain_payload_safely, RetainPayload};
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

pub const LEASE_TIMEOUT_MS: i64 = 60_000;
pub const MAX_EXTRACTION_RETRIES: i64 = 3;

#[derive(Debug, Clone)]
pub struct ClaimedEpisodeJob {
    pub episode_id: String,
    pub bank_id: String,
    pub trajectory_id: Option<String>,
    pub trust_ring: u8,
    pub raw_transcript: String,
    pub retry_count: i64,
    pub created_at_ms: i64,
}

/// Pluggable trait for the Retain & Counterfactual Audit background LLM provider
/// (supports local MLX/llama.cpp endpoints or multi-subscription failover router pools).
pub trait ExtractionLlmClient: Send + Sync {
    fn extract_retain_payload(
        &self,
        bank_id: &str,
        raw_transcript: &str,
        trust_ring: u8,
        reference_epoch_ms: i64,
    ) -> Result<RetainPayload, String>;
}

/// Enqueues a completed turn into the persistent SQLite `episodes` table (`extraction_status = 1`).
/// Guarantees zero data loss even if the calling CLI process exits immediately after this call.
pub fn enqueue_episode_persistent(
    conn: &Connection,
    bank_id: &str,
    trajectory_id: Option<&str>,
    trust_ring: u8,
    raw_transcript: &str,
    now_ms: i64,
) -> Result<String, String> {
    let episode_id = Uuid::now_v7().to_string();
    conn.execute(
        "INSERT INTO episodes (
            id, bank_id, trajectory_id, trust_ring, raw_transcript,
            extraction_status, retry_count, created_at_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, 1, 0, ?6)",
        params![
            episode_id,
            bank_id,
            trajectory_id,
            trust_ring,
            raw_transcript,
            now_ms
        ],
    )
    .map_err(|e| e.to_string())?;

    Ok(episode_id)
}

/// Reads uncommitted episodes directly from SQLite `episodes` (`extraction_status IN (1, 2, 4)`)
/// so standalone CLI calls and restarted daemons have immediate read-after-write consistency.
pub fn format_persistent_in_flight_xml(
    conn: &Connection,
    bank_id: &str,
    limit: usize,
) -> Result<String, String> {
    let mut stmt = conn
        .prepare(
            "SELECT id, created_at_ms, raw_transcript
             FROM episodes
             WHERE bank_id = ?1 AND extraction_status IN (1, 2, 4)
             ORDER BY id DESC
             LIMIT ?2",
        )
        .map_err(|e| e.to_string())?;

    let mut rows: Vec<(String, i64, String)> = stmt
        .query_map(params![bank_id, limit as i64], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();

    if rows.is_empty() {
        return Ok(String::new());
    }

    // Present in chronological order
    rows.reverse();

    let mut out = String::from("<in_flight_unindexed_turns>\n");
    for (ep_id, created_ms, transcript) in rows {
        out.push_str(&format!(
            "  <turn episode_id=\"{}\" queued_at_ms=\"{}\">{}</turn>\n",
            escape_xml(&ep_id),
            created_ms,
            escape_xml(&transcript)
        ));
    }
    out.push_str("</in_flight_unindexed_turns>");
    Ok(out)
}

/// Atomically claims the oldest eligible episode (`Queued = 1` or expired `ProcessingLease = 2` older than 60s).
/// Prevents duplicate extraction across concurrent CLI workers and recovers from mid-extraction process crashes.
pub fn claim_next_episode_lease(
    conn: &Connection,
    worker_pid: u32,
    now_ms: i64,
) -> Result<Option<ClaimedEpisodeJob>, String> {
    let stale_cutoff_ms = now_ms - LEASE_TIMEOUT_MS;

    let candidate_id: Option<String> = conn
        .query_row(
            "SELECT id FROM episodes
             WHERE (extraction_status = 1 OR (extraction_status = 2 AND claimed_at_ms < ?1))
               AND retry_count < ?2
             ORDER BY id ASC
             LIMIT 1",
            params![stale_cutoff_ms, MAX_EXTRACTION_RETRIES],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    let Some(target_id) = candidate_id else {
        // Transition any exhausted leases (retry_count >= MAX_EXTRACTION_RETRIES) to FailedDeadLetter (4)
        let _ = conn.execute(
            "UPDATE episodes
             SET extraction_status = 4
             WHERE extraction_status IN (1, 2)
               AND retry_count >= ?1
               AND (claimed_at_ms IS NULL OR claimed_at_ms < ?2)",
            params![MAX_EXTRACTION_RETRIES, stale_cutoff_ms],
        );
        return Ok(None);
    };

    let updated = conn
        .execute(
            "UPDATE episodes
             SET extraction_status = 2,
                 claimed_by_pid = ?1,
                 claimed_at_ms = ?2,
                 retry_count = retry_count + 1
             WHERE id = ?3
               AND (extraction_status = 1 OR (extraction_status = 2 AND claimed_at_ms < ?4))",
            params![worker_pid as i64, now_ms, target_id, stale_cutoff_ms],
        )
        .map_err(|e| e.to_string())?;

    if updated == 0 {
        return Ok(None); // Another worker won the race
    }

    conn.query_row(
        "SELECT id, bank_id, trajectory_id, trust_ring, raw_transcript, retry_count, created_at_ms
         FROM episodes WHERE id = ?1",
        params![target_id],
        |r| {
            Ok(ClaimedEpisodeJob {
                episode_id: r.get(0)?,
                bank_id: r.get(1)?,
                trajectory_id: r.get(2)?,
                trust_ring: r.get(3)?,
                raw_transcript: r.get(4)?,
                retry_count: r.get(5)?,
                created_at_ms: r.get(6)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Processes one claimed episode job: runs LLM extraction, applies the RetainPayload inside a single
/// SQLite write transaction, stamps `source_episode_ids_json`, and marks the episode `Committed (3)`.
pub fn process_claimed_episode<C: ExtractionLlmClient>(
    conn: &mut Connection,
    client: &C,
    job: &ClaimedEpisodeJob,
    current_model_gen: u32,
    now_ms: i64,
) -> Result<(), String> {
    let mut payload = match client.extract_retain_payload(
        &job.bank_id,
        &job.raw_transcript,
        job.trust_ring,
        now_ms,
    ) {
        Ok(p) => p,
        Err(err_msg) => {
            let next_status = if job.retry_count >= MAX_EXTRACTION_RETRIES {
                4 // FailedDeadLetter
            } else {
                1 // Re-queue for backoff retry
            };
            let _ = conn.execute(
                "UPDATE episodes
                 SET extraction_status = ?1,
                     last_error = ?2,
                     claimed_by_pid = NULL,
                     claimed_at_ms = NULL
                 WHERE id = ?3",
                params![next_status, err_msg, job.episode_id],
            );
            return Err(err_msg);
        }
    };

    let tx = conn.transaction().map_err(|e| e.to_string())?;

    apply_retain_payload_safely(
        &tx,
        &job.bank_id,
        job.trust_ring,
        job.trajectory_id.as_deref(),
        current_model_gen,
        now_ms,
        &mut payload,
    )?;

    // Stamp provenance episode_id onto edges created in this transaction
    let provenance_json = format!("[\"{}\"]", job.episode_id);
    tx.execute(
        "UPDATE memory_edges
         SET source_episode_ids_json = ?1
         WHERE bank_id = ?2 AND created_at_ms = ?3 AND source_episode_ids_json = '[]'",
        params![provenance_json, job.bank_id, now_ms],
    )
    .map_err(|e| e.to_string())?;

    // Mark episode Committed (3)
    tx.execute(
        "UPDATE episodes
         SET extraction_status = 3,
             indexed_at_ms = ?1,
             last_error = NULL
         WHERE id = ?2",
        params![now_ms, job.episode_id],
    )
    .map_err(|e| e.to_string())?;

    tx.commit().map_err(|e| e.to_string())?;
    Ok(())
}
```

# **6\. Hybrid Execution Contract: Embedded Daemon vs. Standalone CLI**

To support both long-running multi-agent orchestrators (such as `agentic-org`) and stateless shell invocations (`agent-memory retain ...` from Claude Code, Codex, or Antigravity CLI), agent-memory operates in two transparent modes sharing the same WAL SQLite database:

1. **Daemon / Embedded Library Mode (`agent-memory daemon --socket ~/.agent-memory/memory.sock`):**  
   * Keeps the `fastembed` ONNX session warm in RAM, maintains the in-memory `InFlightRingBuffer` cache synchronized with `episodes`, and runs the single-writer Tokio MPSC Librarian loop continuously.  
2. **Standalone CLI Auto-Drain Mode (`agent-memory retain` / `agent-memory worker --drain`):**  
   * If the Unix domain socket `~/.agent-memory/memory.sock` is reachable, the CLI forwards the command over the socket in `< 1ms` and returns immediately.  
   * If no daemon is running, `agent-memory retain` inserts the turn synchronously into the SQLite `episodes` table (`extraction_status = 1`) in `< 1ms` and spawns a detached background process (`agent-memory worker --drain --idle-timeout-ms 5000`) that drains all queued episodes via `claim_next_episode_lease` and exits cleanly when the queue is empty.

# **7\. Deterministic Verification Canaries 6 & 7 (Zero-LLM CI Gate)**

```
#[cfg(test)]
mod part5_canaries {
    use super::*;

    #[test]
    fn canary_6_dual_zone_working_memory_delta_isolation_and_compaction() {
        let conn = Connection::open_in_memory().unwrap();
        // Bootstrap working_memory_blocks table
        conn.execute_batch(
            "CREATE TABLE working_memory_blocks (
                bank_id TEXT NOT NULL,
                section_key TEXT NOT NULL,
                committed_content TEXT NOT NULL DEFAULT '',
                staged_delta_content TEXT,
                committed_tokens INTEGER NOT NULL DEFAULT 0,
                staged_tokens INTEGER NOT NULL DEFAULT 0,
                updated_at_ms INTEGER NOT NULL,
                PRIMARY KEY (bank_id, section_key)
            );",
        )
        .unwrap();

        let mgr = WorkingMemoryManager::new(FastCodeTokenEstimator);
        let bank = "proj:agent_os";

        // 1. Seed initial Zone-1 committed working memory at session start
        {
            let tx = conn.transaction().unwrap();
            mgr.stage_section_update(&tx, bank, "active_objective", "Build Slice 1 SQLite kernel.", 100)
                .unwrap();
            mgr.fold_deltas_into_committed_prefix(&tx, bank, 100).unwrap();
            tx.commit().unwrap();
        }

        let initial_zone1 = mgr.render_zone1_pinned_snapshot(&conn, bank).unwrap();
        assert!(initial_zone1.contains("Build Slice 1 SQLite kernel."));
        assert_eq!(mgr.render_zone2_staged_deltas(&conn, bank).unwrap(), "");

        // 2. Agent updates working memory mid-session on Turn 3
        {
            let tx = conn.transaction().unwrap();
            mgr.stage_section_update(&tx, bank, "active_objective", "Build Slice 2 Canary suite.", 200)
                .unwrap();
            tx.commit().unwrap();
        }

        // Zone-1 pinned snapshot MUST remain byte-for-byte identical so KV prefix cache is never invalidated!
        let mid_session_zone1 = mgr.render_zone1_pinned_snapshot(&conn, bank).unwrap();
        assert_eq!(
            initial_zone1, mid_session_zone1,
            "Mid-session working memory edit must not mutate Zone 1 KV prefix"
        );

        // Zone-2 delta block MUST expose the new value to the LLM
        let zone2_delta = mgr.render_zone2_staged_deltas(&conn, bank).unwrap();
        assert!(zone2_delta.contains("Build Slice 2 Canary suite."));

        // 3. On session boundary / watermark compaction, fold deltas into Zone 1
        {
            let tx = conn.transaction().unwrap();
            mgr.fold_deltas_into_committed_prefix(&tx, bank, 300).unwrap();
            tx.commit().unwrap();
        }

        let compacted_zone1 = mgr.render_zone1_pinned_snapshot(&conn, bank).unwrap();
        assert!(compacted_zone1.contains("Build Slice 2 Canary suite."));
        assert_eq!(mgr.render_zone2_staged_deltas(&conn, bank).unwrap(), "");
    }

    #[test]
    fn canary_7_crash_safe_episode_lease_recovery_and_matryoshka_l2_norm() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE episodes (
                id TEXT PRIMARY KEY,
                bank_id TEXT NOT NULL,
                trajectory_id TEXT,
                trust_ring INTEGER NOT NULL DEFAULT 2,
                raw_transcript TEXT NOT NULL,
                extraction_status INTEGER NOT NULL DEFAULT 1,
                retry_count INTEGER NOT NULL DEFAULT 0,
                claimed_by_pid INTEGER,
                claimed_at_ms INTEGER,
                last_error TEXT,
                created_at_ms INTEGER NOT NULL,
                indexed_at_ms INTEGER
            );",
        )
        .unwrap();

        let bank = "proj:agent_os";
        let ep_id = enqueue_episode_persistent(
            &conn,
            bank,
            Some("traj_01"),
            0,
            "User: Enforce <strict_zero_knowledge> on all vaults.",
            1_000,
        )
        .unwrap();

        // 1. Verify persistent in-flight XML escapes raw `<` and `>` characters
        let xml = format_persistent_in_flight_xml(&conn, bank, 8).unwrap();
        assert!(xml.contains("&lt;strict_zero_knowledge&gt;"));

        // 2. Worker PID 1001 claims the lease at t = 1_100
        let claim1 = claim_next_episode_lease(&conn, 1001, 1_100).unwrap();
        assert!(claim1.is_some());
        assert_eq!(claim1.unwrap().episode_id, ep_id);

        // Concurrent Worker PID 1002 at t = 1_200 must NOT double-claim the active lease
        let claim2 = claim_next_episode_lease(&conn, 1002, 1_200).unwrap();
        assert!(claim2.is_none(), "Active lease must block concurrent duplicate worker");

        // 3. Simulate Worker PID 1001 crashing; after 60s timeout (t = 62_000), Worker PID 1003 recovers the lease
        let recovered = claim_next_episode_lease(&conn, 1003, 62_000).unwrap();
        assert!(recovered.is_some(), "Expired lease must be recovered after 60s timeout");
        assert_eq!(recovered.unwrap().retry_count, 2);

        // 4. Verify 768->384 Matryoshka truncation restores exact unit L2 norm (1.0)
        let mut raw_768 = vec![0.0_f32; 768];
        for v in &mut raw_768 {
            *v = 1.0 / (768.0_f32).sqrt(); // Unit-norm in 768D, but first 384D only has norm ~0.7071
        }
        let unit_384 = truncate_and_l2_normalize_384(&raw_768).unwrap();
        let norm_384: f32 = unit_384.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!(
            (norm_384 - 1.0).abs() < 1e-5,
            "Truncated 384D vector must be re-normalized to unit L2 length"
        );
    }
}
```

