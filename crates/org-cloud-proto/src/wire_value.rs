use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;

pub const JSON_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
pub const MAX_UNIX_SECONDS: u64 = JSON_SAFE_INTEGER / 1_000;

/// A primitive did not meet a named wire constraint. This error contains no input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidWireValue(pub(crate) &'static str);

impl fmt::Display for InvalidWireValue {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "invalid {}", self.0)
    }
}

impl std::error::Error for InvalidWireValue {}

macro_rules! wire_value {
    ($name:ident, $base:ty, $serde_base:literal, $description:literal, $validate:expr) => {
        #[doc = $description]
        #[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(try_from = $serde_base)]
        pub struct $name($base);

        impl $name {
            pub fn get(&self) -> &$base {
                &self.0
            }
        }

        impl TryFrom<$base> for $name {
            type Error = InvalidWireValue;

            fn try_from(value: $base) -> Result<Self, Self::Error> {
                if ($validate)(&value) {
                    Ok(Self(value))
                } else {
                    Err(InvalidWireValue($description))
                }
            }
        }
    };
}

fn lowercase_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn account_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                lowercase_hex(byte)
            }
        })
}

fn base64url(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

fn canonical_base64url(value: &str, length: usize, endings: &[u8]) -> bool {
    value.len() == length
        && value.bytes().all(base64url)
        && value
            .as_bytes()
            .last()
            .is_some_and(|last| endings.contains(last))
}

fn printable_ascii(value: &str) -> bool {
    value.bytes().all(|byte| (b'!'..=b'~').contains(&byte))
}

fn valid_authority(value: &str) -> bool {
    !value.is_empty() && printable_ascii(value) && !value.contains(['@', '/', '?', '#'])
}

fn redirect_uri(value: &str) -> bool {
    value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
        .and_then(|target| target.strip_suffix("/cloud-link/callback"))
        .is_some_and(valid_authority)
}

fn https_url(value: &str) -> bool {
    value.strip_prefix("https://").is_some_and(|target| {
        let authority = target.split(['/', '?', '#']).next().unwrap_or_default();
        printable_ascii(target) && valid_authority(authority)
    })
}

wire_value!(
    EndpointId,
    String,
    "String",
    "endpoint ID",
    |value: &str| { value.len() == 64 && value.bytes().all(lowercase_hex) }
);
wire_value!(AccountId, String, "String", "account ID", account_id);
wire_value!(Text, String, "String", "nonempty text", |value: &str| {
    !value.is_empty()
});
wire_value!(ErrorCode, String, "String", "error code", |value: &str| {
    let mut bytes = value.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
});
wire_value!(RedirectUri, String, "String", "callback URI", redirect_uri);
wire_value!(HttpsUrl, String, "String", "HTTPS URL", https_url);
wire_value!(GrantId, String, "String", "grant ID", |value: &str| {
    canonical_base64url(value, 22, b"AQgw")
});
wire_value!(
    CodeChallenge,
    String,
    "String",
    "PKCE S256 challenge",
    |value: &str| { canonical_base64url(value, 43, b"AEIMQUYcgkosw048") }
);
wire_value!(
    CodeVerifier,
    String,
    "String",
    "PKCE verifier",
    |value: &str| {
        (43..=128).contains(&value.len())
            && value
                .bytes()
                .all(|byte| base64url(byte) || matches!(byte, b'.' | b'~'))
    }
);
wire_value!(
    ProofSignature,
    String,
    "String",
    "Ed25519 proof signature",
    |value: &str| canonical_base64url(value, 86, b"AQgw")
);
wire_value!(
    Timestamp,
    u64,
    "u64",
    "Unix timestamp",
    |value: &u64| *value <= MAX_UNIX_SECONDS
);
wire_value!(Seconds, u64, "u64", "duration", |value: &u64| *value
    <= JSON_SAFE_INTEGER);
wire_value!(
    PositiveSeconds,
    u64,
    "u64",
    "positive duration",
    |value: &u64| (1..=JSON_SAFE_INTEGER).contains(value)
);
wire_value!(
    ParLifetime,
    u64,
    "u64",
    "PAR lifetime",
    |value: &u64| *value == 300
);

pub(crate) fn present<'de, T, D>(deserializer: D) -> Result<Option<T>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    T::deserialize(deserializer).map(Some)
}
