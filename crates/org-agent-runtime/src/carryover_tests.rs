use super::*;
use crate::transcript::{base_entry, TranscriptDiscoveryLayout, TranscriptEntry};

struct Summarized;

impl TranscriptParser for Summarized {
    fn format_id(&self) -> &'static str {
        "test"
    }
    fn discovery_layout(&self) -> TranscriptDiscoveryLayout {
        TranscriptDiscoveryLayout::RecursiveJsonl {
            search_roots: &[],
            skip_parent_dir: None,
            subagents_subdir: None,
            subagent_stem_prefix: None,
        }
    }
    fn parse(&self, _: &str) -> ParsedTranscript {
        unreachable!()
    }
    fn is_compaction_summary(&self, entry: &TranscriptEntry) -> bool {
        entry.text.as_deref() == Some("SUMMARY")
    }
}

#[test]
fn a_large_document_splits_in_order_at_turn_boundaries_with_the_summary_first() {
    let turn = |i: u32| {
        let kind = if i.is_multiple_of(2) {
            TranscriptEntryKind::UserMessage
        } else {
            TranscriptEntryKind::AssistantMessage
        };
        let text = format!(
            "turn-{i:03} {}",
            "x".repeat(if i == 5 { 300 * 1024 } else { 30 * 1024 })
        );
        base_entry(i.to_string(), i, kind, None, None, Some(text))
    };
    let mut entries = vec![base_entry(
        "s".into(),
        0,
        TranscriptEntryKind::UserMessage,
        None,
        None,
        Some("SUMMARY".into()),
    )];
    entries.extend((0..12).map(turn));
    let parsed = ParsedTranscript {
        format_id: "test".into(),
        entries,
        files: Vec::new(),
        usage: Default::default(),
    };
    let doc = render_carryover(&parsed, &Summarized, 4 * 1024 * 1024, &|t| t.to_owned()).text;
    assert!(doc.len() > 600 * 1024, "{}", doc.len());

    let max = 128 * 1024;
    let parts = split_document(&doc, max);
    assert_eq!(parts.concat(), doc);
    assert!(parts.iter().all(|p| p.len() <= max));
    assert!(parts[0].contains("### summary\nSUMMARY"));
    // Turns that fit start a part; only the 300 KiB turn is cut mid-turn.
    let mid_turn = parts[1..].iter().filter(|p| !p.starts_with("### ")).count();
    assert_eq!(mid_turn, 2);
    let order: Vec<usize> = (0..12)
        .map(|i| doc.find(&format!("turn-{i:03}")).unwrap())
        .collect();
    assert!(order.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn render_carryover_keeps_notice_summary_skips_injected_and_trims_oldest_post_summary_first() {
    struct FilteringParser;
    impl TranscriptParser for FilteringParser {
        fn format_id(&self) -> &'static str {
            "test"
        }
        fn discovery_layout(&self) -> TranscriptDiscoveryLayout {
            TranscriptDiscoveryLayout::RecursiveJsonl {
                search_roots: &[],
                skip_parent_dir: None,
                subagents_subdir: None,
                subagent_stem_prefix: None,
            }
        }
        fn parse(&self, _: &str) -> ParsedTranscript {
            unreachable!()
        }
        fn is_compaction_summary(&self, entry: &TranscriptEntry) -> bool {
            entry.kind == TranscriptEntryKind::Notice
                && entry.raw_type.as_deref() == Some("checkpoint")
        }
        fn is_harness_injected(&self, entry: &TranscriptEntry) -> bool {
            entry.text.as_deref() == Some("HARNESS_BOILERPLATE")
        }
    }

    let mut summary = base_entry(
        "cp".into(),
        1,
        TranscriptEntryKind::Notice,
        None,
        Some("system"),
        Some("CHECKPOINT_SUMMARY_BODY".into()),
    );
    summary.raw_type = Some("checkpoint".into());

    let parsed = ParsedTranscript {
        format_id: "test".into(),
        entries: vec![
            base_entry(
                "old".into(),
                0,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("PRE_COMPACTION_TURN".into()),
            ),
            summary,
            base_entry(
                "inj".into(),
                2,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("HARNESS_BOILERPLATE".into()),
            ),
            base_entry(
                "u1".into(),
                3,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("oldest-post-summary-turn-aaaa".into()),
            ),
            base_entry(
                "a1".into(),
                3,
                TranscriptEntryKind::AssistantMessage,
                None,
                Some("assistant"),
                Some("middle-post-summary-turn-bbbb".into()),
            ),
            base_entry(
                "u2".into(),
                4,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("newest-turn-cccc".into()),
            ),
        ],
        files: Vec::new(),
        usage: Default::default(),
    };

    let full = render_carryover(&parsed, &FilteringParser, 4096, &|t| t.to_owned());
    assert_eq!(full.dropped, 0);
    assert!(!full.text.contains("PRE_COMPACTION_TURN"));
    assert!(!full.text.contains("HARNESS_BOILERPLATE"));
    assert!(full.text.contains("### summary\nCHECKPOINT_SUMMARY_BODY"));

    // Exact-fit budget keeps all turns with zero dropped.
    let exact = render_carryover(&parsed, &FilteringParser, full.text.len(), &|t| {
        t.to_owned()
    });
    assert_eq!(exact.dropped, 0);
    assert_eq!(exact.text, full.text);

    // Tighter budget preserves summary + newest turn and drops oldest post-summary turns first.
    let tight_budget = HEADER.len()
        + "### summary\nCHECKPOINT_SUMMARY_BODY".len()
        + 2
        + TRIMMED_MARKER.len()
        + 2
        + "### user\nnewest-turn-cccc".len();
    let trimmed = render_carryover(&parsed, &FilteringParser, tight_budget, &|t| t.to_owned());
    assert_eq!(trimmed.dropped, 2);
    assert!(trimmed.text.len() <= tight_budget);
    assert!(trimmed
        .text
        .contains("### summary\nCHECKPOINT_SUMMARY_BODY"));
    assert!(trimmed.text.contains(TRIMMED_MARKER));
    assert!(trimmed.text.contains("newest-turn-cccc"));
    assert!(!trimmed.text.contains("oldest-post-summary-turn-aaaa"));
    assert!(!trimmed.text.contains("middle-post-summary-turn-bbbb"));
}

fn fake_hash(bytes: &[u8]) -> String {
    // Simple deterministic 64-hex digest for unit testing in org-agent-runtime (no crypto dep).
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x100000001b3;
    for &b in bytes {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x100000001b3);
        h2 = h2.wrapping_mul(31).wrapping_add(u64::from(b));
    }
    format!("{h1:016x}{h2:016x}{h1:016x}{h2:016x}")
}

