# agent-memory (Part 3): Complete Unabridged Rust Source Code & 5 Canary Tests

This document contains the complete, unabridged Rust source code for the Agentic Memory Operating System:

1. `Cargo.toml`  
2. `src/context_firewall.rs` (Epistemic XML Prompt Framer, Backward Tool-Output Pruner, KV-Cache Message Builder)  
3. `src/bandit_2pc.rs` (Two-Phase Commit Staging State Machine & Discounted Beta-Bernoulli Bandit Utility Eviction)  
4. `src/retain_validator.rs` (Deterministic Post-Extraction Rust Guardrails & SQLite Transaction Applier)  
5. `src/storage_kernel_and_canaries.rs` (Embedded SQLite \+ `FTS5` Bootstrap & All 5 Deterministic `cargo test` Canaries)

---

## 1\. `Cargo.toml`

```
[package]
name = "agent-memory"
version = "0.1.0"
edition = "2024"

[dependencies]
rusqlite = { version = "0.32", features = ["bundled"] }
sqlite-vec = "0.1"
r2d2 = "0.8"
r2d2_sqlite = "0.25"
fastembed = "4.2"
clap = { version = "4.5", features = ["derive"] }
serde = { version = "1.0", features = ["derive"] }
serde_json = "1.0"
sha2 = "0.10"
blake3 = "1.5"
uuid = { version = "1.11", features = ["v7", "serde"] }
tokio = { version = "1.41", features = ["full"] }
```

---

## 2\. `src/context_firewall.rs` (Epistemic XML Framer, Tool Pruner & KV-Cache Builder)

