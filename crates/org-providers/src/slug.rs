//! Pure provider connection slug and secret-shape validation (`TASK-460`).
//!
//! Secret-shape detection runs BEFORE format checks so pasted credentials always receive an
//! explicit credential-in-slug/field refusal pointing to the encrypted host vault, and static
//! error messages never echo the rejected input.

/// Minimum byte length of a provider connection slug (`^[a-z0-9][a-z0-9-]{1,47}$`).
pub const MIN_CONNECTION_SLUG_LEN: usize = 2;
/// Maximum byte length of a provider connection slug (`^[a-z0-9][a-z0-9-]{1,47}$`).
pub const MAX_CONNECTION_SLUG_LEN: usize = 48;

/// Static refusal message when a secret-shaped value is placed in a connection slug.
pub const CREDENTIAL_IN_SLUG_MESSAGE: &str = "connection slug looks like a credential or API token; store credentials in the encrypted host vault, not the connection slug";

/// Static refusal message when a secret-shaped value is placed in a non-secret connection field.
pub const CREDENTIAL_IN_FIELD_MESSAGE: &str = "value looks like a credential or API token; store credentials in the encrypted host vault, not in connection metadata";

/// Static refusal message when a connection slug violates `^[a-z0-9][a-z0-9-]{1,47}$`.
pub const INVALID_CONNECTION_SLUG_MESSAGE: &str = "connection slug must be 2 to 48 lowercase letters, digits, or hyphens, starting with a letter or digit";

/// Reason a provider connection slug was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionSlugError {
    /// Input starts with a known credential/token prefix (`sk-`, `ghp_`, `AIza`, `xox`, `Bearer `).
    LooksLikeSecret,
    /// Input does not match `^[a-z0-9][a-z0-9-]{1,47}$`.
    InvalidFormat,
}

impl ConnectionSlugError {
    /// Static user-facing refusal message that never echoes the rejected value.
    pub const fn message(self) -> &'static str {
        match self {
            Self::LooksLikeSecret => CREDENTIAL_IN_SLUG_MESSAGE,
            Self::InvalidFormat => INVALID_CONNECTION_SLUG_MESSAGE,
        }
    }
}

/// Returns `true` when `raw` (ignoring leading whitespace) starts with a known credential or
/// bearer-token prefix: `sk-`, `ghp_`, `AIza`, `xox`, or ASCII case-insensitive `Bearer `
/// (followed by ASCII whitespace).
pub fn looks_like_secret(raw: &str) -> bool {
    let trimmed = raw.trim_start();
    if trimmed.starts_with("sk-")
        || trimmed.starts_with("ghp_")
        || trimmed.starts_with("AIza")
        || trimmed.starts_with("xox")
    {
        return true;
    }
    let bytes = trimmed.as_bytes();
    bytes
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"bearer"))
        && bytes.get(6).is_some_and(u8::is_ascii_whitespace)
}

/// Validates a provider connection slug (`key`): rejects secret-shaped strings BEFORE format
/// checks, then enforces `^[a-z0-9][a-z0-9-]{1,47}$`.
pub fn validate_connection_slug(raw: &str) -> Result<(), ConnectionSlugError> {
    if looks_like_secret(raw) {
        return Err(ConnectionSlugError::LooksLikeSecret);
    }
    let bytes = raw.as_bytes();
    if !(MIN_CONNECTION_SLUG_LEN..=MAX_CONNECTION_SLUG_LEN).contains(&bytes.len()) {
        return Err(ConnectionSlugError::InvalidFormat);
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return Err(ConnectionSlugError::InvalidFormat);
    }
    if bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
    {
        Ok(())
    } else {
        Err(ConnectionSlugError::InvalidFormat)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_all_secret_prefixes_before_format_check_without_echoing_secret() {
        let secret_samples = [
            "sk-ant-api03-secretvalue1234567890",
            "sk-proj-abc123",
            "  sk-trimmed-secret-999  ",
            "ghp_GitHubPersonalToken1234567890",
            "\tghp_trimmedtoken",
            "AIzaSyDummyGoogleApiKey1234567890",
            "  AIzaSyLeadingSpace123",
            "xoxb-1234567890-slack-token",
            "xoxp-user-token-9999",
            "  xoxa-leading-space",
            "Bearer eyJhbGciOiJIUzI1NiJ9.secret",
            "bearer lowercase-token-value",
            "BEARER UPPERCASE-TOKEN-VALUE",
            "  bEaReR mixed-case-token  ",
            "Bearer\ttab-separated-token",
            "Bearer ",
            "sk-short",
        ];

        for sample in secret_samples {
            assert!(
                looks_like_secret(sample),
                "expected looks_like_secret({sample:?}) == true"
            );
            let err =
                validate_connection_slug(sample).expect_err("secret-shaped slug must be rejected");
            assert_eq!(
                err,
                ConnectionSlugError::LooksLikeSecret,
                "secret {sample:?} must trigger LooksLikeSecret before InvalidFormat"
            );
            let msg = err.message();
            assert!(
                msg.contains("encrypted host vault"),
                "message should direct user to encrypted host vault: {msg}"
            );
            let trimmed = sample.trim();
            if !trimmed.is_empty() {
                assert!(
                    !msg.contains(trimmed),
                    "error message must never echo secret input {trimmed:?}: {msg}"
                );
            }
            for token_fragment in ["sk-", "ghp_", "AIza", "xox", "Bearer", "secret", "eyJ"] {
                assert!(
                    !msg.contains(token_fragment),
                    "error message must not echo token fragment {token_fragment:?}: {msg}"
                );
            }
        }
    }

    #[test]
    fn accepts_valid_slugs_including_length_boundaries_and_non_secret_near_matches() {
        let len_2 = "a1";
        let len_48 = "a".repeat(48);
        let valid = [
            len_2,
            "ab",
            "00",
            "a-",
            "claude-prod",
            "openai-team-2",
            "01-primary-pool",
            "bearer-prod",
            "bearer",
            "desk-prod",
            "sk1-prod",
            "ghp-prod",
            "aiza-prod",
            "xoy-prod",
            len_48.as_str(),
        ];

        for slug in valid {
            assert!(
                !looks_like_secret(slug),
                "expected looks_like_secret({slug:?}) == false"
            );
            assert_eq!(
                validate_connection_slug(slug),
                Ok(()),
                "expected valid slug: {slug:?}"
            );
        }
    }

    #[test]
    fn rejects_invalid_slug_lengths_and_characters() {
        let len_49 = "a".repeat(49);
        let invalid = [
            "",
            "a",
            "0",
            "-",
            "-claude",
            "-a",
            "Claude",
            "claude-Prod",
            "claude_prod",
            "claude prod",
            " claude-prod",
            "claude-prod ",
            "claude\nprod",
            "claude.prod",
            "claude/prod",
            "claudé",
            len_49.as_str(),
        ];

        for bad in invalid {
            assert!(
                !looks_like_secret(bad),
                "expected looks_like_secret({bad:?}) == false"
            );
            assert_eq!(
                validate_connection_slug(bad),
                Err(ConnectionSlugError::InvalidFormat),
                "expected InvalidFormat for {bad:?}"
            );
        }
    }

    #[test]
    fn allows_normal_display_names_through_looks_like_secret() {
        for normal in [
            "Claude Team",
            "OpenAI Production (HQ)",
            "Google Gemini Subscription",
            "Desk Team",
            "team@example.com",
            "sub:claude-prod",
            "Bearer-Style Pool",
        ] {
            assert!(
                !looks_like_secret(normal),
                "normal display name {normal:?} should not be flagged as secret"
            );
        }
    }
}
