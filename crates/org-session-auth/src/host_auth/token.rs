//! Vault-native OAuth credential parsing, serialization, validation, and expiry helpers
//! (`TASK-132`). Supports raw OAuth access tokens and structured JSON envelopes
//! (`access_token`/`accessToken`, optional `refresh_token`/`refreshToken`, optional
//! `expires_at_ms`/`expiresAt`, or a `{"claudeAiOauth": {...}}` wrapper).

use std::fmt;

use org_subscription_usage::{parse_oauth_envelope, validate_oauth_secret_token};
use serde::Serialize;
use zeroize::Zeroizing;

/// Upper bound on a vault-stored OAuth credential payload before parsing.
#[cfg(test)]
pub(crate) use org_subscription_usage::MAX_VAULT_OAUTH_CRED_BYTES;
/// Proactive refresh lead time before a vault OAuth access token expires (5 minutes).
pub(crate) const OAUTH_REFRESH_LEAD_MS: u64 = 5 * 60 * 1000;

/// Returns `true` when an OAuth token is expired or within [`OAUTH_REFRESH_LEAD_MS`] of expiry.
pub fn is_oauth_expiring(expires_at_ms: Option<u64>, now_ms: u64) -> bool {
    expires_at_ms.is_some_and(|exp| now_ms.saturating_add(OAUTH_REFRESH_LEAD_MS) >= exp)
}

/// Non-reversible 16-hex SHA-256 digest of `bytes`.
pub fn hex_short_sha256(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes);
    let mut out = String::with_capacity(16);
    for &b in &digest.as_ref()[..8] {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Non-reversible 16-hex SHA-256 fingerprint of an OAuth access token (never plaintext).
pub fn oauth_token_fingerprint(token: &str) -> String {
    hex_short_sha256(token.as_bytes())
}

/// Structured per-connection OAuth credential stored inside the office credential vault.
/// Secret fields are wrapped in [`Zeroizing`] and never formatted by [`fmt::Debug`].
#[derive(Clone)]
pub struct VaultOAuthCredential {
    pub access_token: Zeroizing<String>,
    pub refresh_token: Option<Zeroizing<String>>,
    pub expires_at_ms: Option<u64>,
}

impl fmt::Debug for VaultOAuthCredential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultOAuthCredential")
            .field("token_fp", &self.fingerprint())
            .field("has_refresh_token", &self.refresh_token.is_some())
            .field("expires_at_ms", &self.expires_at_ms)
            .finish()
    }
}

#[derive(Serialize)]
struct VaultOAuthEnvelopeWire<'a> {
    access_token: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    refresh_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expires_at_ms: Option<u64>,
}

impl VaultOAuthCredential {
    pub(crate) fn fingerprint(&self) -> String {
        oauth_token_fingerprint(self.access_token.as_str())
    }

    /// Encodes the credential as canonical flat JSON for `CredentialVault::store_wrapped`.
    pub(crate) fn to_vault_json(&self) -> Result<Zeroizing<Vec<u8>>, VaultAuthError> {
        let wire = VaultOAuthEnvelopeWire {
            access_token: self.access_token.as_str(),
            refresh_token: self.refresh_token.as_deref().map(String::as_str),
            expires_at_ms: self.expires_at_ms,
        };
        serde_json::to_vec(&wire)
            .map(Zeroizing::new)
            .map_err(|_| VaultAuthError::VaultPersistFailed)
    }

    pub(crate) fn validate(&self) -> Result<(), VaultAuthError> {
        validate_secret_token(self.access_token.as_str())?;
        if let Some(ref rt) = self.refresh_token {
            validate_secret_token(rt.as_str())?;
        }
        Ok(())
    }
}

