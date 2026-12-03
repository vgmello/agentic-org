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
const TRIMMED_SUFFIX: &str = "\n\n[older turns trimmed]";
const TURN_SEPARATOR: &str = "\n\n### ";
const SUMMARY: &str = "summary";
const SUMMARY_HEADING: &str = "### summary\n";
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

/// `document` (a rendered carry-over) fitted to `budget` bytes the same way it was rendered:
/// the summary and the newest turns are kept, the oldest turns dropped (`TASK-391.1`).
pub fn fit_document(document: &str, budget: usize) -> Cow<'_, str> {
    if document.len() <= budget {
        return Cow::Borrowed(document);
    }
    let body = document.strip_prefix(HEADER).unwrap_or(document);
    // shortcut: a turn whose own text holds a blank line then `### ` splits into two parts here,
    // so it may lose its head first; upgrade if carry-overs need exact turn bounds.
    let mut parts: Vec<String> = body
        .split(TURN_SEPARATOR)
        .enumerate()
        .map(|(i, part)| {
            let part = part.strip_suffix(TRIMMED_SUFFIX).unwrap_or(part);
            if i == 0 {
                part.to_owned()
            } else {
                format!("### {part}")
            }
        })
        .filter(|part| part != TRIMMED_MARKER)
        .collect();
    let summary = parts
        .first()
        .is_some_and(|p| p.starts_with(SUMMARY_HEADING))
        .then(|| parts.remove(0));
    Cow::Owned(fit(summary, parts, budget).text)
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
    fn trimming_keeps_the_summary_and_newest_turns_at_render_and_at_delivery() {
        let turn = |i: u32| {
            let kind = if i.is_multiple_of(2) {
                TranscriptEntryKind::UserMessage
            } else {
                TranscriptEntryKind::AssistantMessage
            };
            base_entry(
                i.to_string(),
                i,
                kind,
                None,
                None,
                Some(format!("turn-{i:03} {}", "x".repeat(70 * 1024))),
            )
        };
        let mut entries = vec![base_entry(
            "s".into(),
            0,
            TranscriptEntryKind::UserMessage,
            None,
            None,
            Some("SUMMARY".into()),
        )];
        entries.extend((0..20).map(turn));
        let parsed = ParsedTranscript {
            format_id: "test".into(),
            entries,
            files: Vec::new(),
            usage: Default::default(),
        };
        // Above the 1 MiB wire frame, so the trim is what keeps it in budget.
        let budget = 1024 * 1024;
        let doc = render_carryover(&parsed, &Summarized, budget, &|t| t.to_owned());
        assert!(
            doc.text.len() <= budget && doc.dropped > 0,
            "{}",
            doc.dropped
        );
        assert!(doc
            .text
            .contains("### summary\nSUMMARY\n\n[older turns trimmed]"));
        assert!(doc.text.contains("turn-019") && !doc.text.contains("turn-000"));

        let fitted = fit_document(&doc.text, 200 * 1024);
        assert!(fitted.len() <= 200 * 1024);
        assert!(fitted.contains("### summary\nSUMMARY\n\n[older turns trimmed]\n\n### "));
        assert!(
            fitted.contains("turn-019")
                && fitted.contains("turn-018")
                && !fitted.contains("turn-017")
        );
        assert_eq!(fitted.matches(TRIMMED_MARKER).count(), 1);
    }
}
