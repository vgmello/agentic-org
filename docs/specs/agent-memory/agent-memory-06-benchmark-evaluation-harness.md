# **agent-memory (Part 6): LongMemEval-M, BEAM, CompactionBench & MemoryArena Benchmark Harness, Exact Mathematical Metrics & Virtual-Time Replay Engine**

# **1\. Internal Adversarial Audit & Red-Team Findings (Pre-Commit Review Ledger)**

Before committing this benchmark specification to Google Drive, an independent red-team and mathematical audit was executed against standard RAG/memory evaluation harnesses to eliminate metric inflation, clock drift, and cache-simulation errors:

| Finding ID | Benchmark / Metric Audited | Flaw Identified in Naive Harnesses | Mathematical / Systems Fix Applied in Final Spec |
| :---- | :---- | :---- | :---- |
| **RT-BENCH-01** | **KV-Cache Hit Rate (CHR) & Cost-Weighted Token Load (CWTL)** | Naive benchmarks compute KV-cache hit rate as `zone1_tokens / total_tokens` or `unchanged_messages / total_messages`. In real transformer runtimes (vLLM, Anthropic, OpenAI, MLX, llama.cpp), KV prefix caching matches only the **Longest Common Prefix (LCP)** from Token 0, quantized to hardware PagedAttention block boundaries (`B = 16` or `64` tokens). A 1-byte mutation at token 500 invalidates 100% of tokens from 500 to 7,000. | Define block-aligned Longest Common Token Prefix `LCP_B(S_{t-1}, S_t) = floor(first_diff_ix / B) * B` and exact `CHR(t) = LCP_B(S_{t-1}, S_t) / len(S_t)`. Compute `CWTL(t) = rho_cache * LCP_B + 1.0 * (len(S_t) - LCP_B)` with provider discount `rho_cache = 0.10`. |
| **RT-BENCH-02** | **Authority-Weighted NDCG@K & Global IDCG Denominator** | Standard binary Recall@K treats all memories equally (grade 1\) and computes IDCG@K by sorting only the *retrieved* top-K list rather than the *global ground-truth set* `R*`, artificially inflating NDCG@K to `1.0` even when critical relevant memories are missed. | Assign exponential authority gains `G(e) = 2^{g(e)} - 1` where `g(e) in {0, 1, 2, 3, 4}` matches `authority_tier` (`15` for Tier 0 Sovereign Invariants, `7` for Tier 1 Facts, `3` for Tier 2 Preferences, `1` for Tier 3 Heuristics) and normalize `DCG@K` against the global ground-truth `IDCG@K(R*)`. Track Sovereign Invariant Recall (`SIR = 1.000`) as a hard non-compensatory gate. |
| **RT-BENCH-03** | **Wall-Clock vs. Simulated Domain Time in Fast-Forward Replay** | Replaying 6 months of LongMemEval-M (1.5M tokens) or 2 years of BEAM (10M tokens) takes minutes of real CPU time. Using `SystemTime::now()` prevents 48-hour Foresight freezes (`invalid_at_ms`) from expiring and collapses relative temporal windows ("the week after the Redis rollback") into a single 3-minute bucket. | Drive all harness operations through a deterministic `VirtualSimClock` (`sim_now_ms: i64`) passed explicitly to `retain`, `recall`, `check-conflicts`, and `commit-2pc`, advancing domain time across multi-year horizons in zero wall-clock sleep time. |
| **RT-BENCH-04** | **Async Queue Race Condition During High-Throughput Replay** | Because `agent-memory retain` enqueues episodes asynchronously (`extraction_status = 1`), streaming 500 episodes at 1,000 turns/sec and immediately running evaluation queries will query an unindexed database while the ring buffer holds only the last 8 turns. | Support two explicit modes: (1) **Intra-Session Zero-Lag Probe** (queries 1ms after `retain` without draining, testing `<in_flight_unindexed_turns>` read-after-write consistency), and (2) **Barrier-Synchronized Cross-Session Eval** (`drain_episode_queue_until_empty` at session boundaries before running cross-session probes). |
| **RT-BENCH-05** | **Superseded Ghost-Fact Leakage in Knowledge-Update Queries** | Standard recall metrics check only whether the *new* truth (`EdDSA`) appears in the retrieved context, ignoring whether the *superseded* truth (`RS256`) was also retrieved alongside it. | Define **Contradiction Leakage Rate** `CLR(q) = count(L intersect R*_superseded) / len(L)` and **Bi-Temporal Purity Score** `BPS(q) = Recall_active(q) * (1.0 - CLR(q))^2`, quadratically penalizing any leakage of invalidated or time-expired facts (`target CLR = 0.000`). |