/// Fail-closed errors raised when resolving, validating, or refreshing a vault OAuth credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultAuthError {
    MissingCredential,
    MalformedCredential(&'static str),
    ReauthRequired {
        reason: &'static str,
        detail: String,
    },
    VaultPersistFailed,
    VaultUnavailable(&'static str),
}

impl VaultAuthError {
    pub fn issue_code(&self) -> &'static str {
        match self {
            Self::MissingCredential => "vault_credential_missing",
            Self::MalformedCredential(_) => "vault_credential_malformed",
            Self::ReauthRequired { reason, .. } => reason,
            Self::VaultPersistFailed => "vault_oauth_persist_failed",
            Self::VaultUnavailable(_) => "vault_unavailable",
        }
    }

    pub fn actionable_message(&self, connection_key: &str) -> String {
        let guide = "Enroll or rotate this connection's vault credential via `agentic-org` provider connection enrollment.";
        match self {
            Self::MissingCredential => format!(
                "provider connection `{connection_key}` has no credential enrolled in the office vault. {guide}"
            ),
            Self::MalformedCredential(why) => format!(
                "provider connection `{connection_key}` has an invalid vault credential ({why}). {guide}"
            ),
            Self::ReauthRequired { detail, .. } => format!(
                "provider connection `{connection_key}` OAuth credential requires re-authentication ({detail}). {guide}"
            ),
            Self::VaultPersistFailed => format!(
                "provider connection `{connection_key}` refreshed OAuth credential could not be persisted to the office vault. {guide}"
            ),
            Self::VaultUnavailable(why) => format!(
                "provider connection `{connection_key}` vault credential is temporarily unavailable ({why})."
            ),
        }
    }
}

/// Parses a vault-unwrapped `subscription_cli` secret (raw token or JSON envelope).
pub fn parse_vault_oauth_credential(raw: &[u8]) -> Result<VaultOAuthCredential, VaultAuthError> {
    let parsed = parse_oauth_envelope(raw).map_err(VaultAuthError::MalformedCredential)?;
    Ok(VaultOAuthCredential {
        access_token: parsed.access_token,
        refresh_token: parsed.refresh_token,
        expires_at_ms: parsed.expires_at_ms,
    })
}

/// Extracts vault secret values (raw payload plus parsed OAuth tokens and nested JSON secret
/// fields) for transcript and reply redaction.
pub fn collect_vault_redaction_secrets(raw: &[u8], out: &mut Vec<Zeroizing<String>>) {
    let Ok(trimmed) = std::str::from_utf8(raw).map(str::trim) else {
        return;
    };
    if trimmed.is_empty() {
        return;
    }
    push_unique_secret(out, trimmed);
    if let Ok(cred) = parse_vault_oauth_credential(raw) {
        push_unique_secret(out, cred.access_token.as_str());
        if let Some(rt) = cred.refresh_token {
            push_unique_secret(out, rt.as_str());
        }
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
        collect_json_secret_fields(&val, 0, out);
    }
}

fn push_unique_secret(out: &mut Vec<Zeroizing<String>>, candidate: &str) {
    let trimmed = candidate.trim();
    if trimmed.is_empty() || out.iter().any(|existing| existing.as_str() == trimmed) {
        return;
    }
    out.push(Zeroizing::new(trimmed.to_owned()));
}

fn collect_json_secret_fields(
    value: &serde_json::Value,
    depth: usize,
    out: &mut Vec<Zeroizing<String>>,
) {
    if depth >= 6 {
        return;
    }
    match value {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                let lower = k.to_ascii_lowercase();
                let is_secret_key = matches!(
                    lower.as_str(),
                    "access_token"
                        | "accesstoken"
                        | "refresh_token"
                        | "refreshtoken"
                        | "id_token"
                        | "idtoken"
                        | "token"
                        | "oauth_token"
                        | "oauthtoken"
                        | "api_key"
                        | "apikey"
                        | "client_secret"
                        | "clientsecret"
                );
                if is_secret_key {
                    if let Some(s) = v.as_str() {
                        push_unique_secret(out, s);
                        continue;
                    }
                }
                collect_json_secret_fields(v, depth + 1, out);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items.iter().take(16) {
                collect_json_secret_fields(item, depth + 1, out);
            }
        }
        _ => {}
    }
}

fn validate_secret_token(token: &str) -> Result<(), VaultAuthError> {
    validate_oauth_secret_token(token).map_err(VaultAuthError::MalformedCredential)
}
