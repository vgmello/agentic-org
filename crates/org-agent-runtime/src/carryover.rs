//! Conversation carry-over (`TASK-391`): renders a parsed transcript as one plain document a
//! later session, on any runtime, reads as its own previous conversation.
//!
//! Pure and runtime-neutral: the runtime only says which entry is a compaction summary
//! ([`TranscriptParser::is_compaction_summary`]) and what its harness injected
//! ([`TranscriptParser::conversation_text`]); the office reads the file and supplies the
//! redaction. The document keeps the latest summary, then every later user and assistant turn
//! as text; tool calls, tool results, thinking and injected content are dropped.

use std::borrow::Cow;

use crate::transcript::{ParsedTranscript, TranscriptEntryKind, TranscriptParser};

const TRIMMED_MARKER: &str = "[older turns trimmed]";
const TURN_SEPARATOR: &str = "\n\n### ";
const SUMMARY: &str = "summary";
const HEADER: &str = "# Your previous conversation\n\n\
This single document is your full previous conversation, carried over from another session or \
runtime: the latest summary, then every later user and assistant turn as text (tools and \
thinking dropped, secrets redacted). Treat it as your own memory and continue from where it ends.\n\n";

/// A rendered carry-over document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Carryover {
    /// The document text.
    pub text: String,
    /// Turns kept in the document.
    pub turns: u32,
    /// Oldest turns dropped to fit the budget.
    pub dropped: u32,
}

/// Renders `parsed` as a carry-over document of at most `budget` bytes. Every kept turn passes
/// through `redact`.
pub fn render_carryover(
    parsed: &ParsedTranscript,
    parser: &dyn TranscriptParser,
    budget: usize,
    redact: &dyn Fn(&str) -> String,
) -> Carryover {
    let start = parsed
        .entries
        .iter()
        .rposition(|e| parser.is_compaction_summary(e));
    let first = start.unwrap_or(0);
    let mut blocks: Vec<(&str, String)> = Vec::new();
    for (i, entry) in parsed.entries.iter().enumerate().skip(first) {
        let is_summary = start == Some(i);
        if !is_summary && parser.is_harness_injected(entry) {
            continue;
        }
        let role = match entry.kind {
            _ if is_summary => SUMMARY,
            TranscriptEntryKind::UserMessage => "user",
            TranscriptEntryKind::AssistantMessage => "assistant",
            _ => continue,
        };
        let Some(line) = parser.conversation_text(entry) else {
            continue;
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match blocks.last_mut() {
            Some((last, text)) if *last == role => {
                text.push('\n');
                text.push_str(line);
            }
            _ => blocks.push((role, line.to_owned())),
        }
    }
    let has_summary = blocks.first().is_some_and(|(role, _)| *role == SUMMARY);
    let mut turns: Vec<String> = blocks
        .into_iter()
        .map(|(role, text)| redact(&format!("### {role}\n{text}")))
        .collect();
    let summary = has_summary.then(|| turns.remove(0));
    fit(summary, turns, budget)
}

/// `document` (a rendered carry-over) cut into consecutive parts of at most `max` bytes, in
/// order, at turn boundaries where one fits; a turn larger than `max` is cut at a character
/// boundary (`TASK-391.1`). The parts concatenate back to `document`.
pub fn split_document(document: &str, max: usize) -> Vec<&str> {
    // Room for one character of any width, so every part makes progress.
    let max = max.max(4);
    let mut parts = Vec::new();
    let mut rest = document;
    while rest.len() > max {
        let mut end = max;
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let cut = rest[..end]
            .rfind(TURN_SEPARATOR)
            .filter(|&at| at > 0)
            .map_or(end, |at| at + 2);
        parts.push(&rest[..cut]);
        rest = &rest[cut..];
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts
}

/// Removes every `<tag …>…</tag>` block whose tag name `injected` accepts; an unclosed tag is
/// kept as written.
pub fn strip_tagged_blocks(text: &str, injected: impl Fn(&str) -> bool) -> Cow<'_, str> {
    let mut out = String::new();
    let mut rest = text;
    let mut changed = false;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        let name_len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
            .unwrap_or(after.len());
        let name = &after[..name_len];
        let block_end =
            (name_len > 0 && after[name_len..].starts_with(['>', ' ', '\n']) && injected(name))
                .then(|| {
                    let close = format!("</{name}>");
                    after.find(&close).map(|end| end + close.len())
                })
                .flatten();
        match block_end {
            Some(end) => {
                out.push_str(&rest[..open]);
                rest = &after[end..];
                changed = true;
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    if !changed {
        return Cow::Borrowed(text);
    }
    out.push_str(rest);
    Cow::Owned(out)
}

/// If the entirety of `text.trim()` is a single `<tag>...</tag>` wrapper (with no surrounding
/// text and no premature closing tag), returns the trimmed inner body (which may be empty).
pub fn unwrap_exact_tagged_block<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let trimmed = text.trim();
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let inner = trimmed.strip_prefix(&open)?.strip_suffix(&close)?;
    if inner.contains(&close) {
        return None;
    }
    Some(inner.trim())
}

/// Keeps the summary and drops the oldest post-summary turns until the document fits `budget`;
/// a summary that alone is too large is cut.
fn fit(summary: Option<String>, mut rest: Vec<String>, budget: usize) -> Carryover {
    let summary_len = summary.as_ref().map_or(0, String::len);
    let has_summary = summary.is_some();
    let mut kept_bytes: usize = rest.iter().map(String::len).sum();
    let doc_len = |has_marker: bool, bytes: usize, count: usize| -> usize {
        let parts = usize::from(has_summary) + usize::from(has_marker) + count;
        if parts == 0 {
            return HEADER.len();
        }
        let marker = if has_marker { TRIMMED_MARKER.len() } else { 0 };
        HEADER.len() + summary_len + marker + bytes + (parts - 1) * 2
    };
    let mut dropped = 0;
    if doc_len(false, kept_bytes, rest.len()) > budget {
        while dropped < rest.len() && doc_len(true, kept_bytes, rest.len() - dropped) > budget {
            kept_bytes -= rest[dropped].len();
            dropped += 1;
        }
    }
    let kept = rest.split_off(dropped);
    let turns = (usize::from(has_summary) + kept.len()) as u32;
    let mut parts: Vec<String> = summary.into_iter().collect();
    if dropped > 0 {
        parts.push(TRIMMED_MARKER.to_owned());
    }
    parts.extend(kept);
    Carryover {
        text: cut_bytes(&format!("{HEADER}{}", parts.join("\n\n")), budget),
        turns,
        dropped: dropped as u32,
    }
}

/// `text` cut on a character boundary to at most `max` bytes.
fn cut_bytes(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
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
}