```rust
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt::Write;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[repr(u8)]
pub enum AuthorityTier {
    /// Tier 3: Model-era workarounds and cached best practices (evictable on upgrade)
    ProceduralHeuristic = 1,
    /// Tier 2: Soft inferred preferences (decays with counter-evidence)
    DampedPreference = 2,
    /// Tier 1: Bi-temporal environment ground state and temporary Foresight windows
    EnvironmentFact = 3,
    /// Tier 0: Hard architectural or safety laws ("Peanut Allergy" - never overridden)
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
#[serde(rename_all = "snake_case")]
pub enum EpistemicNetwork {
    World,
    Experience,
    Opinion,
    Observation,
}

/// Output from the 3-hop recursive CTE "New Peanut" ontology conflict detector
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransitiveConflictAlert {
    pub violated_invariant_id: Uuid,
    pub candidate_entity: String,
    pub sovereign_rule: String,
    pub transitive_path_trace: String,
}

/// A single ranked memory row returned by the 4-way RRF SQLite recall query
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecalledMemory {
    pub edge_id: Uuid,
    pub network: EpistemicNetwork,
    pub authority_tier: AuthorityTier,
    pub audit_state: UpgradeAuditState,
    pub is_hard_negative: bool,
    pub canonical_claim: String,
    pub is_foresight: bool,
    pub expires_at_ms: Option<i64>,
    pub confidence: f32,
    pub rrf_final_score: f32,
    pub creator_model_gen: u32,
    pub stack_version_tag: Option<String>,
    pub scene_context: Option<String>,
}

pub trait TokenEstimator: Send + Sync {
    fn estimate_tokens(&self, text: &str) -> usize;
}

/// Fast, deterministic estimator that conservatively bounds BPE token counts
/// across English prose, JSON, and Rust/TypeScript code without FFI overhead.
#[derive(Debug, Default, Clone, Copy)]
pub struct FastCodeTokenEstimator;

impl TokenEstimator for FastCodeTokenEstimator {
    fn estimate_tokens(&self, text: &str) -> usize {
        if text.is_empty() {
            return 0;
        }
        let structural_chars = text
            .bytes()
            .filter(|b| matches!(b, b'{' | b'}' | b'<' | b'>' | b'[' | b']' | b':' | b';' | b'\n'))
            .count();

        let base_tokens = (text.len() + 3) / 4;
        base_tokens + (structural_chars / 2) + 1
    }
}

#[derive(Debug, Clone)]
pub struct FramerBudgetConfig {
    pub max_context_tokens: usize,
    pub min_opinion_confidence: f32,
    pub max_scene_summaries: usize,
}

impl Default for FramerBudgetConfig {
    fn default() -> Self {
        Self {
            max_context_tokens: 2_200,
            min_opinion_confidence: 0.35,
            max_scene_summaries: 3,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FramingTelemetry {
    pub total_tokens_used: usize,
    pub conflicts_packed: usize,
    pub tier0_packed: usize,
    pub tier1_packed: usize,
    pub tier2_packed: usize,
    pub tier3_verified_packed: usize,
    pub tier3_suspect_packed: usize,
    pub claims_dropped_by_budget: usize,
}

pub struct EpistemicPromptFramer<E: TokenEstimator = FastCodeTokenEstimator> {
    config: FramerBudgetConfig,
    estimator: E,
}

impl<E: TokenEstimator> EpistemicPromptFramer<E> {
    pub fn new(config: FramerBudgetConfig, estimator: E) -> Self {
        Self { config, estimator }
    }

    pub fn frame_dynamic_context(
        &self,
        conflicts: &[TransitiveConflictAlert],
        memories: &[RecalledMemory],
    ) -> (String, FramingTelemetry) {
        let mut telemetry = FramingTelemetry::default();
        if conflicts.is_empty() && memories.is_empty() {
            return (String::new(), telemetry);
        }

        let wrapper_open = "<epistemic_memory_context>\n";
        let wrapper_close = "</epistemic_memory_context>";
        let wrapper_cost = self.estimator.estimate_tokens(wrapper_open)
            + self.estimator.estimate_tokens(wrapper_close);

        let mut remaining_budget = self.config.max_context_tokens.saturating_sub(wrapper_cost);
        let mut sections = Vec::with_capacity(6);

        // PASS 1: Transitive Sovereign Conflict Interrupts ("New Peanut" Alerts)
        if !conflicts.is_empty() {
            let mut section_body = String::new();
            for alert in conflicts {
                let line = format!(
                    "  <conflict candidate=\"{}\" invariant_id=\"{}\" path=\"{}\">{}</conflict>\n",
                    escape_xml(&alert.candidate_entity),
                    alert.violated_invariant_id,
                    escape_xml(&alert.transitive_path_trace),
                    escape_xml(&alert.sovereign_rule),
                );
                if Self::try_pack_line(
                    &self.estimator,
                    &line,
                    &mut section_body,
                    &mut remaining_budget,
                ) {
                    telemetry.conflicts_packed += 1;
                } else {
                    telemetry.claims_dropped_by_budget += 1;
                }
            }
            if !section_body.is_empty() {
                sections.push(format!(
                    " <transitive_conflict_alerts precedence=\"HARD_BLOCK\" instruction=\"Candidate dependency transitively violates a Tier 0 Sovereign Invariant. You MUST reject or replace the conflicting entity.\">\n{}</transitive_conflict_alerts>\n",
                    section_body
                ));
            }
        }

        let mut tier0 = Vec::new();
        let mut tier1 = Vec::new();
        let mut tier2 = Vec::new();
        let mut tier3_verified = Vec::new();
        let mut tier3_suspect = Vec::new();

        for mem in memories {
            if mem.audit_state == UpgradeAuditState::DeprecatedByUpgrade {
                continue;
            }
            match mem.authority_tier {
                AuthorityTier::SovereignInvariant => tier0.push(mem),
                AuthorityTier::EnvironmentFact => tier1.push(mem),
                AuthorityTier::DampedPreference => {
                    if mem.confidence >= self.config.min_opinion_confidence {
                        tier2.push(mem);
                    }
                }
                AuthorityTier::ProceduralHeuristic => match mem.audit_state {
                    UpgradeAuditState::ActiveVerified => tier3_verified.push(mem),
                    UpgradeAuditState::SuspectStaleEpoch => tier3_suspect.push(mem),
                    UpgradeAuditState::DeprecatedByUpgrade => {}
                },
            }
        }

        for bucket in [
            &mut tier0,
            &mut tier1,
            &mut tier2,
            &mut tier3_verified,
            &mut tier3_suspect,
        ] {
            bucket.sort_by(|a, b| {
                b.rrf_final_score
                    .partial_cmp(&a.rrf_final_score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }

        // PASS 2: Tier 0 Sovereign Invariants
        if !tier0.is_empty() {
            let mut body = String::new();
            for m in tier0 {
                let kind = if m.is_hard_negative { "FORBID" } else { "MANDATE" };
                let line = format!(
                    "  <invariant id=\"{}\" mode=\"{}\">{}</invariant>\n",
                    m.edge_id,
                    kind,
                    escape_xml(&m.canonical_claim)
                );
                if Self::try_pack_line(&self.estimator, &line, &mut body, &mut remaining_budget) {
                    telemetry.tier0_packed += 1;
                } else {
                    telemetry.claims_dropped_by_budget += 1;
                }
            }
            if !body.is_empty() {
                sections.push(format!(
                    " <sovereign_invariants precedence=\"ABSOLUTE_OVERRIDE\" instruction=\"Immutable local laws. Unconditionally override your general pre-training weights.\">\n{}</sovereign_invariants>\n",
                    body
                ));
            }
        }

        // PASS 3: Tier 1 Verified Environment State & Active Foresight
        if !tier1.is_empty() {
            let mut body = String::new();
            for m in tier1 {
                let line = if m.is_foresight {
                    let exp = m
                        .expires_at_ms
                        .map_or_else(|| "unspecified".to_string(), |ms| ms.to_string());
                    format!(
                        "  <foresight id=\"{}\" expires_at_ms=\"{}\">{}</foresight>\n",
                        m.edge_id,
                        exp,
                        escape_xml(&m.canonical_claim)
                    )
                } else {
                    format!(
                        "  <fact id=\"{}\" network=\"{:?}\">{}</fact>\n",
                        m.edge_id,
                        m.network,
                        escape_xml(&m.canonical_claim)
                    )
                };
                if Self::try_pack_line(&self.estimator, &line, &mut body, &mut remaining_budget) {
                    telemetry.tier1_packed += 1;
                } else {
                    telemetry.claims_dropped_by_budget += 1;
                }
            }
            if !body.is_empty() {
                sections.push(format!(
                    " <verified_environment_state precedence=\"GROUND_TRUTH\">\n{}</verified_environment_state>\n",
                    body
                ));
            }
        }

        // PASS 4: Tier 2 Damped Preferences & Evolving Opinions
        if !tier2.is_empty() {
            let mut body = String::new();
            for m in tier2 {
                let line = format!(
                    "  <preference id=\"{}\" confidence=\"{:.2}\">{}</preference>\n",
                    m.edge_id,
                    m.confidence,
                    escape_xml(&m.canonical_claim)
                );
                if Self::try_pack_line(&self.estimator, &line, &mut body, &mut remaining_budget) {
                    telemetry.tier2_packed += 1;
                } else {
                    telemetry.claims_dropped_by_budget += 1;
                }
            }
            if !body.is_empty() {
                sections.push(format!(
                    " <damped_preferences precedence=\"WEIGHTED_PRIOR\">\n{}</damped_preferences>\n",
                    body
                ));
            }
        }

        // PASS 5: Tier 3 Procedural Heuristics (Verified vs. Suspect Epoch)
        if !tier3_verified.is_empty() {
            let mut body = String::new();
            for m in tier3_verified {
                let stack = m.stack_version_tag.as_deref().unwrap_or("general");
                let line = format!(
                    "  <heuristic id=\"{}\" stack=\"{}\">{}</heuristic>\n",
                    m.edge_id,
                    escape_xml(stack),
                    escape_xml(&m.canonical_claim)
                );
                if Self::try_pack_line(&self.estimator, &line, &mut body, &mut remaining_budget) {
                    telemetry.tier3_verified_packed += 1;
                } else {
                    telemetry.claims_dropped_by_budget += 1;
                }
            }
            if !body.is_empty() {
                sections.push(format!(
                    " <procedural_heuristics precedence=\"ADVISORY\">\n{}</procedural_heuristics>\n",
                    body
                ));
            }
        }

        if !tier3_suspect.is_empty() {
            let mut body = String::new();
            for m in tier3_suspect {
                let stack = m.stack_version_tag.as_deref().unwrap_or("legacy");
                let line = format!(
                    "  <suspect_heuristic id=\"{}\" recorded_by_gen=\"{}\" stack=\"{}\">{}</suspect_heuristic>\n",
                    m.edge_id,
                    m.creator_model_gen,
                    escape_xml(stack),
                    escape_xml(&m.canonical_claim)
                );
                if Self::try_pack_line(&self.estimator, &line, &mut body, &mut remaining_budget) {
                    telemetry.tier3_suspect_packed += 1;
                } else {
                    telemetry.claims_dropped_by_budget += 1;
                }
            }
            if !body.is_empty() {
                sections.push(format!(
                    " <suspect_legacy_heuristics precedence=\"CRITICAL_EVALUATION_REQUIRED\" instruction=\"Recorded by an older model epoch. If your native training provides a cleaner modern idiom for the current stack, ignore the heuristic and invoke deprecate_stale_heuristic(id).\">\n{}</suspect_legacy_heuristics>\n",
                    body
                ));
            }
        }

        if sections.is_empty() {
            return (String::new(), telemetry);
        }

        let mut output = String::with_capacity(2048);
        output.push_str(wrapper_open);
        for sec in sections {
            output.push_str(&sec);
        }
        output.push_str(wrapper_close);

        telemetry.total_tokens_used = self.estimator.estimate_tokens(&output);
        (output, telemetry)
    }

    fn try_pack_line(
        estimator: &E,
        line: &str,
        target_buffer: &mut String,
        remaining_budget: &mut usize,
    ) -> bool {
        let line_tokens = estimator.estimate_tokens(line) + 12;
        if line_tokens <= *remaining_budget {
            target_buffer.push_str(line);
            *remaining_budget -= line_tokens;
            true
        } else {
            false
        }
    }
}

pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
    pub tool_name: Option<String>,
    pub tool_call_id: Option<String>,
    pub is_pruned: bool,
}

impl ChatMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
            tool_name: None,
            tool_call_id: None,
            is_pruned: false,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
            tool_name: None,
            tool_call_id: None,
            is_pruned: false,
        }
    }

    pub fn tool_result(
        tool_name: impl Into<String>,
        tool_call_id: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: Role::Tool,
            content: content.into(),
            tool_name: Some(tool_name.into()),
            tool_call_id: Some(tool_call_id.into()),
            is_pruned: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PrunerConfig {
    pub protect_recent_tool_outputs: usize,
    pub high_watermark_tool_tokens: usize,
    pub low_watermark_tool_tokens: usize,
    pub min_prune_bytes: usize,
}

impl Default for PrunerConfig {
    fn default() -> Self {
        Self {
            protect_recent_tool_outputs: 2,
            high_watermark_tool_tokens: 8_000,
            low_watermark_tool_tokens: 3_000,
            min_prune_bytes: 400,
        }
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PruneReport {
    pub messages_pruned: usize,
    pub bytes_freed: usize,
    pub offloaded_hashes: Vec<String>,
}

pub struct BackwardToolPruner<E: TokenEstimator = FastCodeTokenEstimator> {
    config: PrunerConfig,
    estimator: E,
}

impl<E: TokenEstimator> BackwardToolPruner<E> {
    pub fn new(config: PrunerConfig, estimator: E) -> Self {
        Self { config, estimator }
    }

    pub fn prune_in_place(
        &self,
        history: &mut [ChatMessage],
        cold_blob_store: &mut HashMap<String, String>,
    ) -> PruneReport {
        let mut report = PruneReport::default();

        // High/Low Watermark Hysteresis: only mutate Zone 1 history when live tool tokens
        // exceed high_watermark_tool_tokens, preserving the KV prefix cache across normal turns.
        let total_live_tool_tokens: usize = history
            .iter()
            .filter(|m| m.role == Role::Tool && !m.is_pruned && m.content.len() >= self.config.min_prune_bytes)
            .map(|m| self.estimator.estimate_tokens(&m.content))
            .sum();

        if total_live_tool_tokens <= self.config.high_watermark_tool_tokens {
            return report;
        }

        let mut seen_heavy_live_tools = 0usize;
        let mut kept_heavy_tool_tokens = 0usize;

        for msg in history.iter_mut().rev() {
            if msg.role != Role::Tool || msg.is_pruned {
                continue;
            }

            let raw_bytes = msg.content.len();
            if raw_bytes < self.config.min_prune_bytes {
                continue;
            }

            let msg_tokens = self.estimator.estimate_tokens(&msg.content);
            let within_count_window = seen_heavy_live_tools < self.config.protect_recent_tool_outputs;
            let within_low_watermark =
                (kept_heavy_tool_tokens + msg_tokens) <= self.config.low_watermark_tool_tokens;

            if within_count_window || within_low_watermark {
                seen_heavy_live_tools += 1;
                kept_heavy_tool_tokens += msg_tokens;
                continue;
            }

            let hash_hex = compute_sha256_hex(&msg.content);
            let line_count = msg.content.lines().count().max(1);
            let preview_first_line: String = msg
                .content
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .map(|c| match c {
                    '"' | '\'' | '[' | ']' | '\r' | '\t' => ' ',
                    _ => c,
                })
                .take(72)
                .collect();

            let tool_label = msg.tool_name.as_deref().unwrap_or("unknown_tool");
            let call_id = msg.tool_call_id.as_deref().unwrap_or("none");

            let replacement_pointer = format!(
                "[Cleared tool_result | tool=\"{}\" | call_id=\"{}\" | bytes={} | lines={} | sha256={} | preview=\"{}\"]",
                tool_label, call_id, raw_bytes, line_count, hash_hex, preview_first_line.trim()
            );

            let pointer_len = replacement_pointer.len();
            let old_raw = std::mem::replace(&mut msg.content, replacement_pointer);
            cold_blob_store.entry(hash_hex.clone()).or_insert(old_raw);

            msg.is_pruned = true;
            report.messages_pruned += 1;
            report.bytes_freed += raw_bytes.saturating_sub(pointer_len);
            report.offloaded_hashes.push(hash_hex);
        }

        report
    }
}

fn compute_sha256_hex(input: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut hex_out = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(&mut hex_out, "{byte:02x}");
    }
    hex_out
}

pub struct KvCacheMessageBuilder;

impl KvCacheMessageBuilder {
    pub fn build_pinned_system_prefix(
        static_agent_instructions: &str,
        core_working_memory: &str,
        global_sovereign_invariants: &[String],
    ) -> ChatMessage {
        let mut sys = String::with_capacity(
            static_agent_instructions.len() + core_working_memory.len() + 1024,
        );

        sys.push_str(static_agent_instructions.trim());
        sys.push_str("\n\n<core_working_memory>\n");
        sys.push_str(core_working_memory.trim());
        sys.push_str("\n</core_working_memory>");

        if !global_sovereign_invariants.is_empty() {
            sys.push_str("\n\n<global_sovereign_invariants precedence=\"ABSOLUTE_OVERRIDE\">\n");
            for rule in global_sovereign_invariants {
                sys.push_str("  <rule>");
                sys.push_str(&escape_xml(rule));
                sys.push_str("</rule>\n");
            }
            sys.push_str("</global_sovereign_invariants>");
        }

        ChatMessage {
            role: Role::System,
            content: sys,
            tool_name: None,
            tool_call_id: None,
            is_pruned: false,
        }
    }

    pub fn assemble_turn_messages(
        pinned_system_message: &ChatMessage,
        pruned_history: &[ChatMessage],
        dynamic_epistemic_xml: &str,
        latest_user_prompt: &str,
    ) -> Vec<ChatMessage> {
        let mut payload = Vec::with_capacity(pruned_history.len() + 2);
        payload.push(pinned_system_message.clone());
        payload.extend_from_slice(pruned_history);

        let tail_content = if dynamic_epistemic_xml.is_empty() {
            latest_user_prompt.to_string()
        } else {
            format!("{dynamic_epistemic_xml}\n\n{latest_user_prompt}")
        };

        payload.push(ChatMessage::user(tail_content));
        payload
    }

    /// Commits the completed turn to Zone-1 history WITHOUT the ephemeral dynamic_epistemic_xml block.
    pub fn commit_completed_turn(
        pruned_history: &mut Vec<ChatMessage>,
        raw_user_prompt: impl Into<String>,
        assistant_response: impl Into<String>,
    ) {
        pruned_history.push(ChatMessage::user(raw_user_prompt));
        pruned_history.push(ChatMessage::assistant(assistant_response));
    }
}
```