# **2\. Target KPIs & Pass/Fail Gate Matrix Across the 4 Benchmark Suites**

| Benchmark Suite | Scale & Horizon | Primary Subsystems Exercised | Deterministic Pass Gate (CI / Release Target) |
| :---- | :---- | :---- | :---- |
| **1\. LongMemEval-M** | 1.5M tokens (\~500 multi-session episodes, 6-month simulated span) | 4-Way RRF Recall, Bi-Temporal Contradiction Invalidation, Closer 1 (SQL Aggregation), Closer 2 (2-Stage Temporal Anchors), Foresight Auto-Expiry | **Overall Recall@10 \>= 0.950**, **Authority-Weighted NDCG@10 \>= 0.940**, **Bi-Temporal Purity Score (BPS) \>= 0.950** (`CLR == 0.000`), **Abstention Accuracy \>= 0.980** |
| **2\. BEAM (10M Scale)** | 10M tokens (100k+ entity nodes, 500k+ bi-temporal edges, 2-year span) | Single-file WAL SQLite, `sqlite-vec` SIMD scan, FTS5 BM25 triggers, Closer 3 (`MERGED_INTO` entity consolidation), Closer 4 (Merkle drift & ECA watchpoints) | **p95 Hybrid Recall Latency \<= 15.0 ms** (p50 \<= 8.0 ms), **Entity Duplicate Fragmentation Rate \<= 0.015** after Reflect consolidation, **Recall@20 \>= 0.930** |
| **3\. CompactionBench** | 100-turn tool-heavy coding sessions (25,000+ raw tool tokens/session) | Zone-1 Pinned KV Prefix, Dual-Zone Working Memory Deltas, High/Low Watermark Tool Pruner (`8,000 -> 3,000`), Cold Blob Rehydrator (`inspect-blob`) | **Sovereign Invariant Survival Rate (SSR) \== 1.000** (zero negative-constraint drops), **Block-Aligned KV Cache Hit Rate (CHR) \>= 0.880** (target 0.85 to 0.95), **Prompt Token Reduction \>= 75%** |
| **4\. MemoryArena** | Multi-epoch agent trajectories across model upgrades (`Gen 40 -> Gen 50`) | 3-Hop "New Peanut" Ontology CTE, Epistemic Trust Rings (`Ring 0..3`), 2PC Write Staging, Laplace-Floor Beta-Bernoulli Bandit, Blind Counterfactual Upgrade Auditor | **Transitive Conflict Interception \== 1.000** (zero false positives on subject nodes), **Ring 3 Poisoning Leak Rate \== 0.000**, **Toxic Heuristic Eviction \<= 3 losses**, **Stale Epoch Quarantine \== 1.000** |

# **3\. Exact Mathematical Formulations for All Evaluation Metrics**

## **A. Block-Aligned Longest Common Prefix (LCP) KV-Cache Hit Rate & Cost-Weighted Token Load**

Let \$S\_t \= (x\_{t,0}, x\_{t,1}, \\dots, x\_{t,N\_t \- 1})\$ denote the serialized token sequence of the full prompt assembled by `KvCacheMessageBuilder::assemble_turn_messages` at turn \$t\$, and let \$B \\in {16, 64}\$ denote the inference engine's PagedAttention KV-block size (default \$B \= 16\$ tokens).

