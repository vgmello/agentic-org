use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use org_cloud_proto::{
    decode_json, RotateRequest, MAX_SIGNATURE_SKEW_SECONDS, REGISTRATION_PROOF_DOMAIN,
};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use sha2::{Digest, Sha256};

fn hex(bytes: &str) -> Vec<u8> {
    assert_eq!(bytes.len() % 2, 0);
    (0..bytes.len())
        .step_by(2)
        .map(|offset| u8::from_str_radix(&bytes[offset..offset + 2], 16).unwrap())
        .collect()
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
        let verified = UnparsedPublicKey::new(&ED25519, path)
            .verify(&bytes, &signature)
            .is_ok();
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

fn check_http(vector: &HttpVector, origin: &str) -> Result<(), &'static str> {
    let path = vector
        .target_uri
        .strip_prefix(origin)
        .filter(|path| path.starts_with('/'))
        .ok_or("invalid_request")?;
    let has_body = matches!(vector.method.as_str(), "POST" | "PUT");
    if path.contains(['?', '#']) || (!has_body && !vector.body_utf8.is_empty()) {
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
    let claimed_input = vector
        .signatures
        .iter()
        .map(|entry| format!("{}={}", entry.label, entry.parameters(components)))
        .collect::<Vec<_>>()
        .join(", ");
    if vector.header("Signature-Input").as_deref() != Some(claimed_input.as_str()) {
        return Err("invalid_signature");
    }
    let field = vector.header("Signature").ok_or("invalid_signature")?;
    let signatures: Vec<&str> = field.split(", ").collect();
    if signatures.len() != labels.len() {
        return Err("invalid_signature");
    }

    for (input, value) in vector.signatures.iter().zip(signatures) {
        let bytes = value
            .strip_prefix(&format!("{}=:", input.label))
            .and_then(|s| s.strip_suffix(':'))
            .ok_or("invalid_signature")?;
        let signature = STANDARD.decode(bytes).map_err(|_| "invalid_signature")?;
        let nonce = URL_SAFE_NO_PAD
            .decode(&input.nonce)
            .map_err(|_| "invalid_signature")?;
        if nonce.len() != 16 {
            return Err("invalid_signature");
        }
        let key = UnparsedPublicKey::new(&ED25519, hex(&input.keyid));
        key.verify(input.base_utf8.as_bytes(), &signature)
            .map_err(|_| "invalid_signature")?;
        let reconstructed = format!(
            "{base}\n\"@signature-params\": {}",
            input.parameters(components),
        );
        key.verify(reconstructed.as_bytes(), &signature)
            .map_err(|_| "invalid_signature")?;
        assert_eq!(reconstructed, input.base_utf8);
    }

    let signer = &vector.signatures[0];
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
    for example in examples.vectors {
        let result = check_http(&example, &examples.origin);
        assert_eq!(
            result.err().unwrap_or("accepted"),
            example.expected,
            "{}",
            example.name
        );
    }
}