#[test]
fn context_projection_packet_v1_strict_serde_digest_and_delta_contract() {
    let parsed = ParsedTranscript {
        format_id: "codex".into(),
        entries: vec![
            base_entry(
                "s".into(),
                0,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("SUMMARY".into()),
            ),
            base_entry(
                "u1".into(),
                1,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("first user message".into()),
            ),
            base_entry(
                "t1".into(),
                2,
                TranscriptEntryKind::ToolCall,
                Some("Bash".into()),
                Some("assistant"),
                Some("secret tool call".into()),
            ),
            base_entry(
                "th1".into(),
                3,
                TranscriptEntryKind::Thinking,
                None,
                Some("assistant"),
                Some("private chain of thought".into()),
            ),
            base_entry(
                "a1".into(),
                4,
                TranscriptEntryKind::AssistantMessage,
                None,
                Some("assistant"),
                Some("verified assistant reply".into()),
            ),
        ],
        files: Vec::new(),
        usage: Default::default(),
    };
    let req = ProjectionBuildRequest {
        source_runtime: "codex",
        source_session_id: Some("sess-codex-1"),
        projection_mode: ProjectionMode::CrossHarnessSwitch,
        objective: "Continue TASK-433.2 implementation",
        delta: Some(ContextProjectionDelta {
            summary: "Added schema types".into(),
            provenance: "airlock:lease-1".into(),
        }),
        budget: 8192,
    };
    let projected = project_transcript(&parsed, &Summarized, &req, &|t| t.to_owned(), &fake_hash);
    let packet = projected.packet;
    assert_eq!(packet.version, CONTEXT_PROJECTION_PACKET_VERSION);
    assert_eq!(packet.source_runtime, "codex");
    assert_eq!(packet.source_session_id.as_deref(), Some("sess-codex-1"));
    assert_eq!(packet.projection_mode, ProjectionMode::CrossHarnessSwitch);
    assert_eq!(packet.compaction_summary.as_deref(), Some("SUMMARY"));
    assert_eq!(packet.turns.len(), 2);
    assert!(packet.validate(&fake_hash).is_ok());

    let doc = packet.render_document();
    assert!(doc.contains("### summary\nSUMMARY"));
    assert!(doc.contains("Continue TASK-433.2 implementation"));
    assert!(doc.contains("Added schema types"));
    assert!(doc.contains("first user message"));
    assert!(doc.contains("verified assistant reply"));
    assert!(!doc.contains("secret tool call"));
    assert!(!doc.contains("private chain of thought"));

    // Exact JSON round-trip succeeds.
    let json = serde_json::to_string(&packet).unwrap();
    let decoded: ContextProjectionPacket = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, packet);
    assert!(decoded.validate(&fake_hash).is_ok());

    // Unknown fields fail closed (`#[serde(deny_unknown_fields)]`).
    let mut val: serde_json::Value = serde_json::from_str(&json).unwrap();
    val.as_object_mut()
        .unwrap()
        .insert("legacy_document".into(), serde_json::json!("nope"));
    assert!(serde_json::from_value::<ContextProjectionPacket>(val).is_err());

    // Non-v1 version fails closed (Rule #7 exact-version match).
    for bad_ver in [0_u32, 2_u32] {
        let mut bad = packet.clone();
        bad.version = bad_ver;
        assert!(bad.validate(&fake_hash).is_err());
    }

    // Tampering any signed field fails digest verification.
    let mut tampered = packet.clone();
    tampered.objective = "tampered objective".into();
    assert!(tampered.validate(&fake_hash).is_err());

    let mut tampered_delta = packet.clone();
    tampered_delta.delta.as_mut().unwrap().provenance = "spoofed".into();
    assert!(tampered_delta.validate(&fake_hash).is_err());

    let mut tampered_mode = packet;
    tampered_mode.projection_mode = ProjectionMode::SubscriptionFailover;
    assert!(tampered_mode.validate(&fake_hash).is_err());
}