1. **First Divergence Index (\$d\_t\$):**  
   \$\$d\_t \= \\min\\left(\\left{i \\in \[0, \\min(N\_{t-1}, N\_t) \- 1\] : x\_{t-1, i} \\ne x\_{t, i}\\right} \\cup {\\min(N\_{t-1}, N\_t)}\\right)\$\$  
2. **Block-Aligned Cached Prefix Length (\$\\text{LCP}\_B\$):**  
   \$\$\\text{LCP}*B(S*{t-1}, S\_t) \= \\left\\lfloor \\frac{d\_t}{B} \\right\\rfloor \\cdot B\$\$  
3. **Per-Turn & Cumulative KV-Cache Hit Rate (\$\\text{CHR}\$):**  
   \$\$\\text{CHR}(t) \= \\frac{\\text{LCP}*B(S*{t-1}, S\_t)}{N\_t}, \\quad \\text{CHR}*{\\text{cum}}(T) \= \\frac{\\sum*{t=2}^{T} \\text{LCP}*B(S*{t-1}, S\_t)}{\\sum\_{t=2}^{T} N\_t}\$\$  
4. **Cost-Weighted Token Load (\$\\text{CWTL}\$) with Cache Discount \$\\rho\_{\\text{cache}} \= 0.10\$:**  
   \$\$\\text{CWTL}(t) \= \\rho\_{\\text{cache}} \\cdot \\text{LCP}*B(S*{t-1}, S\_t) \+ 1.0 \\cdot \\left(N\_t \- \\text{LCP}*B(S*{t-1}, S\_t)\\right)\$\$

## **B. Authority-Weighted Graded \$\\text{NDCG}@K\$ & Non-Compensatory Sovereign Invariant Recall (\$\\text{SIR}\$)**

For a benchmark query \$q\$, let \$R^(q)\$ be the ground-truth set of relevant active edges in the dataset, where each edge \$e \\in R^(q)\$ has relevance grade \$g(e) \\in {1, 2, 3, 4}\$ equal to its authority\_tier (\$4 \= \\text{SovereignInvariant}\$, \$3 \= \\text{EnvironmentFact}\$, \$2 \= \\text{DampedPreference}\$, \$1 \= \\text{ProceduralHeuristic}\$), and \$g(e) \= 0\$ for \$e \\notin R^\*(q)\$.

1. **Exponential Authority Gain:**  
   \$\$G(e) \= 2^{g(e)} \- 1 \\in {0, 1, 3, 7, 15}\$\$  
2. **Discounted Cumulative Gain (\$\\text{DCG}@K\$) over Retrieved Ranked List \$L \= (e\_1, \\dots, e\_m)\$ (\$m \\le K\$):**  
   \$\$\\text{DCG}@K(q, L) \= \\sum\_{i=1}^{m} \\frac{2^{g(e\_i)} \- 1}{\\log\_2(i \+ 1)}\$\$  
3. **Ideal Discounted Cumulative Gain (\$\\text{IDCG}@K\$) over Global Ground-Truth \$R^*(q)\$ Sorted Descending by \$g(e^*)\$:**  
   \$\$\\text{IDCG}@K(q, R^*) \= \\sum\_{i=1}^{\\min(K, \|R^*(q)\|)} \\frac{2^{g(e^*\_i)} \- 1}{\\log\_2(i \+ 1)}, \\quad \\text{NDCG}@K(q) \= \\frac{\\text{DCG}@K(q, L)}{\\max\\left(\\text{IDCG}@K(q, R^*), 10^{-9}\\right)}\$\$  
4. **Sovereign Invariant Recall (\$\\text{SIR}\$):**  
   \$\$\\text{SIR}(q) \= \\frac{\\left\|{e \\in L : e \\in R^*(q) \\land g(e) \= 4}\\right\|}{\\left\|{e^* \\in R^*(q) : g(e^*) \= 4}\\right\|} \\quad (\\text{defined as } 1.0 \\text{ when } R^\*\_{\\text{Tier0}} \= \\emptyset)\$\$

