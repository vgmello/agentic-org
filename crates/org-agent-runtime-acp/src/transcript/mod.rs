//! Sans-I/O conversation transcript parsers for ACP runtimes (`agy`, `gemini`, `kimi`, `pi`).

mod agy_parse;
mod agy_subagents;
mod generic_parse;

use std::borrow::Cow;

use org_agent_runtime::carryover::{strip_tagged_blocks, unwrap_exact_tagged_block};
use org_agent_runtime::transcript::{
    LoadedSubagentTranscript, ParsedTranscript, SubagentTranscriptRef, TranscriptDiscoveryLayout,
    TranscriptEntry, TranscriptEntryKind, TranscriptParser,
};

use self::agy_parse::parse_agy_jsonl;
use self::agy_subagents::{attach_agy_subagents, extract_agy_subagent_refs};
use self::generic_parse::parse_generic_acp_jsonl;

/// Sans-I/O Antigravity transcript parser registered by [`crate::AgyRuntime`].
pub(crate) struct AgyTranscriptParser;

/// Static parser instance returned by [`crate::AgyRuntime::transcript_parser`].
pub(crate) static AGY_TRANSCRIPT_PARSER: AgyTranscriptParser = AgyTranscriptParser;

impl TranscriptParser for AgyTranscriptParser {
    fn format_id(&self) -> &'static str {
        "agy"
    }

    fn discovery_layout(&self) -> TranscriptDiscoveryLayout {
        TranscriptDiscoveryLayout::ConversationDir {
            brain_root: ".gemini/antigravity-cli/brain",
            transcript_rel_path: ".system_generated/logs/transcript.jsonl",
        }
    }

    fn extract_subagent_refs(
        &self,
        raw: &str,
        parent_session_id: &str,
    ) -> Vec<SubagentTranscriptRef> {
        extract_agy_subagent_refs(raw, parent_session_id)
    }

    fn parse(&self, raw: &str) -> ParsedTranscript {
        parse_agy_jsonl(raw)
    }

    /// Antigravity writes compaction checkpoints as `type: "CHECKPOINT"` system steps (or
    /// `<CONTEXT_SUMMARY>` user blocks).
    fn is_compaction_summary(&self, entry: &TranscriptEntry) -> bool {
        let Some(text) = entry
            .text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return false;
        };
        match entry.kind {
            TranscriptEntryKind::Notice => entry.raw_type.as_deref() == Some("CHECKPOINT"),
            TranscriptEntryKind::UserMessage => unwrap_exact_tagged_block(text, "CONTEXT_SUMMARY")
                .is_some_and(|inner| !inner.is_empty()),
            _ => false,
        }
    }

    /// Antigravity system/notice steps (except `CHECKPOINT`) and metadata-only user steps are
    /// harness-injected.
    fn is_harness_injected(&self, entry: &TranscriptEntry) -> bool {
        if self.is_compaction_summary(entry) {
            return false;
        }
        match entry.kind {
            TranscriptEntryKind::Notice => true,
            TranscriptEntryKind::UserMessage => self
                .conversation_text(entry)
                .is_none_or(|t| t.trim().is_empty()),
            _ => false,
        }
    }

    /// Antigravity wraps each user turn as `<USER_REQUEST>` next to its own metadata blocks
    /// (local time, settings changes, system messages); only the request is the person's.
    fn conversation_text<'a>(&self, entry: &'a TranscriptEntry) -> Option<Cow<'a, str>> {
        let text = entry.text.as_deref()?;
        if self.is_compaction_summary(entry) {
            if let Some(inner) = unwrap_exact_tagged_block(text, "CONTEXT_SUMMARY") {
                return (!inner.is_empty()).then_some(Cow::Borrowed(inner));
            }
            return (!text.trim().is_empty()).then_some(Cow::Borrowed(text));
        }
        if entry.kind != TranscriptEntryKind::UserMessage {
            return Some(Cow::Borrowed(text));
        }
        let kept = strip_tagged_blocks(text, |tag| {
            matches!(
                tag,
                "ADDITIONAL_METADATA"
                    | "USER_SETTINGS_CHANGE"
                    | "SYSTEM_MESSAGE"
                    | "EPHEMERAL_MESSAGE"
                    | "system-reminder"
            )
        });
        let trimmed = kept.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(inner) = unwrap_exact_tagged_block(trimmed, "USER_REQUEST") {
            return (!inner.is_empty()).then(|| Cow::Owned(inner.to_owned()));
        }
        Some(kept)
    }

    fn attach_subagents(
        &self,
        parent: &mut ParsedTranscript,
        subagents: Vec<LoadedSubagentTranscript>,
    ) {
        attach_agy_subagents(parent, subagents);
    }
}

