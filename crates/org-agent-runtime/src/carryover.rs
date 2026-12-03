//! Conversation carry-over (`TASK-391`): renders a parsed transcript as one plain document a
//! later session, on any runtime, reads as its own previous conversation.
//!
//! Pure and runtime-neutral: the runtime only says which entry is a compaction summary
//! ([`TranscriptParser::is_compaction_summary`]); the office reads the file and supplies the
//! redaction. The document keeps the latest summary, then every later user and assistant turn
//! as text; tool calls, tool results and thinking are dropped.

use crate::transcript::{ParsedTranscript, TranscriptEntryKind, TranscriptParser};

const TRIMMED_MARKER: &str = "[older turns trimmed]";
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
    let mut blocks: Vec<(&str, String)> = Vec::new();
    for entry in &parsed.entries[start.unwrap_or(0)..] {
        let (role, line) = match entry.kind {
            TranscriptEntryKind::UserMessage => ("user", entry.text.clone().unwrap_or_default()),
            TranscriptEntryKind::AssistantMessage => {
                ("assistant", entry.text.clone().unwrap_or_default())
            }
            _ => continue,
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
    let mut turns: Vec<String> = blocks
        .into_iter()
        .map(|(role, text)| redact(&format!("### {role}\n{text}")))
        .collect();
    let summary = (start.is_some() && !turns.is_empty()).then(|| turns.remove(0));
    fit(summary, turns, budget)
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