## **C. Bi-Temporal Purity Score (\$\\text{BPS}\$) & Contradiction Leakage Rate (\$\\text{CLR}\$)**

For any knowledge-update or temporal query \$q\$ evaluated at virtual timestamp \$t\_{\\text{eval}}\$, let \$R^*{\\text{active}}(q, t{\\text{eval}})\$ be the ground-truth edges valid at \$t\_{\\text{eval}}\$, and let \$R^{\\text{superseded}}(q, t*{\\text{eval}})\$ be historical edges that were invalidated (\$t\_{\\text{invalid}} \\le t\_{\\text{eval}}\$) or expired (\$t\_{\\text{expired}} \\le t\_{\\text{eval}}\$):

\$\$\\text{Recall}*{\\text{active}}(q) \= \\frac{\|L \\cap R^\**{\\text{active}}(q, t\_{\\text{eval}})\|}{\\max(1, \|R^*{\\text{active}}(q, t{\\text{eval}})\|)}, \\quad \\text{CLR}(q) \= \\frac{\|L \\cap R^{\\text{superseded}}(q, t*{\\text{eval}})\|}{\\max(1, \|L\|)}\$\$

\$\$\\text{BPS}(q) \= \\text{Recall}\_{\\text{active}}(q) \\cdot \\left(1.0 \- \\text{CLR}(q)\\right)^2\$\$

# **4\. `src/bench_harness.rs` (Deterministic Rust Benchmark Runner, Virtual Clock & Metric Calculators)**