/// Declarative sans-I/O JSONL transcript parser for standard ACP CLIs (`gemini`, `kimi`, `pi`).
pub(crate) struct GenericAcpTranscriptParser {
    format_id: &'static str,
    search_roots: &'static [&'static str],
}

/// Static parser instance returned by [`crate::GeminiRuntime::transcript_parser`].
pub(crate) static GEMINI_TRANSCRIPT_PARSER: GenericAcpTranscriptParser =
    GenericAcpTranscriptParser {
        format_id: "gemini",
        search_roots: &[".gemini/sessions"],
    };

/// Static parser instance returned by [`crate::KimiRuntime::transcript_parser`].
pub(crate) static KIMI_TRANSCRIPT_PARSER: GenericAcpTranscriptParser = GenericAcpTranscriptParser {
    format_id: "kimi",
    search_roots: &[".kimi/sessions"],
};

/// Static parser instance returned by [`crate::PiRuntime::transcript_parser`].
pub(crate) static PI_TRANSCRIPT_PARSER: GenericAcpTranscriptParser = GenericAcpTranscriptParser {
    format_id: "pi",
    search_roots: &[".pi/agent/sessions", ".pi/sessions"],
};

impl TranscriptParser for GenericAcpTranscriptParser {
    fn format_id(&self) -> &'static str {
        self.format_id
    }

    fn discovery_layout(&self) -> TranscriptDiscoveryLayout {
        TranscriptDiscoveryLayout::RecursiveJsonl {
            search_roots: self.search_roots,
            skip_parent_dir: None,
            subagents_subdir: None,
            subagent_stem_prefix: None,
        }
    }

    fn parse(&self, raw: &str) -> ParsedTranscript {
        parse_generic_acp_jsonl(self.format_id, raw)
    }

    fn is_compaction_summary(&self, entry: &TranscriptEntry) -> bool {
        let Some(text) = entry
            .text
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return false;
        };
        match entry.kind {
            TranscriptEntryKind::Notice => entry.raw_type.as_deref() == Some("compaction_summary"),
            TranscriptEntryKind::UserMessage => {
                text.starts_with("This session is being continued")
                    || unwrap_exact_tagged_block(text, "CONTEXT_SUMMARY")
                        .is_some_and(|inner| !inner.is_empty())
                    || unwrap_exact_tagged_block(text, "compaction_summary")
                        .is_some_and(|inner| !inner.is_empty())
            }
            _ => false,
        }
    }

    fn is_harness_injected(&self, entry: &TranscriptEntry) -> bool {
        if self.is_compaction_summary(entry) {
            return false;
        }
        match entry.kind {
            TranscriptEntryKind::Notice => true,
            TranscriptEntryKind::UserMessage => self
                .conversation_text(entry)
                .is_none_or(|t| t.trim().is_empty()),
            _ => false,
        }
    }

    fn conversation_text<'a>(&self, entry: &'a TranscriptEntry) -> Option<Cow<'a, str>> {
        let text = entry.text.as_deref()?;
        if self.is_compaction_summary(entry) {
            if let Some(inner) = unwrap_exact_tagged_block(text, "CONTEXT_SUMMARY")
                .or_else(|| unwrap_exact_tagged_block(text, "compaction_summary"))
            {
                return (!inner.is_empty()).then_some(Cow::Borrowed(inner));
            }
            return (!text.trim().is_empty()).then_some(Cow::Borrowed(text));
        }
        if entry.kind != TranscriptEntryKind::UserMessage {
            return Some(Cow::Borrowed(text));
        }
        let cleaned = strip_tagged_blocks(text, |tag| {
            matches!(
                tag,
                "system-reminder"
                    | "task-notification"
                    | "environment_context"
                    | "user_instructions"
                    | "ADDITIONAL_METADATA"
                    | "USER_SETTINGS_CHANGE"
                    | "SYSTEM_MESSAGE"
                    | "EPHEMERAL_MESSAGE"
                    | "workspace_context"
                    | "gemini_context"
            )
        });
        (!cleaned.trim().is_empty()).then_some(cleaned)
    }
}

