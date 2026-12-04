//! Pluggable TLS certificate provider seam and self-certifying Ed25519 machine ID helpers
//! (`ADR-0047` §2.7, §3).
//!
//! Keeps `crates/org-local-ingress` free of `rustls` and `tokio`: providers return zeroizing PEM
//! strings + metadata, and fast cached loads are separated from off-Tokio renewal.

use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

/// Lowercase RFC 4648 base32 alphabet (`a-z`, `2-7`).
const BASE32_LOWER: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

/// Length in characters of a self-certifying `machine_id` (10 bytes = 80 bits -> 16 base32 chars).
pub const MACHINE_ID_LEN: usize = 16;

/// Leaf certificate chain + zeroizing private key PEM returned by a [`TlsCertProvider`].
pub struct CertifiedKeyPem {
    pub chain_pem: String,
    pub key_pem: Zeroizing<String>,
    pub not_after_unix: i64,
    pub spki_sha256: String,
}

/// Pluggable TLS certificate & domain provider consumed by `org-local-router`.
///
/// - v1 implements `LocalCaProvider` (`agentic-org.internal`, OS-credential-stored Local Root CA).
/// - v2 will implement `CloudAcmeProvider` (`<machine-id>.local.agenticorghq.com`, Let's Encrypt
///   DNS-01 via stateless Cloudflare Worker) without changing the router, HQs, or `routes/`.
pub trait TlsCertProvider: Send + Sync {
    /// Machine apex domain served by the router (e.g. `"agentic-org.internal"`).
    fn base_domain(&self) -> &str;

    /// Whether the router must run its embedded RFC 1035 DNS responder for `base_domain()`.
    fn requires_local_dns(&self) -> bool;

    /// Whether the OS trust store requires trusting a machine Local Root CA.
    fn requires_os_ca_trust(&self) -> bool;

    /// Fast, non-blocking load of the currently cached certificate chain and OS-stored leaf key.
    fn load_cached(&self) -> Result<CertifiedKeyPem, String>;

    /// Potentially slow certificate renewal (local CA re-sign in v1; network ACME DNS-01 in v2).
    /// Always called on a dedicated background thread, NEVER on Tokio worker threads.
    /// Returns `Ok(Some(new_bundle))` when renewed, or `Ok(None)` when still fresh.
    fn renew_if_due(&self) -> Result<Option<CertifiedKeyPem>, String>;
}

/// Derives a 16-character self-certifying lowercase base32 `machine_id` (`^[a-z2-7]{16}$`,
/// 80 bits of entropy) from an Ed25519 public key byte slice: `base32_lower(SHA-256(pubkey)[0..10])`.
pub fn machine_id_from_ed25519_pubkey(pubkey_bytes: &[u8]) -> String {
    let digest = Sha256::digest(pubkey_bytes);
    encode_base32_10_bytes(&digest[..10])
}

/// Generates a new Ed25519 PKCS#8 private key (zeroizing bytes) and its derived self-certifying
/// 16-char `machine_id`.
pub fn generate_ed25519_machine_identity() -> Result<(Zeroizing<Vec<u8>>, String), String> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| "failed to generate Ed25519 machine identity".to_owned())?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|_| "failed to parse generated Ed25519 machine identity".to_owned())?;
    let machine_id = machine_id_from_ed25519_pubkey(pair.public_key().as_ref());
    Ok((Zeroizing::new(pkcs8.as_ref().to_vec()), machine_id))
}

/// Derives the `machine_id` from an existing Ed25519 PKCS#8 private key.
pub fn machine_id_from_pkcs8(pkcs8_bytes: &[u8]) -> Result<String, String> {
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8_bytes)
        .map_err(|_| "invalid Ed25519 machine identity key".to_owned())?;
    Ok(machine_id_from_ed25519_pubkey(pair.public_key().as_ref()))
}

/// Returns `true` iff `id` matches `^[a-z2-7]{16}$`.
pub fn is_valid_machine_id(id: &str) -> bool {
    id.len() == MACHINE_ID_LEN && id.bytes().all(|b| BASE32_LOWER.contains(&b))
}

fn encode_base32_10_bytes(bytes: &[u8]) -> String {
    debug_assert_eq!(bytes.len(), 10);
    let mut out = String::with_capacity(MACHINE_ID_LEN);
    // Two 5-byte (40-bit) blocks -> 8 base32 chars each = 16 chars exact, no padding.
    for chunk in bytes.as_chunks::<5>().0 {
        let mut bits: u64 = 0;
        for &b in chunk {
            bits = (bits << 8) | u64::from(b);
        }
        for shift in (0..8).rev() {
            let idx = ((bits >> (shift * 5)) & 0x1f) as usize;
            out.push(BASE32_LOWER[idx] as char);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_certifying_machine_id_is_deterministic_16_char_base32() {
        let (pkcs8, id) = generate_ed25519_machine_identity().unwrap();
        assert!(is_valid_machine_id(&id), "invalid machine_id: {id}");
        assert_eq!(machine_id_from_pkcs8(&pkcs8).unwrap(), id);

        let (_, id2) = generate_ed25519_machine_identity().unwrap();
        assert_ne!(id, id2);
        assert!(!is_valid_machine_id("UPPERCASE2345672"));
        assert!(!is_valid_machine_id("short"));
        assert!(!is_valid_machine_id("has0189invalid!!"));
    }
}