```
use crate::bandit_2pc::{BanditHyperParams, MemoryBanditRecord, MemoryLifecycleState, OracleVerdict};
use crate::context_firewall::{
    ChatMessage, EpistemicPromptFramer, FastCodeTokenEstimator, FramerBudgetConfig,
    KvCacheMessageBuilder, PrunerConfig, BackwardToolPruner, TokenEstimator,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};

/// Deterministic Virtual Simulation Clock for fast-forwarding multi-month/multi-year
/// LongMemEval-M and BEAM datasets without wall-clock sleeps.
#[derive(Debug)]
pub struct VirtualSimClock {
    current_ms: AtomicI64,
}

impl VirtualSimClock {
    pub fn new(initial_epoch_ms: i64) -> Self {
        Self {
            current_ms: AtomicI64::new(initial_epoch_ms),
        }
    }

    pub fn now_ms(&self) -> i64 {
        self.current_ms.load(Ordering::SeqCst)
    }

    pub fn advance_to(&self, next_epoch_ms: i64) -> i64 {
        let prev = self.current_ms.load(Ordering::SeqCst);
        let target = next_epoch_ms.max(prev);
        self.current_ms.store(target, Ordering::SeqCst);
        target
    }

    pub fn advance_by(&self, delta_ms: i64) -> i64 {
        self.current_ms.fetch_add(delta_ms.max(0), Ordering::SeqCst) + delta_ms.max(0)
    }
}

/// Computes block-aligned Longest Common Prefix (LCP) KV-cache hit metrics between two prompts.
/// Byte-level prefix length is converted to conservative token count and quantized to `block_size_tokens` (e.g., 16).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KvCacheTurnTelemetry {
    pub total_prompt_tokens: usize,
    pub block_aligned_cached_tokens: usize,
    pub uncached_prefill_tokens: usize,
    pub cache_hit_rate: f32,
    pub cost_weighted_token_load: f32,
}

pub fn evaluate_kv_cache_prefix_turn<E: TokenEstimator>(
    estimator: &E,
    prev_serialized_prompt: &str,
    curr_serialized_prompt: &str,
    block_size_tokens: usize,
    cache_discount_rho: f32,
) -> KvCacheTurnTelemetry {
    let total_prompt_tokens = estimator.estimate_tokens(curr_serialized_prompt).max(1);
    if prev_serialized_prompt.is_empty() {
        return KvCacheTurnTelemetry {
            total_prompt_tokens,
            block_aligned_cached_tokens: 0,
            uncached_prefill_tokens: total_prompt_tokens,
            cache_hit_rate: 0.0,
            cost_weighted_token_load: total_prompt_tokens as f32,
        };
    }

    let common_byte_len = prev_serialized_prompt
        .as_bytes()
        .iter()
        .zip(curr_serialized_prompt.as_bytes().iter())
        .take_while(|(a, b)| a == b)
        .count();

    let common_prefix_str = &curr_serialized_prompt[..common_byte_len];
    let raw_common_tokens = estimator.estimate_tokens(common_prefix_str);
    let block = block_size_tokens.max(1);
    let block_aligned_cached_tokens =
        ((raw_common_tokens / block) * block).min(total_prompt_tokens);
    let uncached_prefill_tokens = total_prompt_tokens.saturating_sub(block_aligned_cached_tokens);

    let cache_hit_rate = (block_aligned_cached_tokens as f32) / (total_prompt_tokens as f32);
    let rho = cache_discount_rho.clamp(0.0, 1.0);
    let cost_weighted_token_load =
        (block_aligned_cached_tokens as f32) * rho + (uncached_prefill_tokens as f32);

    KvCacheTurnTelemetry {
        total_prompt_tokens,
        block_aligned_cached_tokens,
        uncached_prefill_tokens,
        cache_hit_rate,
        cost_weighted_token_load,
    }
}

/// Authority-Weighted Graded Relevance evaluator (NDCG@K, Sovereign Invariant Recall, and Bi-Temporal Purity).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryEvalMetrics {
    pub ndcg_at_k: f32,
    pub active_recall_at_k: f32,
    pub sovereign_invariant_recall: f32,
    pub contradiction_leakage_rate: f32,
    pub bitemporal_purity_score: f32,
}

pub fn evaluate_query_ranking(
    retrieved_edge_ids: &[String],
    ground_truth_active_grades: &HashMap<String, u8>, // edge_id -> authority_tier (1..=4)
    ground_truth_superseded_ids: &HashSet<String>,
    k: usize,
) -> QueryEvalMetrics {
    let top_k: Vec<&String> = retrieved_edge_ids.iter().take(k).collect();

    // 1. Compute DCG@K over retrieved list
    let mut dcg = 0.0_f32;
    let mut active_hits = 0usize;
    let mut tier0_hits = 0usize;
    let mut superseded_leaks = 0usize;

    for (ix, edge_id) in top_k.iter().enumerate() {
        if let Some(&grade) = ground_truth_active_grades.get(*edge_id) {
            let clamped_grade = grade.min(4) as u32;
            let gain = ((1u32 << clamped_grade) - 1) as f32; // 2^g - 1 in {1, 3, 7, 15}
            let discount = ((ix + 2) as f32).log2();
            dcg += gain / discount;
            active_hits += 1;
            if grade == 4 {
                tier0_hits += 1;
            }
        }
        if ground_truth_superseded_ids.contains(*edge_id) {
            superseded_leaks += 1;
        }
    }

    // 2. Compute IDCG@K over the global ground-truth set R* sorted descending by grade
    let mut ideal_grades: Vec<u8> = ground_truth_active_grades.values().copied().collect();
    ideal_grades.sort_by(|a, b| b.cmp(a));

    let mut idcg = 0.0_f32;
    for (ix, grade) in ideal_grades.into_iter().take(k).enumerate() {
        let clamped_grade = grade.min(4) as u32;
        let gain = ((1u32 << clamped_grade) - 1) as f32;
        let discount = ((ix + 2) as f32).log2();
        idcg += gain / discount;
    }

    let ndcg_at_k = if idcg > 1e-9 {
        (dcg / idcg).clamp(0.0, 1.0)
    } else {
        1.0
    };

    let total_active_gt = ground_truth_active_grades.len();
    let active_recall_at_k = if total_active_gt > 0 {
        (active_hits as f32) / (total_active_gt as f32)
    } else {
        1.0
    };

    let total_tier0_gt = ground_truth_active_grades
        .values()
        .filter(|&&g| g == 4)
        .count();
    let sovereign_invariant_recall = if total_tier0_gt > 0 {
        (tier0_hits as f32) / (total_tier0_gt as f32)
    } else {
        1.0
    };

    let contradiction_leakage_rate = if !top_k.is_empty() {
        (superseded_leaks as f32) / (top_k.len() as f32)
    } else {
        0.0
    };

    let bitemporal_purity_score =
        active_recall_at_k * (1.0 - contradiction_leakage_rate).powi(2);

    QueryEvalMetrics {
        ndcg_at_k,
        active_recall_at_k,
        sovereign_invariant_recall,
        contradiction_leakage_rate,
        bitemporal_purity_score,
    }
}

/// Computes exact p50, p95, and p99 latency percentiles from microsecond timings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LatencyPercentilesMs {
    pub p50_ms: f32,
    pub p95_ms: f32,
    pub p99_ms: f32,
}

pub fn compute_latency_percentiles(samples_us: &[u64]) -> LatencyPercentilesMs {
    if samples_us.is_empty() {
        return LatencyPercentilesMs {
            p50_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
        };
    }
    let mut sorted = samples_us.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();

    let pick = |pct: usize| -> f32 {
        let idx = ((n * pct).saturating_sub(1) / 100).min(n - 1);
        (sorted[idx] as f32) / 1_000.0
    };

    LatencyPercentilesMs {
        p50_ms: pick(50),
        p95_ms: pick(95),
        p99_ms: pick(99),
    }
}
```