#[cfg(test)]
mod carryover_tests {
    use org_agent_runtime::carryover::render_carryover;

    use super::*;

    #[test]
    fn carryover_keeps_only_the_agy_user_request() {
        let raw = [
            r#"{"type":"USER_INPUT","step_index":0,"source":"USER_EXPLICIT","status":"DONE","created_at":"2026-11-25T04:11:33Z","content":"<USER_REQUEST>\nfix the login bug\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: injected-0042.\n</ADDITIONAL_METADATA>\n<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection`: injected-0043.\n</USER_SETTINGS_CHANGE>"}"#,
            r#"{"type":"SYSTEM_MESSAGE","step_index":1,"content":"<SYSTEM_MESSAGE>injected-0044</SYSTEM_MESSAGE>"}"#,
            r#"{"type":"PLANNER_RESPONSE","step_index":2,"content":"Fixed it."}"#,
        ]
        .join("\n");
        let parsed = AGY_TRANSCRIPT_PARSER.parse(&raw);
        let doc =
            render_carryover(&parsed, &AGY_TRANSCRIPT_PARSER, 1 << 20, &|t| t.to_owned()).text;
        assert!(
            doc.contains("### user\nfix the login bug\n\n### assistant\nFixed it."),
            "{doc}"
        );
        for injected in ["injected-004", "<"] {
            assert!(!doc.contains(injected), "kept {injected}: {doc}");
        }
    }

    #[test]
    fn carryover_starts_at_latest_agy_checkpoint_step() {
        let raw = [
            r#"{"type":"USER_INPUT","step_index":0,"source":"USER_EXPLICIT","status":"DONE","content":"<USER_REQUEST>\nold turn before compaction\n</USER_REQUEST>"}"#,
            r#"{"type":"PLANNER_RESPONSE","step_index":1,"content":"old answer"}"#,
            r##"{"type":"CHECKPOINT","step_index":2,"source":"SYSTEM","status":"DONE","created_at":"2026-12-04T20:18:23Z","input_tokens":100,"output_tokens":50,"content":"# Resuming from a compaction\n\nPhase 2 canary verified."}"##,
            r#"{"type":"USER_INPUT","step_index":3,"source":"USER_EXPLICIT","status":"DONE","content":"<ADDITIONAL_METADATA>time=now</ADDITIONAL_METADATA>\n<EPHEMERAL_MESSAGE>injected-ephemeral</EPHEMERAL_MESSAGE>"}"#,
            r#"{"type":"USER_INPUT","step_index":4,"source":"USER_EXPLICIT","status":"DONE","content":"<USER_REQUEST>\nfinish rollout\n</USER_REQUEST>\n<SYSTEM_MESSAGE>injected-sys</SYSTEM_MESSAGE>"}"#,
            r#"{"type":"PLANNER_RESPONSE","step_index":5,"content":"All 7 agents migrated."}"#,
        ]
        .join("\n");
        let parsed = AGY_TRANSCRIPT_PARSER.parse(&raw);
        let doc =
            render_carryover(&parsed, &AGY_TRANSCRIPT_PARSER, 1 << 20, &|t| t.to_owned()).text;
        assert!(
            doc.contains("### summary\n# Resuming from a compaction\n\nPhase 2 canary verified."),
            "{doc}"
        );
        assert!(doc.contains("### user\nfinish rollout"), "{doc}");
        assert!(
            doc.contains("### assistant\nAll 7 agents migrated."),
            "{doc}"
        );
        for dropped in [
            "old turn before compaction",
            "old answer",
            "injected-ephemeral",
            "injected-sys",
            "time=now",
        ] {
            assert!(!doc.contains(dropped), "kept {dropped}: {doc}");
        }
    }