---

## 3\. `src/bandit_2pc.rs` (2PC Staging & Discounted Beta-Bernoulli Bandit)

```rust
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum MemoryLifecycleState {
    StagedProposed = 1,
    CommittedActive = 2,
    ProbationDecayed = 3,
    EvictedTombstoned = 4,
    AbortedRolledBack = 5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OracleVerdict {
    VerifiedSuccess,
    VerifiedFailure,
    StagingTimeout,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct BanditHyperParams {
    pub laplace_base_prior: f32,
    pub alpha_prior: f32,
    pub beta_prior: f32,
    pub decay_gamma: f32,
    pub loss_penalty_kappa: f32,
    pub explore_c: f32,
    pub z_survival_bound: f32,
    pub min_trials_n: f32,
    pub theta_probation: f32,
    pub theta_evict_ucb: f32,
}
impl Default for BanditHyperParams {
    fn default() -> Self {
        Self {
            laplace_base_prior: 1.0,
            alpha_prior: 2.0,
            beta_prior: 1.0,
            decay_gamma: 0.97,
            loss_penalty_kappa: 1.50,
            explore_c: 0.80,
            z_survival_bound: 0.8416,
            min_trials_n: 4.0,
            theta_probation: 0.45,
            theta_evict_ucb: 0.40,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryBanditRecord {
    pub edge_id: Uuid,
    pub authority_tier: u8,
    pub lifecycle_state: MemoryLifecycleState,
    pub staged_trajectory_id: Option<Uuid>,
    pub alpha_wins: f32,
    pub beta_losses: f32,
    pub total_retrievals: u32,
    pub consecutive_wins_in_probation: u8,
}

impl MemoryBanditRecord {
    pub fn new_staged(edge_id: Uuid, authority_tier: u8, trajectory_id: Uuid) -> Self {
        let params = BanditHyperParams::default();
        let initial_state = if authority_tier >= 3 {
            MemoryLifecycleState::CommittedActive
        } else {
            MemoryLifecycleState::StagedProposed
        };

        Self {
            edge_id,
            authority_tier,
            lifecycle_state: initial_state,
            staged_trajectory_id: Some(trajectory_id),
            alpha_wins: params.alpha_prior,
            beta_losses: params.beta_prior,
            total_retrievals: 0,
            consecutive_wins_in_probation: 0,
        }
    }

    pub fn posterior_mean(&self) -> f32 {
        let sum = (self.alpha_wins + self.beta_losses).max(1e-6);
        self.alpha_wins / sum
    }

    pub fn posterior_std(&self) -> f32 {
        let sum = (self.alpha_wins + self.beta_losses).max(1e-6);
        let var = (self.alpha_wins * self.beta_losses) / (sum * sum * (sum + 1.0));
        var.max(0.0).sqrt()
    }

    pub fn effective_trials(&self, params: &BanditHyperParams) -> f32 {
        let initial_sum = params.alpha_prior + params.beta_prior;
        ((self.alpha_wins + self.beta_losses) - initial_sum).max(0.0)
    }

    pub fn ucb_survival_bound(&self, params: &BanditHyperParams) -> f32 {
        (self.posterior_mean() + params.z_survival_bound * self.posterior_std()).clamp(0.0, 1.0)
    }

    pub fn compute_rrf_utility_multiplier(
        &self,
        scene_total_trials: u32,
        params: &BanditHyperParams,
    ) -> f32 {
        match self.lifecycle_state {
            MemoryLifecycleState::EvictedTombstoned | MemoryLifecycleState::AbortedRolledBack => {
                return 0.0;
            }
            MemoryLifecycleState::StagedProposed => {
                return 0.85;
            }
            _ => {}
        }

        if self.authority_tier == 4 {
            return 2.0;
        }

        let mu = self.posterior_mean();
        let sigma = self.posterior_std();
        let exploration_bonus =
            params.explore_c * sigma * ((1.0 + scene_total_trials as f32).ln().sqrt());

        let ucb_utility = (mu + exploration_bonus).clamp(0.10, 1.35);

        let state_factor = if self.lifecycle_state == MemoryLifecycleState::ProbationDecayed {
            0.50
        } else {
            1.00
        };

        ucb_utility * state_factor
    }

    pub fn resolve_2pc_staging(&mut self, verdict: OracleVerdict) -> MemoryLifecycleState {
        if self.lifecycle_state != MemoryLifecycleState::StagedProposed {
            return self.lifecycle_state;
        }

        self.lifecycle_state = match verdict {
            OracleVerdict::VerifiedSuccess => MemoryLifecycleState::CommittedActive,
            OracleVerdict::VerifiedFailure | OracleVerdict::StagingTimeout => {
                MemoryLifecycleState::AbortedRolledBack
            }
        };
        self.lifecycle_state
    }

    pub fn record_attributed_outcome(
        &mut self,
        is_win: bool,
        attribution_weight: f32,
        params: &BanditHyperParams,
    ) -> MemoryLifecycleState {
        if self.authority_tier == 4 || attribution_weight <= 0.01 {
            return self.lifecycle_state;
        }

        let a_clamped = attribution_weight.clamp(0.0, 1.0);
        self.total_retrievals = self.total_retrievals.saturating_add(1);

        let base = params.laplace_base_prior;
        let excess_alpha = (self.alpha_wins - base).max(0.0);
        let excess_beta = (self.beta_losses - base).max(0.0);

        self.alpha_wins = base + params.decay_gamma * excess_alpha;
        self.beta_losses = base + params.decay_gamma * excess_beta;

        if is_win {
            self.alpha_wins += a_clamped;
            if self.lifecycle_state == MemoryLifecycleState::ProbationDecayed {
                self.consecutive_wins_in_probation =
                    self.consecutive_wins_in_probation.saturating_add(1);
            }
        } else {
            self.beta_losses += a_clamped * params.loss_penalty_kappa;
            self.consecutive_wins_in_probation = 0;
        }

        let n_eff = self.effective_trials(params);
        let mu = self.posterior_mean();
        let ucb_survive = self.ucb_survival_bound(params);

        if self.authority_tier <= 2 && n_eff >= params.min_trials_n && ucb_survive < params.theta_evict_ucb
        {
            self.lifecycle_state = MemoryLifecycleState::EvictedTombstoned;
            return self.lifecycle_state;
        }
        match self.lifecycle_state {
            MemoryLifecycleState::CommittedActive => {
                if n_eff >= 2.0 && mu < params.theta_probation {
                    self.lifecycle_state = MemoryLifecycleState::ProbationDecayed;
                    self.consecutive_wins_in_probation = 0;
                }
            }
            MemoryLifecycleState::ProbationDecayed => {
                if self.consecutive_wins_in_probation >= 2 && mu >= params.theta_probation {
                    self.lifecycle_state = MemoryLifecycleState::CommittedActive;
                    self.consecutive_wins_in_probation = 0;
                }
            }
            _ => {}
        }

        self.lifecycle_state
    }
}
```

