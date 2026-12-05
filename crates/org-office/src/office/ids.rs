//! The office's one entity-ID minter: clients send an idempotency key, the office mints the ID.

use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering};

use org_store::{Id, Sha256};

use super::Office;

static UUID_SEQ: AtomicU64 = AtomicU64::new(1);

impl Office {
    /// Mints a canonical lowercase RFC 9562 UUIDv7 from monotonic ms, a counter and an office hash.
    pub fn mint_id(&self) -> Id {
        let now_ms = self.monotonic_now_ms();
        let seq = UUID_SEQ.fetch_add(1, Ordering::Relaxed);
        let seed = format!("{}:{now_ms}:{seq}", self.info.office_id);
        let hash = Sha256::of(seed.as_bytes());
        let mut bytes = [0u8; 16];
        bytes[0..6].copy_from_slice(&now_ms.to_be_bytes()[2..8]);
        // 12-bit monotonic sequence in the version-7 field.
        bytes[6] = 0x70 | (((seq >> 8) & 0x0f) as u8);
        bytes[7] = (seq & 0xff) as u8;
        bytes[8..16].copy_from_slice(&hash.as_bytes()[0..8]);
        bytes[8] = (bytes[8] & 0x3f) | 0x80;
        let mut text = String::with_capacity(36);
        for (idx, byte) in bytes.iter().enumerate() {
            if matches!(idx, 4 | 6 | 8 | 10) {
                text.push('-');
            }
            let _ = write!(text, "{byte:02x}");
        }
        Id::parse(&text).expect("a UUID is one safe path component")
    }
}