    #[test]
    fn carryover_filters_generic_acp_compaction_and_gemini_injections() {
        let raw = [
            r#"{"type":"user","content":"stale pre-compaction prompt"}"#,
            r#"{"type":"assistant","content":"stale reply"}"#,
            r#"{"type":"compaction_summary","summary":"Gemini checkpoint: UI tests green."}"#,
            r#"{"type":"user","content":"<gemini_context>injected-gemini</gemini_context><system-reminder>injected-rem</system-reminder>ship T-A693"}"#,
            r#"{"type":"user","content":"<workspace_context>only-injected</workspace_context>"}"#,
            r#"{"type":"assistant","content":"Pushed T-A693."}"#,
        ]
        .join("\n");
        let parsed = GEMINI_TRANSCRIPT_PARSER.parse(&raw);
        let doc = render_carryover(&parsed, &GEMINI_TRANSCRIPT_PARSER, 1 << 20, &|t| {
            t.to_owned()
        })
        .text;
        assert!(
            doc.contains("### summary\nGemini checkpoint: UI tests green."),
            "{doc}"
        );
        assert!(doc.contains("### user\nship T-A693"), "{doc}");
        assert!(doc.contains("### assistant\nPushed T-A693."), "{doc}");
        for dropped in [
            "stale pre-compaction prompt",
            "stale reply",
            "injected-gemini",
            "injected-rem",
            "only-injected",
        ] {
            assert!(!doc.contains(dropped), "kept {dropped}: {doc}");
        }
        assert!(parsed
            .entries
            .iter()
            .filter(|e| {
                e.text
                    .as_deref()
                    .is_some_and(|t| t.contains("only-injected"))
            })
            .all(|e| GEMINI_TRANSCRIPT_PARSER.is_harness_injected(e)));
    }

    #[test]
    fn agy_and_generic_acp_handle_empty_and_inline_tags_safely() {
        let agy_raw = [
            r#"{"type":"CHECKPOINT","step_index":0,"source":"SYSTEM","status":"DONE","content":"Prior valid checkpoint."}"#,
            r#"{"type":"USER_INPUT","step_index":1,"source":"USER_EXPLICIT","status":"DONE","content":"<CONTEXT_SUMMARY>   </CONTEXT_SUMMARY>"}"#,
            r#"{"type":"USER_INPUT","step_index":2,"source":"USER_EXPLICIT","status":"DONE","content":"<USER_REQUEST>\n  \n</USER_REQUEST>\n<ADDITIONAL_METADATA>t</ADDITIONAL_METADATA>"}"#,
            r#"{"type":"USER_INPUT","step_index":3,"source":"USER_EXPLICIT","status":"DONE","content":"Inspect <CONTEXT_SUMMARY>sample</CONTEXT_SUMMARY> and <USER_REQUEST>a</USER_REQUEST> plus trailing text"}"#,
            r#"{"type":"PLANNER_RESPONSE","step_index":4,"content":"Done."}"#,
        ]
        .join("\n");
        let parsed = AGY_TRANSCRIPT_PARSER.parse(&agy_raw);
        let doc =
            render_carryover(&parsed, &AGY_TRANSCRIPT_PARSER, 1 << 20, &|t| t.to_owned()).text;
        assert!(
            doc.contains("### summary\nPrior valid checkpoint."),
            "{doc}"
        );
        assert!(
            doc.contains(
                "Inspect <CONTEXT_SUMMARY>sample</CONTEXT_SUMMARY> and <USER_REQUEST>a</USER_REQUEST> plus trailing text"
            ),
            "{doc}"
        );
        assert!(doc.contains("### assistant\nDone."), "{doc}");
        assert!(parsed
            .entries
            .iter()
            .filter(|e| e
                .text
                .as_deref()
                .is_some_and(|t| t.starts_with("<USER_REQUEST>\n  \n")))
            .all(|e| AGY_TRANSCRIPT_PARSER.is_harness_injected(e)));

        let generic_raw = [
            r#"{"type":"compaction_summary","summary":"Prior Gemini summary."}"#,
            r#"{"type":"user","content":"<compaction_summary>  </compaction_summary>"}"#,
            r#"{"type":"user","content":"Please inspect <CONTEXT_SUMMARY>foo</CONTEXT_SUMMARY> rendering"}"#,
        ]
        .join("\n");
        let gparsed = GEMINI_TRANSCRIPT_PARSER.parse(&generic_raw);
        let gdoc = render_carryover(&gparsed, &GEMINI_TRANSCRIPT_PARSER, 1 << 20, &|t| {
            t.to_owned()
        })
        .text;
        assert!(
            gdoc.contains("### summary\nPrior Gemini summary."),
            "{gdoc}"
        );
        assert!(
            gdoc.contains("Please inspect <CONTEXT_SUMMARY>foo</CONTEXT_SUMMARY> rendering"),
            "{gdoc}"
        );
    }
}
