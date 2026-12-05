use crate::carryover_store::{CarryoverProgress, ContextProjectionRecord};
use org_agent_runtime::carryover::split_document;
use org_session_instructions::{compose_turn_objective, TurnSender, TurnTrigger};

/// An imported conversation a run delivers as its opening turns, one part each, before any
/// other turn (`TASK-391.1`).
#[derive(Debug, Clone)]
pub struct CarryoverDelivery {
    /// Identity of the committed import: only that generation advances or is cleared.
    pub digest: String,
    /// The parts still to send, in order; the last one carries the launch's objective.
    pub parts: std::collections::VecDeque<CarryoverPart>,
}

#[derive(Debug, Clone)]
pub struct CarryoverPart {
    /// The whole turn input.
    pub text: String,
    /// The objective this turn carries for replay and failover: the launch's on the last part
    /// when it fits, none on the others, so the document itself is never replayed.
    pub objective: String,
    /// Lightweight bound attachment IDs carried with the launch objective when folded onto this
    /// part (`TASK-391.1`).
    pub attachment_ids: Vec<String>,
    /// The task key this turn serves when the launch turn is folded onto this part.
    pub task_id: Option<String>,
    /// The record's progress once this part is written.
    pub progress: CarryoverProgress,
    pub last: bool,
}

/// The opening turns of a session that carries `record`, resuming after `done`: the rest of
/// the document in parts that each fit the runtime's opening limit, in order (`TASK-391.1`).
///
/// Parts are sized from the carry-over frame overhead only (never subtracting `objective.len()`).
/// When the launch turn (`objective`, `attachment_ids`, `task_ref`) fits on the last part
/// within `max_opening_bytes`, it is folded onto that part and the returned `bool` is `true`;
/// otherwise the caller keeps `objective` and `attachment_ids` to queue as the next turn.
/// Returns `None` when nothing is left to send.
pub fn carryover_delivery(
    record: ContextProjectionRecord,
    digest: String,
    done: CarryoverProgress,
    objective: &str,
    attachment_ids: &[String],
    task_ref: Option<&str>,
    max_opening_bytes: Option<usize>,
) -> Option<(CarryoverDelivery, bool)> {
    let document = record.packet.render_document();
    if record.packet.is_empty() || document.is_empty() || done.bytes == document.len() as u64 {
        return None;
    }
    let sender_kind = matches!(record.imported_by_relation.as_str(), "owner" | "person")
        .then_some(org_proto::org::MemberKind::Person);
    let sender = TurnSender {
        name: record.imported_by_name,
        handle: record.imported_by_handle,
        relation: record.imported_by_relation,
        sender_kind,
    };
    let compose = |doc_part: &str, part: u32, parts: u32| {
        compose_turn_objective(&TurnTrigger::CarryOver {
            imported_by: sender.clone(),
            document: doc_part.to_owned(),
            part,
            parts,
        })
    };
    // A progress that does not fit this document resends it whole rather than skip any.
    let start = usize::try_from(done.bytes)
        .ok()
        .filter(|&at| at < document.len() && document.is_char_boundary(at))
        .unwrap_or(0);
    let done = if start == 0 {
        CarryoverProgress::default()
    } else {
        done
    };
    // Size parts from the carry-over frame overhead only (with room for long part numbers and
    // framing), never subtracting `objective.len()`.
    let frame_overhead = compose("", u32::MAX, u32::MAX)
        .len()
        .max(compose("", u32::MAX - 1, u32::MAX).len())
        + 1024;
    let max = max_opening_bytes.map_or(usize::MAX, |max| max.saturating_sub(frame_overhead));
    let pieces = split_document(&document[start..], max);
    if pieces.is_empty() {
        return None;
    }
    let total_parts = done.parts + pieces.len() as u32;
    let mut bytes = done.bytes;
    let has_launch_turn = !objective.is_empty() || !attachment_ids.is_empty();
    let mut folded_launch_turn = false;
    let parts = pieces
        .into_iter()
        .zip(done.parts + 1..)
        .map(|(piece, part)| {
            bytes += piece.len() as u64;
            let last = part == total_parts;
            let base_text = compose(piece, part, total_parts);
            let fits_launch = last
                && has_launch_turn
                && max_opening_bytes.is_none_or(|limit| {
                    let sep_and_obj = if objective.is_empty() {
                        0
                    } else {
                        2 + objective.len()
                    };
                    base_text.len().saturating_add(sep_and_obj) <= limit
                });
            if fits_launch {
                folded_launch_turn = true;
                let text = if objective.is_empty() {
                    base_text
                } else {
                    format!("{base_text}\n\n{objective}")
                };
                CarryoverPart {
                    text,
                    objective: objective.to_owned(),
                    attachment_ids: attachment_ids.to_vec(),
                    task_id: task_ref.map(str::to_owned),
                    progress: CarryoverProgress { parts: part, bytes },
                    last,
                }
            } else {
                CarryoverPart {
                    text: base_text,
                    objective: String::new(),
                    attachment_ids: Vec::new(),
                    task_id: (last && !has_launch_turn)
                        .then(|| task_ref.map(str::to_owned))
                        .flatten(),
                    progress: CarryoverProgress { parts: part, bytes },
                    last,
                }
            }
        })
        .collect::<std::collections::VecDeque<_>>();
    Some((CarryoverDelivery { digest, parts }, folded_launch_turn))
}
