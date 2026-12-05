//! Engine-independent host authentication domain contracts and rules:
//! - [`accounts`] — checked account identities, NFC/case-fold login keys, password rules,
//!   Argon2id verifier value type, and [`accounts::store::AccountStore`] throttle rules;
//! - [`links`] — instance-bound, digest-only one-time registration and set-password links
//!   ([`links::OneTimeLinks`]);
//! - [`sessions`] — digest-only browser session records, origin binding, and idle lifetime
//!   rules ([`sessions::BrowserSessions`]).

#![forbid(unsafe_code)]

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

pub mod accounts;
pub mod links;
pub mod sessions;

/// Canonical lowercase UUIDv7 text for accounts, links, and browser sessions.
pub fn uuid_v7() -> io::Result<String> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| io::Error::other("clock unavailable"))?
        .as_millis();
    if ms > 0xffff_ffff_ffff {
        return Err(io::Error::other("UUID clock exhausted"));
    }
    let mut bytes = [0u8; 16];
    org_platform::confinement::fill_entropy(&mut bytes)?;
    bytes[..6].copy_from_slice(&(ms as u64).to_be_bytes()[2..]);
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let h: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    ))
}
