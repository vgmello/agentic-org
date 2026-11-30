use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use curve25519_dalek::edwards::CompressedEdwardsY;
use ed25519_dalek::{Signature as Ed25519Signature, VerifyingKey};
use org_cloud_proto::{
    decode_json, DeviceStartRequest, EndpointId, ParRequest, RotateRequest,
    MAX_SIGNATURE_SKEW_SECONDS, MAX_UNIX_SECONDS, REGISTRATION_PROOF_DOMAIN, ROUTES_JSON,
};
use regex_lite::Regex;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::LazyLock;

static JSON_MEDIA_TYPE: LazyLock<Regex> = LazyLock::new(|| {
    let token = r"[!#$%&'*+.^_`|~0-9a-z-]+";
    // The vectors represent decoded header strings, including UTF-8 obs-text.
    let quoted = r#""(?:[\t\x20-\x21\x23-\x5b\x5d-\x7e\u{80}-\u{10ffff}]|\\[\t\x20-\x7e\u{80}-\u{10ffff}])*""#;
    Regex::new(&format!(
        r"(?i)\A[ \t]*application/json[ \t]*(?:;[ \t]*(?:{token}=(?:{token}|{quoted})[ \t]*)?)*\z"
    ))
    .expect("valid RFC 9110 media type expression")
});

fn hex(bytes: &str) -> Vec<u8> {
    assert_eq!(bytes.len() % 2, 0);
    (0..bytes.len())
        .step_by(2)
        .map(|offset| u8::from_str_radix(&bytes[offset..offset + 2], 16).unwrap())
        .collect()
}

fn canonical_strong_point(bytes: &[u8; 32]) -> bool {
    CompressedEdwardsY(*bytes)
        .decompress()
        .is_some_and(|point| !point.is_small_order() && point.compress().as_bytes() == bytes)
}

fn verifies_endpoint_signature(key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    let Ok(key): Result<&[u8; 32], _> = key.try_into() else {
        return false;
    };
    let Ok(signature) = Ed25519Signature::from_slice(signature) else {
        return false;
    };
    canonical_strong_point(key)
        && VerifyingKey::from_bytes(key)
            .is_ok_and(|key| key.verify_strict(message, &signature).is_ok())
}

#[test]
fn public_key_encoding_must_be_canonical_and_non_small_order() {
    use curve25519_dalek::constants::ED25519_BASEPOINT_COMPRESSED;

    assert!(canonical_strong_point(
        ED25519_BASEPOINT_COMPRESSED.as_bytes()
    ));
    assert!(!canonical_strong_point(&[0; 32]));
    assert!(!canonical_strong_point(&[255; 32]));
}

#[derive(Deserialize)]
struct ProofVectors {
    version: u8,
    domain: String,
    vectors: Vec<EndpointProofVector>,
}

#[derive(Deserialize)]
struct EndpointProofVector {
    name: String,
    current_hq_endpoint_id: String,
    history: Vec<String>,
    proof_hq_endpoint_id: String,
    path_endpoint_id: String,
    kind: String,
    message_hex: String,
    signature_hex: String,
    valid_signature: bool,
    accepted: bool,
}

#[test]
fn endpoint_proof_signature_and_link_history_are_both_required() {
    let examples: ProofVectors =
        serde_json::from_str(include_str!("../test-vectors/v1/registration-proofs.json")).unwrap();
    assert_eq!(examples.version, 1);
    assert_eq!(examples.domain.as_bytes(), REGISTRATION_PROOF_DOMAIN);
    for example in examples.vectors {
        let hq = hex(&example.proof_hq_endpoint_id);
        let path = hex(&example.path_endpoint_id);
        assert_eq!((hq.len(), path.len()), (32, 32));
        let kind = match example.kind.as_str() {
            "office" => [1],
            "enrollment" => [2],
            _ => panic!("unknown endpoint kind"),
        };
        let bytes = [REGISTRATION_PROOF_DOMAIN, &hq, &path, &kind].concat();
        assert_eq!(bytes, hex(&example.message_hex), "{}", example.name);
        let signature = hex(&example.signature_hex);
        let verified = verifies_endpoint_signature(&path, &bytes, &signature);
        assert_eq!(verified, example.valid_signature, "{}", example.name);
        assert!(example.history.contains(&example.current_hq_endpoint_id));
        assert_eq!(
            verified && example.history.contains(&example.proof_hq_endpoint_id),
            example.accepted,
            "{}",
            example.name,
        );
    }
}