---

## 4\. `src/storage_kernel_and_canaries.rs` (SQLite Kernel & The 5 Canary Tests)

```rust
use rusqlite::{params, Connection, Result as SqlResult};
use uuid::Uuid;

pub fn bootstrap_memory_schema(conn: &Connection) -> SqlResult<()> {
    conn.execute_batch(
        "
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
        ",
    )
}

/// Sanitizes arbitrary user text or code snippets into a safe FTS5 disjunctive token query
pub fn sanitize_fts5_query(raw_prompt: &str) -> String {
    let tokens: Vec<String> = raw_prompt
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|tok| tok.len() >= 2)
        .take(24)
        .map(|tok| format!("\"{}\"", tok.to_lowercase()))
        .collect();
    tokens.join(" OR ")
}

/// Executes the cross-scope 3-hop recursive CTE ("The New Peanut Detector") for a candidate node
pub fn check_transitive_sovereign_conflicts(
    conn: &Connection,
    bank_id: &str,
    candidate_node_id: &str,
) -> SqlResult<Vec<(String, String, String)>> {
    let mut stmt = conn.prepare(
        "
        WITH RECURSIVE ontology_closure(current_node_id, current_node_name, path_trace, depth) AS (
            SELECT
                n.id,
                lower(n.name),
                n.name,
                0
            FROM nodes n
            WHERE n.id = ?1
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

            WHERE e.bank_id IN (?2, 'global_org')
              AND e.expired_at_ms IS NULL
              AND e.lifecycle_state IN (2, 3)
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
        WHERE inv.bank_id IN (?2, 'global_org')
          AND inv.expired_at_ms IS NULL
          AND inv.authority_tier = 4
          AND inv.is_hard_negative = 1;
        ",
    )?;

    let rows = stmt
        .query_map(params![candidate_node_id, bank_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<SqlResult<Vec<_>>>()?;

    Ok(rows)
}

#[cfg(test)]
mod canaries {
    use super::*;

    fn insert_node(conn: &Connection, id: &str, bank: &str, name: &str, kind: &str) {
        conn.execute(
            "INSERT INTO nodes (id, bank_id, name, entity_kind, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, 100, 100)",
            params![id, bank, name, kind],
        )
        .unwrap();
    }

    #[test]
    fn canary_1_transitive_new_peanut_conflict_detection() {
        let conn = Connection::open_in_memory().unwrap();
        bootstrap_memory_schema(&conn).unwrap();

        let bank = "proj:agent_os";
        insert_node(&conn, "n_backend", bank, "Backend_Platform", "Service");
        insert_node(&conn, "n_python", bank, "Python_Runtime", "Runtime");
        insert_node(&conn, "n_docling", bank, "Docling_PDF_Wrapper", "Library");

        // Insert Tier 0 (authority_tier = 4, is_hard_negative = 1) Sovereign Invariant forbidding Python_Runtime
        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, is_hard_negative, trust_ring,
                subject_id, predicate, object_id, canonical_claim,
                valid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'inv_no_python', ?1, 1, 4, 1, 0,
                'n_backend', 'FORBIDS_RUNTIME', 'n_python',
                'All backend services must execute as single-binary Rust with zero Python sidecars.',
                100, 100, 100
            )",
            params![bank],
        )
        .unwrap();

        // Insert ontological link: Docling_PDF_Wrapper -> [REQUIRES_RUNTIME] -> Python_Runtime
        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, is_hard_negative, trust_ring,
                subject_id, predicate, object_id, canonical_claim,
                valid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'ont_docling_py', ?1, 1, 3, 0, 1,
                'n_docling', 'REQUIRES_RUNTIME', 'n_python',
                'Docling_PDF_Wrapper requires Python_Runtime.',
                100, 100, 100
            )",
            params![bank],
        )
        .unwrap();

        let conflicts =
            check_transitive_sovereign_conflicts(&conn, bank, "n_docling").unwrap();

        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].0, "inv_no_python");
        assert_eq!(
            conflicts[0].2,
            "Docling_PDF_Wrapper -> [REQUIRES_RUNTIME] -> Python_Runtime"
        );
    }

    #[test]
    fn canary_2_foresight_auto_expiry_without_write_mutation() {
        let conn = Connection::open_in_memory().unwrap();
        bootstrap_memory_schema(&conn).unwrap();

        let bank = "proj:agent_os";
        insert_node(&conn, "n_db", bank, "Prod_Database", "Database");
        insert_node(&conn, "n_freeze", bank, "Schema_Freeze", "Concept");

        // Insert Foresight rule valid from t=100 until t=1000
        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, is_foresight,
                subject_id, predicate, object_id, canonical_claim,
                valid_at_ms, invalid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'edge_freeze', ?1, 1, 3, 1,
                'n_db', 'FROZEN_UNTIL', 'n_freeze',
                'Production schema migrations are frozen until Friday 18:00 UTC.',
                100, 1000, 100, 100
            )",
            params![bank],
        )
        .unwrap();

        let count_active_at = |now_ms: i64| -> i64 {
            conn.query_row(
                "SELECT COUNT(*) FROM memory_edges
                 WHERE bank_id = ?1
                   AND expired_at_ms IS NULL
                   AND valid_at_ms <= ?2
                   AND (invalid_at_ms IS NULL OR invalid_at_ms > ?2)",
                params![bank, now_ms],
                |r| r.get(0),
            )
            .unwrap()
        };

        assert_eq!(count_active_at(999), 1, "Foresight must be active at t=999");
        assert_eq!(
            count_active_at(1001),
            0,
            "Foresight must automatically vanish at t=1001 without a write query"
        );
    }

    #[test]
    fn canary_3_bitemporal_contradiction_and_point_in_time_history_audit() {
        let conn = Connection::open_in_memory().unwrap();
        bootstrap_memory_schema(&conn).unwrap();

        let bank = "proj:agent_os";
        insert_node(&conn, "n_auth", bank, "Auth_Service", "Service");
        insert_node(&conn, "n_rs256", bank, "RS256", "Protocol");
        insert_node(&conn, "n_eddsa", bank, "EdDSA", "Protocol");

        // t=100: Auth_Service uses RS256
        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier,
                subject_id, predicate, object_id, canonical_claim,
                valid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'edge_rs256', ?1, 1, 3,
                'n_auth', 'USES_ALGORITHM', 'n_rs256',
                'Auth_Service signs tokens with RS256.',
                100, 100, 100
            )",
            params![bank],
        )
        .unwrap();

        // t=200: Migrate to EdDSA and invalidate RS256
        conn.execute(
            "UPDATE memory_edges SET invalid_at_ms = 200, expired_at_ms = 200 WHERE id = 'edge_rs256'",
            [],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier,

                subject_id, predicate, object_id, canonical_claim,

                valid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'edge_eddsa', ?1, 1, 3,
                'n_auth', 'USES_ALGORITHM', 'n_eddsa',
                'Auth_Service signs tokens with EdDSA.',
                200, 200, 200
            )",
            params![bank],
        )
        .unwrap();

        // 1. Current active recall must only see EdDSA (and FTS5 trigger must have stripped RS256)
        let fts_rs256_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM fts_memory_edges WHERE fts_memory_edges MATCH 'RS256'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(fts_rs256_hits, 0, "Invalidated edge must be stripped from FTS5");

        // 2. Historical point-in-time query at t=150 must recover RS256
        let historical_claim: String = conn
            .query_row(
                "SELECT canonical_claim FROM memory_edges
                 WHERE bank_id = ?1
                   AND subject_id = 'n_auth'
                   AND valid_at_ms <= 150
                   AND (invalid_at_ms IS NULL OR invalid_at_ms > 150)",
                params![bank],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(historical_claim, "Auth_Service signs tokens with RS256.");
    }

    #[test]
    fn canary_4_model_upgrade_quarantines_heuristics_but_preserves_sovereign_invariants() {
        let conn = Connection::open_in_memory().unwrap();
        bootstrap_memory_schema(&conn).unwrap();

        let bank = "proj:agent_os";
        insert_node(&conn, "n_ui", bank, "Frontend_App", "Service");
        insert_node(&conn, "n_store", bank, "Writable_Store", "Concept");
        insert_node(&conn, "n_rust", bank, "Single_Binary_Rust", "Concept");

        // Insert Tier 0 Sovereign Invariant created during Model Gen 40
        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, audit_state, creator_model_gen,
                subject_id, predicate, object_id, canonical_claim,
                valid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'edge_sovereign', ?1, 1, 4, 1, 40,
                'n_ui', 'MANDATES', 'n_rust',
                'Backend services must be single-binary Rust.',
                100, 100, 100
            )",
            params![bank],
        )
        .unwrap();

        // Insert Tier 3 Procedural Heuristic (authority_tier = 1) created during Model Gen 40
        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, audit_state, creator_model_gen,
                subject_id, predicate, object_id, canonical_claim,
                valid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'edge_heuristic', ?1, 2, 1, 1, 40,
                'n_ui', 'USES_PATTERN', 'n_store',
                'Use legacy Svelte 4 writable stores for form state.',
                100, 100, 100
            )",
            params![bank],
        )
        .unwrap();

        // Trigger Model Upgrade to Gen 50
        conn.execute(
            "UPDATE memory_edges
             SET audit_state = 2,
                 lifecycle_state = 3
             WHERE bank_id = ?1
               AND expired_at_ms IS NULL
               AND authority_tier = 1
               AND creator_model_gen < 50",
            params![bank],
        )
        .unwrap();

        let (sov_audit, sov_life): (i64, i64) = conn
            .query_row(
                "SELECT audit_state, lifecycle_state FROM memory_edges WHERE id = 'edge_sovereign'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((sov_audit, sov_life), (1, 2), "Tier 0 Sovereign Invariant must remain ActiveVerified");

        let (heu_audit, heu_life): (i64, i64) = conn
            .query_row(
                "SELECT audit_state, lifecycle_state FROM memory_edges WHERE id = 'edge_heuristic'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((heu_audit, heu_life), (2, 3), "Tier 3 Heuristic must flip to SuspectStaleEpoch & Probation");
    }
    #[test]
    fn canary_5_bandit_three_loss_eviction_and_no_subject_false_positive() {
        let conn = Connection::open_in_memory().unwrap();
        bootstrap_memory_schema(&conn).unwrap();
        let bank = "proj:agent_os";

        insert_node(&conn, "n_gateway", bank, "Api_Gateway", "Service");
        insert_node(&conn, "n_backend", bank, "Backend_Platform", "Service");
        insert_node(&conn, "n_python", bank, "Python_Runtime", "Runtime");

        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, is_hard_negative, trust_ring,
                subject_id, predicate, object_id, canonical_claim,
                valid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'inv_no_python', ?1, 1, 4, 1, 0,
                'n_backend', 'FORBIDS_RUNTIME', 'n_python',
                'Backend_Platform forbids Python_Runtime.',
                100, 100, 100
            )",
            params![bank],
        )
        .unwrap();

        conn.execute(
            "INSERT INTO memory_edges (
                id, bank_id, network, authority_tier, is_hard_negative, trust_ring,
                subject_id, predicate, object_id, canonical_claim,
                valid_at_ms, created_at_ms, last_evaluated_ms
            ) VALUES (
                'ont_gateway_backend', ?1, 1, 3, 0, 1,
                'n_gateway', 'DEPENDS_ON', 'n_backend',
                'Api_Gateway depends on Backend_Platform.',
                100, 100, 100
            )",
            params![bank],
        )
        .unwrap();

        let conflicts = check_transitive_sovereign_conflicts(&conn, bank, "n_gateway").unwrap();
        assert_eq!(conflicts.len(), 0, "Edges pointing TO the subject service must not trigger false positives");

        let params = crate::bandit_2pc::BanditHyperParams::default();
        let mut rec = crate::bandit_2pc::MemoryBanditRecord::new_staged(Uuid::now_v7(), 1, Uuid::now_v7());
        rec.resolve_2pc_staging(crate::bandit_2pc::OracleVerdict::VerifiedSuccess);

        rec.record_attributed_outcome(false, 1.0, &params);
        assert_eq!(rec.lifecycle_state, crate::bandit_2pc::MemoryLifecycleState::CommittedActive);

        rec.record_attributed_outcome(false, 1.0, &params);
        assert_eq!(rec.lifecycle_state, crate::bandit_2pc::MemoryLifecycleState::ProbationDecayed);

        rec.record_attributed_outcome(false, 1.0, &params);
        assert_eq!(rec.lifecycle_state, crate::bandit_2pc::MemoryLifecycleState::EvictedTombstoned);
    }
}
```