#[test]
fn single_turn_transcript_export_keeps_canonical_framing_while_manual_document_is_verbatim() {
    let parsed = ParsedTranscript {
        format_id: "codex".into(),
        entries: vec![base_entry(
            "u1".into(),
            1,
            TranscriptEntryKind::UserMessage,
            None,
            Some("user"),
            Some("single user prompt".into()),
        )],
        files: Vec::new(),
        usage: Default::default(),
    };
    let req = ProjectionBuildRequest {
        source_runtime: "codex",
        source_session_id: Some("sess-1turn"),
        projection_mode: ProjectionMode::ManualImport,
        objective: "",
        delta: None,
        budget: 4096,
    };
    let projected = project_transcript(&parsed, &Summarized, &req, &|t| t.to_owned(), &fake_hash);
    assert!(
        projected.document.starts_with(HEADER),
        "1-turn transcript export must preserve canonical header: {}",
        projected.document
    );
    assert!(
        projected.document.contains("### user\nsingle user prompt"),
        "1-turn transcript export must preserve speaker heading: {}",
        projected.document
    );

    let manual =
        ContextProjectionPacket::from_manual_document("custom imported text".into(), &fake_hash);
    assert_eq!(manual.source_runtime, "manual");
    assert_eq!(manual.render_document(), "custom imported text");
}

