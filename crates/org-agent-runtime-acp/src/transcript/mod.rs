//! Sans-I/O conversation transcript parsers for ACP runtimes (`agy`, `gemini`, `kimi`, `pi`).

mod agy_parse;
mod agy_subagents;
mod generic_parse;

use std::borrow::Cow;

use org_agent_runtime::carryover::strip_tagged_blocks;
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

    /// Antigravity wraps each user turn as `<USER_REQUEST>` next to its own metadata blocks
    /// (local time, settings changes); only the request is the person's.
    fn conversation_text<'a>(&self, entry: &'a TranscriptEntry) -> Option<Cow<'a, str>> {
        let text = entry.text.as_deref()?;
        if entry.kind != TranscriptEntryKind::UserMessage {
            return Some(Cow::Borrowed(text));
        }
        let kept = strip_tagged_blocks(text, |tag| {
            matches!(tag, "ADDITIONAL_METADATA" | "USER_SETTINGS_CHANGE")
        });
        let request = kept
            .trim()
            .strip_prefix("<USER_REQUEST>")
            .and_then(|r| r.strip_suffix("</USER_REQUEST>"))
            .map(|r| r.trim().to_owned());
        Some(request.map_or(kept, Cow::Owned))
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
}
