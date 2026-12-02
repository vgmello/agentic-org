//! Organization replay positions are directory generations, never journal ordinals.
//! The adapter derives its index from these same durable receipts on write and rebuild.

use org_store::{Outcome, Receipt, MAX_POSITION};

/// Maximum events hydrated by one organization replay read. Adapters permit one extra
/// receipt so a duplicate position at the page boundary is detected before delivery.
pub const MAX_REPLAY_PAGE: usize = 256;

/// A valid read of history that cannot safely continue from the supplied cursor.
/// Kept distinct from storage errors so every delivery adapter can request resnapshot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayRequired;

/// Resume evidence from the same projection snapshot as the requested page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReplayState {
    pub head: u64,
    /// Positions below this boundary need a new organization snapshot.
    pub floor: u64,
    /// Creation occupies generation one but is not emitted as an organization change.
    pub has_creation: bool,
}

/// The organization generation a completed organization receipt records, which is its
/// replay position. Every organization operation records the generation it allocates; a
/// receipt without a valid one is not indexed, and the generation it would have occupied
/// is a gap that requires a fresh snapshot. A journal ordinal never stands in for it,
/// because other streams also allocate journal entries.
pub fn receipt_generation(receipt: &Receipt) -> Option<u64> {
    if receipt.outcome != Outcome::Completed || !receipt.kind.starts_with("organization.") {
        return None;
    }
    let reply: serde_json::Value = serde_json::from_slice(&receipt.reply).ok()?;
    reply
        .get("generation")?
        .as_u64()
        .filter(|generation| (1..=MAX_POSITION).contains(generation))
}