#[test]
fn airlock_seed_projection_excludes_summary_filters_sensitive_turns_and_enforces_bounds() {
    let parsed = ParsedTranscript {
        format_id: "codex".into(),
        entries: vec![
            base_entry(
                "s".into(),
                0,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("SUMMARY".into()),
            ),
            base_entry(
                "u1".into(),
                1,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("Benign turn 1".into()),
            ),
            base_entry(
                "u2".into(),
                2,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("FORBIDDEN private note".into()),
            ),
            base_entry(
                "a2".into(),
                3,
                TranscriptEntryKind::AssistantMessage,
                None,
                Some("assistant"),
                Some("Benign reply 2".into()),
            ),
            base_entry(
                "u3".into(),
                4,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("Benign turn 3".into()),
            ),
        ],
        files: Vec::new(),
        usage: Default::default(),
    };
    let req = AirlockSeedProjectionRequest {
        source_runtime: "codex",
        source_session_id: Some("sess-1"),
        objective: "Check public release notes",
        budget: 2048,
        max_turns: 2,
    };
    let projected = project_airlock_seed_transcript(
        &parsed,
        &Summarized,
        &req,
        &|text| !text.contains("FORBIDDEN"),
        &|t| t.to_owned(),
        &fake_hash,
    );
    assert_eq!(
        projected.packet.projection_mode,
        ProjectionMode::AirlockSeed
    );
    assert_eq!(projected.packet.compaction_summary, None);
    assert_eq!(projected.packet.delta, None);
    assert_eq!(projected.packet.turns.len(), 2);
    assert_eq!(projected.packet.dropped_turns, 2); // 1 filtered + 1 trimmed by max_turns
    assert!(projected.packet.validate(&fake_hash).is_ok());
    assert!(projected.document.starts_with(AIRLOCK_SEED_HEADER));
    assert!(projected.document.len() <= req.budget);
    assert!(!projected.document.contains("SUMMARY"));
    assert!(!projected.document.contains("FORBIDDEN"));
    assert!(!projected.document.contains("Benign turn 1"));
    assert!(projected.document.contains("Benign reply 2"));
    assert!(projected.document.contains("Benign turn 3"));

    // Tight budget that transitions dropped from 0 -> 1 never panics and stays strictly within budget.
    let tight_parsed = ParsedTranscript {
        format_id: "codex".into(),
        entries: vec![base_entry(
            "u1".into(),
            1,
            TranscriptEntryKind::UserMessage,
            None,
            Some("user"),
            Some("turn that will not fit in tight budget".into()),
        )],
        files: Vec::new(),
        usage: Default::default(),
    };
    let tight_budget =
        AIRLOCK_SEED_HEADER.len() + "### objective\nVerify".len() + TRIMMED_MARKER.len() + 4;
    let tight = project_airlock_seed_transcript(
        &tight_parsed,
        &Summarized,
        &AirlockSeedProjectionRequest {
            source_runtime: "codex",
            source_session_id: None,
            objective: "Verify CVE-2026-0001 long objective text",
            budget: tight_budget,
            max_turns: 4,
        },
        &|_| true,
        &|t| t.to_owned(),
        &fake_hash,
    );
    assert!(tight.packet.validate(&fake_hash).is_ok());
    assert_eq!(tight.document, tight.packet.render_document());
    assert!(
        tight.document.len() <= tight_budget,
        "{} > {tight_budget}",
        tight.document.len()
    );

    // Adjacent same-role entries that combine into an excluded marker are re-checked and dropped.
    let split_parsed = ParsedTranscript {
        format_id: "codex".into(),
        entries: vec![
            base_entry(
                "u1".into(),
                1,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("SELECT body".into()),
            ),
            base_entry(
                "u2".into(),
                2,
                TranscriptEntryKind::UserMessage,
                None,
                Some("user"),
                Some("FROM messages".into()),
            ),
            base_entry(
                "a1".into(),
                3,
                TranscriptEntryKind::AssistantMessage,
                None,
                Some("assistant"),
                Some("Benign reply".into()),
            ),
        ],
        files: Vec::new(),
        usage: Default::default(),
    };
    let split_proj = project_airlock_seed_transcript(
        &split_parsed,
        &Summarized,
        &req,
        &|text| !(text.contains("SELECT") && text.contains("FROM messages")),
        &|t| t.to_owned(),
        &fake_hash,
    );
    assert!(!split_proj.document.contains("SELECT"));
    assert!(!split_proj.document.contains("FROM messages"));
    assert!(split_proj.document.contains("Benign reply"));
}