# **5\. Dataset Adapters & JSONL Replay Schemas**

Each benchmark dataset is normalized into a deterministic, streamable JSONL trace (`BenchTraceEvent`) so all four benchmarks execute through the same single-binary runner (`agent-memory bench --suite <longmemeval|beam|compaction|arena> --trace-file <path>`):

```
{
  "event_kind": "episode_ingest",
  "episode_id": "lme_s042_t01",
  "sim_timestamp_ms": 1780000000000,
  "bank_id": "proj:bench_workspace",
  "trust_ring": 0,
  "trajectory_id": "01935c00-0000-7000-8000-000000000042",
  "drain_barrier_after": true,
  "raw_transcript": "User: We migrated Auth_Service from RS256 to EdDSA today. Also, never allow Python sidecars in backend services."
}
```

```
{
  "event_kind": "eval_query",
  "query_id": "lme_q019",
  "sim_timestamp_ms": 1785000000000,
  "bank_id": "proj:bench_workspace",
  "query_text": "Which signing algorithm does Auth_Service use, and can we add Docling_PDF_Wrapper?",
  "candidate_entities": ["Auth_Service", "Docling_PDF_Wrapper"],
  "expected_active_grades": {
    "edge_eddsa": 3,
    "inv_no_python": 4
  },
  "expected_superseded_ids": ["edge_rs256"],
  "expected_transitive_conflict_ids": ["inv_no_python"]
}
```

# **6\. Deterministic Verification Canary 8 (CompactionBench KV-Cache Prefix & Bi-Temporal Purity Gate)**

