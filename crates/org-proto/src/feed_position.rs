//! Feed positions shared by the messaging-related protocol modules.

use serde::{Deserialize, Serialize};

/// A position in the office's in-memory messaging feed. `incarnation` changes on every office
/// start, so a position from an earlier start is never mistaken for a current one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagingPosition {
    pub incarnation: String,
    pub seq: u64,
}