#[derive(Deserialize)]
struct HttpVectors {
    origin: String,
    version: u8,
    vectors: Vec<HttpVector>,
}

#[derive(Deserialize)]
struct HttpVector {
    name: String,
    verification_time: u64,
    claim_time: Option<u64>,
    clock_floor: Option<u64>,
    #[serde(default)]
    claimed_nonces: Vec<Nonce>,
    method: String,
    target_uri: String,
    body_utf8: String,
    headers: Vec<(String, String)>,
    signatures: Vec<Signature>,
    expected: String,
}

#[derive(Deserialize)]
struct Nonce {
    keyid: String,
    nonce: String,
}

#[derive(Deserialize)]
struct Signature {
    label: String,
    keyid: String,
    created: u64,
    nonce: String,
    base_utf8: String,
}

impl HttpVector {
    fn header(&self, name: &str) -> Option<String> {
        let values: Vec<&str> = self
            .headers
            .iter()
            .filter_map(|(header, value)| {
                header.eq_ignore_ascii_case(name).then_some(value.as_str())
            })
            .collect();
        (!values.is_empty()).then(|| values.join(", "))
    }
}

impl Signature {
    fn parameters(&self, components: &str) -> String {
        format!(
            "{components};alg=\"ed25519\";keyid=\"{}\";created={};nonce=\"{}\"",
            self.keyid, self.created, self.nonce,
        )
    }
}

// For these fixed-profile vectors the fields contain no commas inside members.
// Use keyed comparisons so field coalescing and label order do not affect a signature.
fn dictionary(field: Option<String>) -> Result<BTreeMap<String, String>, &'static str> {
    let field = field.ok_or("invalid_signature")?;
    let mut members = BTreeMap::new();
    for member in field.split(',') {
        let (label, value) = member.trim().split_once('=').ok_or("invalid_signature")?;
        if members.insert(label.to_owned(), value.to_owned()).is_some() {
            return Err("invalid_signature");
        }
    }
    Ok(members)
}

fn canonical_signature_input(input: &str) -> Option<String> {
    let (components, parameters) = input.strip_prefix('(')?.split_once(')')?;
    let components = components
        .split(' ')
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut canonical = format!("({components})");
    for parameter in parameters.strip_prefix(';')?.split(';') {
        let (key, value) = parameter.trim_start_matches(' ').split_once('=')?;
        canonical.push(';');
        canonical.push_str(key);
        canonical.push('=');
        if key == "created" {
            if value.len() > 15 || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            canonical.push_str(&value.parse::<u64>().ok()?.to_string());
        } else {
            canonical.push_str(value);
        }
    }
    Some(canonical)
}

fn expects_body(routes: &Value, method: &str, path: &str) -> Result<bool, &'static str> {
    let route = routes["operations"]
        .as_object()
        .unwrap()
        .values()
        .find(|route| {
            if route["method"] != method || route["auth"] == "browser_session" {
                return false;
            }
            let listed = route["path"].as_str().unwrap();
            if let Some(prefix) = listed.strip_suffix("{endpoint_id}") {
                path.strip_prefix(prefix)
                    .is_some_and(|id| EndpointId::try_from(id.to_owned()).is_ok())
            } else {
                path == listed
            }
        });
    route
        .map(|route| !route["request"]["body"].is_null())
        .ok_or("invalid_request")
}

