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
        let role = match entry.kind {
            _ if start == Some(i) => SUMMARY,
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

/// Keeps the summary and drops the oldest turns until the document fits `budget`; a summary
/// that alone is too large is cut.
fn fit(summary: Option<String>, mut rest: Vec<String>, budget: usize) -> Carryover {
    // Each part costs its bytes plus a "\n\n" separator.
    let cost = |t: &String| t.len() + 2;
    let fixed = HEADER.len() + summary.as_ref().map_or(0, cost) + TRIMMED_MARKER.len() + 2;
    let mut total = fixed + rest.iter().map(cost).sum::<usize>();
    let mut dropped = 0;
    while total > budget && dropped < rest.len() {
        total -= cost(&rest[dropped]);
        dropped += 1;
    }
    let kept = rest.split_off(dropped);
    let turns = (usize::from(summary.is_some()) + kept.len()) as u32;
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
}