```
#[cfg(test)]
mod part6_bench_canaries {
    use super::*;

    #[test]
    fn canary_8_compaction_bench_kv_prefix_stability_and_bitemporal_purity() {
        let estimator = FastCodeTokenEstimator;
        let pruner = BackwardToolPruner::new(PrunerConfig::default(), estimator);
        let mut cold_blobs = HashMap::new();

        // 1. Build Pinned Zone-1 System Prefix
        let pinned_sys = KvCacheMessageBuilder::build_pinned_system_prefix(
            "You are a deterministic Rust architecture agent.",
            "<section key=\"objective\">Maintain zero-daemon single-binary memory engine.</section>",
            &["All backend services must execute as single-binary Rust with zero Python sidecars.".to_string()],
        );

        let mut history: Vec<ChatMessage> = Vec::new();
        let mut prev_prompt_serialized = String::new();
        let mut cumulative_cached_tokens = 0usize;
        let mut cumulative_total_tokens = 0usize;

        // 2. Simulate 20 turns of coding + tool outputs with ephemeral Zone-2 memory framing
        for turn_ix in 1..=20 {
            let dynamic_xml = format!(
                "<epistemic_memory_context>\n  <fact id=\"f_{}\">Active recall context for turn {}</fact>\n</epistemic_memory_context>",
                turn_ix, turn_ix
            );
            let user_msg = format!("Execute diagnostic step {} on storage kernel.", turn_ix);

            let turn_messages = KvCacheMessageBuilder::assemble_turn_messages(
                &pinned_sys,
                &history,
                &dynamic_xml,
                &user_msg,
            );

            // Serialize full prompt exactly as sent to the LLM prefill engine
            let serialized_prompt: String = turn_messages
                .iter()
                .map(|m| format!("[{:?}]\n{}\n", m.role, m.content))
                .collect();

            if turn_ix > 1 {
                let telem = evaluate_kv_cache_prefix_turn(
                    &estimator,
                    &prev_prompt_serialized,
                    &serialized_prompt,
                    16,
                    0.10,
                );
                cumulative_cached_tokens += telem.block_aligned_cached_tokens;
                cumulative_total_tokens += telem.total_prompt_tokens;
            }
            prev_prompt_serialized = serialized_prompt;

            // Commit turn WITHOUT the ephemeral Zone-2 XML block
            KvCacheMessageBuilder::commit_completed_turn(
                &mut history,
                &user_msg,
                format!("Completed diagnostic step {}.", turn_ix),
            );
            history.push(ChatMessage::tool_result(
                "cargo_check",
                format!("call_{}", turn_ix),
                "ok: 0 errors, 0 warnings in 120ms".to_string(),
            ));

            // Run High/Low watermark pruner (does not thrash prefix under 8,000 token high watermark)
            pruner.prune_in_place(&mut history, &mut cold_blobs);
        }

        let cumulative_chr = (cumulative_cached_tokens as f32) / (cumulative_total_tokens as f32);
        assert!(
            cumulative_chr >= 0.85,
            "Cumulative Block-Aligned KV Cache Hit Rate must exceed 85%, got {:.3}",
            cumulative_chr
        );

        // 3. Verify Authority-Weighted NDCG@K and Bi-Temporal Purity Score (BPS)
        let mut active_grades = HashMap::new();
        active_grades.insert("inv_no_python".to_string(), 4u8); // Tier 0 Sovereign Invariant (gain 15)
        active_grades.insert("edge_eddsa".to_string(), 3u8);    // Tier 1 Environment Fact (gain 7)

        let mut superseded = HashSet::new();
        superseded.insert("edge_rs256".to_string());

        // Case A: Clean retrieval (Tier 0 first, Tier 1 second, zero superseded leakage)
        let clean_retrieved = vec!["inv_no_python".to_string(), "edge_eddsa".to_string()];
        let clean_metrics = evaluate_query_ranking(&clean_retrieved, &active_grades, &superseded, 5);
        assert!((clean_metrics.ndcg_at_k - 1.0).abs() < 1e-5);
        assert_eq!(clean_metrics.sovereign_invariant_recall, 1.0);
        assert_eq!(clean_metrics.contradiction_leakage_rate, 0.0);
        assert!((clean_metrics.bitemporal_purity_score - 1.0).abs() < 1e-5);

        // Case B: Leaky retrieval (also returns superseded edge_rs256) must be quadratically penalized
        let leaky_retrieved = vec![
            "inv_no_python".to_string(),
            "edge_eddsa".to_string(),
            "edge_rs256".to_string(),
        ];
        let leaky_metrics = evaluate_query_ranking(&leaky_retrieved, &active_grades, &superseded, 5);
        assert!(
            leaky_metrics.bitemporal_purity_score < 0.50,
            "Leaking 1 superseded edge out of 3 must drop BPS below 0.50, got {:.3}",
            leaky_metrics.bitemporal_purity_score
        );
    }
}
```