fn check_http(vector: &HttpVector, origin: &str, routes: &Value) -> Result<(), &'static str> {
    let path = vector
        .target_uri
        .strip_prefix(origin)
        .filter(|path| path.starts_with('/'))
        .ok_or("invalid_request")?;
    let has_body = expects_body(routes, &vector.method, path)?;
    if !has_body && !vector.body_utf8.is_empty() {
        return Err("invalid_request");
    }
    if has_body
        && !vector
            .header("Content-Type")
            .is_some_and(|value| JSON_MEDIA_TYPE.is_match(&value))
    {
        return Err("invalid_request");
    }

    let components = if has_body {
        r#"("@method" "@target-uri" "content-digest")"#
    } else {
        r#"("@method" "@target-uri")"#
    };
    let mut base = format!(
        "\"@method\": {}\n\"@target-uri\": {}",
        vector.method, vector.target_uri,
    );
    let received_digest = vector.header("Content-Digest");
    if has_body {
        let digest = STANDARD.encode(Sha256::digest(vector.body_utf8.as_bytes()));
        let field = format!("sha-256=:{digest}:");
        if received_digest.as_deref() != Some(field.as_str()) {
            return Err("invalid_content_digest");
        }
        base.push_str(&format!("\n\"content-digest\": {field}"));
    } else if received_digest.is_some() {
        return Err("invalid_request");
    }

    let rotation = path == "/v1/hq/rotate";
    let labels: &[&str] = if rotation { &["old", "new"] } else { &["hq"] };
    let actual: Vec<&str> = vector.signatures.iter().map(|s| s.label.as_str()).collect();
    if actual != labels {
        return Err("invalid_signature");
    }
    let expected_input: BTreeMap<_, _> = vector
        .signatures
        .iter()
        .map(|entry| (entry.label.clone(), entry.parameters(components)))
        .collect();
    let input = dictionary(vector.header("Signature-Input"))?;
    if input.len() != expected_input.len()
        || !expected_input.iter().all(|(label, expected)| {
            input
                .get(label)
                .and_then(|received| canonical_signature_input(received))
                .as_ref()
                == Some(expected)
        })
    {
        return Err("invalid_signature");
    }
    let signatures = dictionary(vector.header("Signature"))?;
    if signatures.len() != labels.len() {
        return Err("invalid_signature");
    }

    for input in &vector.signatures {
        let bytes = signatures
            .get(&input.label)
            .and_then(|value| value.strip_prefix(':'))
            .and_then(|value| value.strip_suffix(':'))
            .ok_or("invalid_signature")?;
        let signature = STANDARD.decode(bytes).map_err(|_| "invalid_signature")?;
        let nonce = URL_SAFE_NO_PAD
            .decode(&input.nonce)
            .map_err(|_| "invalid_signature")?;
        if nonce.len() != 16 {
            return Err("invalid_signature");
        }
        let endpoint =
            EndpointId::try_from(input.keyid.clone()).map_err(|_| "invalid_signature")?;
        let reconstructed = format!(
            "{base}\n\"@signature-params\": {}",
            input.parameters(components),
        );
        if !verifies_endpoint_signature(&hex(endpoint.get()), reconstructed.as_bytes(), &signature)
        {
            return Err("invalid_signature");
        }
        assert_eq!(reconstructed, input.base_utf8);
    }

    let signer = &vector.signatures[0];
    let body = vector.body_utf8.as_bytes();
    let starting_key = match path {
        "/v1/link/par" => Some(
            decode_json::<ParRequest>(body)
                .map_err(|_| "invalid_request")?
                .hq_endpoint_id,
        ),
        "/v1/link/device" => Some(
            decode_json::<DeviceStartRequest>(body)
                .map_err(|_| "invalid_request")?
                .hq_endpoint_id,
        ),
        _ => None,
    };
    if starting_key.is_some_and(|key| *key.get() != signer.keyid) {
        return Err("invalid_signature");
    }
    if rotation {
        let other = &vector.signatures[1];
        let body: RotateRequest =
            decode_json(vector.body_utf8.as_bytes()).map_err(|_| "invalid_request")?;
        if signer.keyid == other.keyid
            || other.keyid != *body.new_hq_endpoint_id.get()
            || signer.nonce != other.nonce
            || signer.created != other.created
        {
            return Err("invalid_signature");
        }
    }

    let time = vector
        .verification_time
        .max(vector.clock_floor.unwrap_or_default());
    if time.abs_diff(signer.created) > MAX_SIGNATURE_SKEW_SECONDS {
        return Err("clock_skew");
    }
    let claim_time = time.max(vector.claim_time.unwrap_or(time));
    if claim_time.abs_diff(signer.created) > MAX_SIGNATURE_SKEW_SECONDS {
        return Err("clock_skew");
    }
    if signer
        .created
        .checked_add(MAX_SIGNATURE_SKEW_SECONDS + 1)
        .is_none_or(|expiry| expiry > MAX_UNIX_SECONDS)
    {
        return Err("unavailable");
    }
    if vector
        .claimed_nonces
        .iter()
        .any(|claim| claim.keyid == signer.keyid && claim.nonce == signer.nonce)
    {
        return Err("replayed_nonce");
    }
    Ok(())
}

#[test]
fn reconstructs_http_signature_bytes_and_checks_verdicts() {
    let examples: HttpVectors =
        serde_json::from_str(include_str!("../test-vectors/v1/http-signatures.json")).unwrap();
    assert_eq!(examples.version, 1);
    let routes: Value = serde_json::from_str(ROUTES_JSON).unwrap();
    for example in examples.vectors {
        let result = check_http(&example, &examples.origin, &routes);
        assert_eq!(
            result.err().unwrap_or("accepted"),
            example.expected,
            "{}",
            example.name
        );
    }
}
