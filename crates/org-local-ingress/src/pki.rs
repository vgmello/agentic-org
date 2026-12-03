//! Name-constrained ECDSA P-256 Local Root CA and 3-SAN leaf PKI for
//! `https://agentic-org.internal` (ADR-0046).
//!
//! - Root CA (`Agentic Org Local Root CA`, 10yr): `pathLenConstraint = 0`, critical RFC 5280
//!   Name Constraints permitting ONLY `agentic-org.internal` (no leading dot per §4.2.1.10) and
//!   excluding all IPv4 (`0.0.0.0/0`) and IPv6 (`::/0`) ranges.
//! - Leaf (397 days, `CA:FALSE`, `digitalSignature`, `serverAuth`): 3 SANs
//!   (`agentic-org.internal`, `*.agentic-org.internal`, `*.apps.agentic-org.internal`).
//! - Renewal (`renew_leaf_with_existing_key`): re-signs the leaf using the existing leaf key pair
//!   so mobile SPKI pins (ADR-0045) remain stable across 30-day renewals.

use org_host_control::listen::ListenOrigin;
use org_host_control::pem;
use org_host_tls::{Checked, DAY_SECS, VALIDITY_DAYS};
use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType,
    ExtendedKeyUsagePurpose, GeneralSubtree, IsCa, Issuer, KeyIdMethod, KeyPair, KeyUsagePurpose,
    NameConstraints, SanType, SerialNumber,
};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use x509_parser::extensions::ParsedExtension;
use x509_parser::prelude::{FromDer, X509Certificate};
use zeroize::Zeroizing;

use crate::{origin_for_domain, LOCAL_CA_SECRET_PREFIX, LOCAL_DOMAIN};

/// Distinguished-name Common Name of the Local Root CA.
pub const CA_COMMON_NAME: &str = "Agentic Org Local Root CA";

/// Distinguished-name Common Name of the leaf server certificate.
pub const LEAF_COMMON_NAME: &str = LOCAL_DOMAIN;

/// Validity of the Local Root CA in days (10 years).
pub const CA_VALIDITY_DAYS: i64 = 3650;

/// Validity of the leaf server certificate in days (397 days, matching browser maximums).
pub const LEAF_VALIDITY_DAYS: i64 = VALIDITY_DAYS;

/// The three DNS SANs included on every Local-CA-issued leaf certificate.
pub const LEAF_SANS: [&str; 3] = [
    "agentic-org.internal",
    "*.agentic-org.internal",
    "*.apps.agentic-org.internal",
];

const BACKDATED_SECS: i64 = 300;

/// Freshly minted ECDSA P-256 Local Root CA material.
pub struct LocalCa {
    /// Public PEM certificate (safe to install in system/Firefox trust stores).
    pub cert_pem: String,
    /// Private key PEM (must be stored ONLY in `HostSecrets`, never written to disk).
    pub key_pem: Zeroizing<String>,
    /// SHA-256 digest of the CA certificate DER.
    pub fingerprint: [u8; 32],
}

impl LocalCa {
    /// Lowercase 64-hex SHA-256 fingerprint of the CA DER.
    pub fn fingerprint_hex(&self) -> String {
        org_host_tls::hex(&self.fingerprint)
    }

    /// `HostSecrets` key name (`local-ca.<64hex>`) for this CA's private key.
    pub fn secret_name(&self) -> String {
        ca_secret_name(&self.fingerprint)
    }
}

/// Verified leaf + CA chain pair together with the leaf's SPKI SHA-256 pin.
pub struct LocalLeaf {
    /// Normalized leaf-first PEM chain (`leaf + CA`), zeroizing leaf key PEM, and metadata
    /// verified by [`org_host_tls::check`].
    pub checked: Checked,
    /// SHA-256 of the leaf's SubjectPublicKeyInfo DER (stable across key-preserving renewal).
    pub spki_sha256: [u8; 32],
}

/// Computes the `HostSecrets` name (`local-ca.<64hex>`) for a CA DER SHA-256 digest.
pub fn ca_secret_name(ca_fingerprint: &[u8; 32]) -> String {
    format!(
        "{LOCAL_CA_SECRET_PREFIX}{}",
        org_host_tls::hex(ca_fingerprint)
    )
}

/// Mints a new ECDSA P-256 Local Root CA with critical RFC 5280 Name Constraints restricting it
/// strictly to `agentic-org.internal` (and descendants) with all IPv4/IPv6 ranges excluded.
/// Mints a new ECDSA P-256 Local Root CA constrained strictly to `agentic-org.internal`.
pub fn mint_local_ca(now_unix: i64) -> Result<LocalCa, String> {
    mint_local_ca_for_domain(LOCAL_DOMAIN, now_unix)
}

/// Mints a new ECDSA P-256 Local Root CA whose X.509 Name Constraints permit ONLY `domain`
/// (`agentic-org.internal` for `default`, or `<name>.agentic-org.internal` for a named instance)
/// so sibling instances' CAs are cryptographically isolated from each other and from `default`.
pub fn mint_local_ca_for_domain(domain: &str, now_unix: i64) -> Result<LocalCa, String> {
    let ca_key =
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(rcgen_err("ca key"))?;
    let not_before = now_unix - BACKDATED_SECS;
    let not_after = not_before + CA_VALIDITY_DAYS * DAY_SECS;
    let cn = ca_common_name_for_domain(domain);
    let params = build_ca_params(domain, &cn, not_before, not_after, random_serial()?, None)?;
    let cert = params
        .self_signed(&ca_key)
        .map_err(rcgen_err("signing ca"))?;
    let fingerprint: [u8; 32] = Sha256::digest(cert.der().as_ref()).into();
    let key_pem = Zeroizing::new(ca_key.serialize_pem());
    drop(ca_key);
    Ok(LocalCa {
        cert_pem: cert.pem(),
        key_pem,
        fingerprint,
    })
}

fn ca_common_name_for_domain(domain: &str) -> String {
    match domain.strip_suffix(".agentic-org.internal") {
        Some(slug) if !slug.is_empty() => format!("{CA_COMMON_NAME} ({slug})"),
        _ => CA_COMMON_NAME.to_owned(),
    }
}

/// Returns the 3 DNS SANs covered by a Local-CA-issued leaf for `domain`:
/// `[domain, *.<domain>, *.apps.<domain>]`.
pub fn leaf_sans_for_domain(domain: &str) -> [String; 3] {
    [
        domain.to_owned(),
        format!("*.{domain}"),
        format!("*.apps.{domain}"),
    ]
}

/// Mints a new ECDSA P-256 leaf key and 3-SAN server certificate for `agentic-org.internal`.
pub fn mint_leaf(ca_cert_pem: &str, ca_key_pem: &str, now_unix: i64) -> Result<LocalLeaf, String> {
    mint_leaf_for_domain(ca_cert_pem, ca_key_pem, LOCAL_DOMAIN, now_unix)
}

/// Mints a new ECDSA P-256 leaf key and 3-SAN server certificate for `domain`
/// (`agentic-org.internal` or `<name>.agentic-org.internal`, covering `<domain>`, `*.<domain>`,
/// and `*.apps.<domain>`).
pub fn mint_leaf_for_domain(
    ca_cert_pem: &str,
    ca_key_pem: &str,
    domain: &str,
    now_unix: i64,
) -> Result<LocalLeaf, String> {
    let leaf_key =
        KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(rcgen_err("leaf key"))?;
    sign_leaf_with_key(ca_cert_pem, ca_key_pem, domain, &leaf_key, now_unix)
}

/// Re-signs a fresh 397-day 3-SAN leaf certificate for `agentic-org.internal` using the
/// **existing** leaf private key PEM, preserving SPKI pins across 30-day renewals (ADR-0045).
pub fn renew_leaf_with_existing_key(
    ca_cert_pem: &str,
    ca_key_pem: &str,
    existing_leaf_key_pem: &str,
    now_unix: i64,
) -> Result<LocalLeaf, String> {
    renew_leaf_with_existing_key_for_domain(
        ca_cert_pem,
        ca_key_pem,
        LOCAL_DOMAIN,
        existing_leaf_key_pem,
        now_unix,
    )
}

/// Re-signs a fresh 397-day 3-SAN leaf certificate for `domain` preserving its existing leaf key.
pub fn renew_leaf_with_existing_key_for_domain(
    ca_cert_pem: &str,
    ca_key_pem: &str,
    domain: &str,
    existing_leaf_key_pem: &str,
    now_unix: i64,
) -> Result<LocalLeaf, String> {
    let leaf_key = KeyPair::from_pem(existing_leaf_key_pem)
        .map_err(|_| "renewing local leaf: invalid existing leaf key".to_owned())?;
    sign_leaf_with_key(ca_cert_pem, ca_key_pem, domain, &leaf_key, now_unix)
}

/// Extracts the Local Root CA certificate PEM and SHA-256 DER fingerprint from a stored
/// `leaf + CA` chain PEM (such as `web_tls_pair.cert_pem`).
pub fn ca_cert_from_chain(chain_pem: &str) -> Result<(String, [u8; 32]), String> {
    let blocks = pem::all_blocks(chain_pem, pem::CERTIFICATE)
        .map_err(|_| "local CA chain PEM is invalid".to_owned())?;
    if blocks.len() < 2 {
        return Err("local CA chain does not include the root CA certificate".to_owned());
    }
    let ca_der = blocks[1].bytes();
    let (rest, parsed) = X509Certificate::from_der(ca_der)
        .map_err(|_| "local CA certificate DER is invalid".to_owned())?;
    if !rest.is_empty() || !parsed.is_ca() {
        return Err("second certificate in local chain is not a valid CA".to_owned());
    }
    let fingerprint: [u8; 32] = Sha256::digest(ca_der).into();
    let pem_blocks: Vec<&str> = split_cert_pem_blocks(chain_pem);
    let ca_pem = pem_blocks
        .get(1)
        .ok_or_else(|| "local CA PEM block missing".to_owned())?;
    Ok(((*ca_pem).to_owned(), fingerprint))
}

fn sign_leaf_with_key(
    ca_cert_pem: &str,
    ca_key_pem: &str,
    domain: &str,
    leaf_key: &KeyPair,
    now_unix: i64,
) -> Result<LocalLeaf, String> {
    let issuer = issuer_from_ca_pem(ca_cert_pem, ca_key_pem)?;
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, domain);
    params.distinguished_name = dn;
    let san_strings = leaf_sans_for_domain(domain);
    let mut sans = Vec::with_capacity(san_strings.len());
    for san in san_strings {
        sans.push(SanType::DnsName(
            san.try_into().map_err(rcgen_err("leaf san"))?,
        ));
    }
    params.subject_alt_names = sans;
    let not_before = now_unix - BACKDATED_SECS;
    params.not_before = unix_to_offset(not_before)?;
    params.not_after = unix_to_offset(not_before + LEAF_VALIDITY_DAYS * DAY_SECS)?;
    params.serial_number = Some(random_serial()?);
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.use_authority_key_identifier_extension = true;

    let leaf_cert = params
        .signed_by(leaf_key, &issuer)
        .map_err(rcgen_err("signing leaf"))?;
    let (_, parsed_leaf) = X509Certificate::from_der(leaf_cert.der().as_ref())
        .map_err(|_| "generated local leaf failed X.509 parsing".to_owned())?;
    let spki_sha256: [u8; 32] = Sha256::digest(parsed_leaf.public_key().raw).into();

    let mut chain_pem = leaf_cert.pem();
    if !chain_pem.ends_with('\n') {
        chain_pem.push('\n');
    }
    chain_pem.push_str(ca_cert_pem.trim_start());
    if !chain_pem.ends_with('\n') {
        chain_pem.push('\n');
    }

    let leaf_key_pem = Zeroizing::new(leaf_key.serialize_pem());
    let origin_str = origin_for_domain(domain);
    let origin = ListenOrigin::parse(&origin_str)
        .map_err(|_| format!("invalid local origin {origin_str:?}"))?;
    let checked = org_host_tls::check(&chain_pem, &leaf_key_pem, &[&origin], Some(now_unix))
        .map_err(|why| format!("generated local leaf did not verify: {why:?}"))?;

    Ok(LocalLeaf {
        checked,
        spki_sha256,
    })
}

fn build_ca_params(
    domain: &str,
    common_name: &str,
    not_before: i64,
    not_after: i64,
    serial: SerialNumber,
    pre_specified_ski: Option<Vec<u8>>,
) -> Result<CertificateParams, String> {
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, common_name);
    params.distinguished_name = dn;
    params.not_before = unix_to_offset(not_before)?;
    params.not_after = unix_to_offset(not_after)?;
    params.serial_number = Some(serial);
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    // RFC 5280 §4.2.1.10: DNS name constraints carry NO leading dot.
    params.name_constraints = Some(NameConstraints {
        permitted_subtrees: vec![GeneralSubtree::DnsName(domain.to_owned())],
        excluded_subtrees: vec![
            GeneralSubtree::IpAddress(CidrSubnet::V4([0; 4], [0; 4])),
            GeneralSubtree::IpAddress(CidrSubnet::V6([0; 16], [0; 16])),
        ],
    });
    if let Some(ski) = pre_specified_ski {
        params.key_identifier_method = KeyIdMethod::PreSpecified(ski);
    }
    Ok(params)
}

fn issuer_from_ca_pem(
    ca_cert_pem: &str,
    ca_key_pem: &str,
) -> Result<Issuer<'static, KeyPair>, String> {
    let ca_der = pem::first_block(ca_cert_pem, pem::CERTIFICATE)
        .map_err(|_| "local CA certificate PEM is invalid".to_owned())?;
    let (rest, parsed) = X509Certificate::from_der(ca_der.bytes())
        .map_err(|_| "local CA certificate DER failed to parse".to_owned())?;
    if !rest.is_empty() || !parsed.is_ca() {
        return Err("certificate is not a valid local CA".to_owned());
    }
    let ca_key = KeyPair::from_pem(ca_key_pem)
        .map_err(|_| "local CA private key PEM is invalid".to_owned())?;
    if parsed.public_key().subject_public_key.as_ref() != ca_key.public_key_raw() {
        return Err("local CA private key does not match CA certificate".to_owned());
    }
    let ski = parsed
        .extensions()
        .iter()
        .find_map(|ext| match ext.parsed_extension() {
            ParsedExtension::SubjectKeyIdentifier(id) => Some(id.0.to_vec()),
            _ => None,
        });
    let cn = parsed
        .subject()
        .iter_common_name()
        .next()
        .and_then(|attr| attr.as_str().ok())
        .unwrap_or(CA_COMMON_NAME);
    let permitted_domain = parsed
        .extensions()
        .iter()
        .find_map(|ext| match ext.parsed_extension() {
            ParsedExtension::NameConstraints(nc) => nc.permitted_subtrees.as_ref().and_then(|s| {
                s.iter().find_map(|sub| match &sub.base {
                    x509_parser::extensions::GeneralName::DNSName(name) => Some(*name),
                    _ => None,
                })
            }),
            _ => None,
        })
        .unwrap_or(LOCAL_DOMAIN);
    let params = build_ca_params(
        permitted_domain,
        cn,
        parsed.validity().not_before.timestamp(),
        parsed.validity().not_after.timestamp(),
        SerialNumber::from_slice(parsed.raw_serial()),
        ski,
    )?;
    Ok(Issuer::new(params, ca_key))
}

fn split_cert_pem_blocks(pem_text: &str) -> Vec<&str> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let mut blocks = Vec::new();
    let mut rest = pem_text;
    while let Some(start) = rest.find(BEGIN) {
        let from_begin = &rest[start..];
        let Some(end_rel) = from_begin.find(END) else {
            break;
        };
        let end_after = end_rel + END.len();
        let slice_end = if from_begin[end_after..].starts_with('\n') {
            end_after + 1
        } else {
            end_after
        };
        blocks.push(&from_begin[..slice_end]);
        rest = &from_begin[slice_end..];
    }
    blocks
}

fn unix_to_offset(secs: i64) -> Result<time::OffsetDateTime, String> {
    time::OffsetDateTime::from_unix_timestamp(secs)
        .map_err(|_| "local PKI timestamp is out of range".to_owned())
}

fn random_serial() -> Result<SerialNumber, String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "local PKI random serial generation failed".to_owned())?;
    // Positive non-zero ASN.1 INTEGER.
    bytes[0] = (bytes[0] & 0x7f) | 0x40;
    Ok(SerialNumber::from_slice(&bytes))
}

fn rcgen_err(step: &'static str) -> impl Fn(rcgen::Error) -> String {
    move |err| format!("local PKI {step}: {err}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{self, UnparsedPublicKey};
    use x509_parser::extensions::GeneralName;

    const NOW: i64 = 1_780_000_000;

    #[test]
    fn local_ca_carries_critical_rfc5280_name_constraints_and_pathlen_zero() {
        let ca = mint_local_ca(NOW).unwrap();
        assert!(ca.secret_name().starts_with(LOCAL_CA_SECRET_PREFIX));
        assert_eq!(ca.fingerprint_hex().len(), 64);

        let ca_der = pem::first_block(&ca.cert_pem, pem::CERTIFICATE).unwrap();
        let (_, parsed) = X509Certificate::from_der(ca_der.bytes()).unwrap();
        assert!(parsed.is_ca());

        // pathLenConstraint = 0
        let bc = parsed
            .basic_constraints()
            .unwrap()
            .expect("basic constraints");
        assert!(bc.value.ca);
        assert_eq!(bc.value.path_len_constraint, Some(0));

        // KeyUsage: KeyCertSign + CrlSign only
        let ku = parsed.key_usage().unwrap().expect("key usage");
        assert!(ku.value.key_cert_sign());
        assert!(ku.value.crl_sign());
        assert!(!ku.value.digital_signature());

        // Critical RFC 5280 Name Constraints: permitted = "agentic-org.internal" (no leading dot),
        // excluded = 0.0.0.0/0 and ::/0.
        let nc = parsed
            .name_constraints()
            .unwrap()
            .expect("name constraints extension");
        assert!(nc.critical, "Name Constraints MUST be marked critical");
        let permitted = nc
            .value
            .permitted_subtrees
            .as_ref()
            .expect("permitted_subtrees");
        assert_eq!(permitted.len(), 1);
        match &permitted[0].base {
            GeneralName::DNSName(dns) => {
                assert_eq!(*dns, "agentic-org.internal");
                assert!(
                    !dns.starts_with('.'),
                    "RFC 5280 §4.2.1.10 forbids a leading dot"
                );
            }
            other => panic!("unexpected permitted subtree: {other:?}"),
        }

        let excluded = nc
            .value
            .excluded_subtrees
            .as_ref()
            .expect("excluded_subtrees");
        assert_eq!(excluded.len(), 2);
        let mut saw_v4 = false;
        let mut saw_v6 = false;
        for subtree in excluded {
            if let GeneralName::IPAddress(bytes) = &subtree.base {
                if *bytes == [0u8; 8] {
                    saw_v4 = true;
                } else if *bytes == [0u8; 32] {
                    saw_v6 = true;
                }
            }
        }
        assert!(saw_v4, "must exclude IPv4 0.0.0.0/0");
        assert!(saw_v6, "must exclude IPv6 ::/0");
    }

    #[test]
    fn leaf_has_three_sans_verifies_against_ca_and_covers_all_local_hosts() {
        let ca = mint_local_ca(NOW).unwrap();
        let leaf = mint_leaf(&ca.cert_pem, &ca.key_pem, NOW).unwrap();

        let blocks = pem::all_blocks(leaf.checked.chain(), pem::CERTIFICATE).unwrap();
        assert_eq!(blocks.len(), 2);
        let (_, leaf_x509) = X509Certificate::from_der(blocks[0].bytes()).unwrap();
        let (_, ca_x509) = X509Certificate::from_der(blocks[1].bytes()).unwrap();
        assert!(!leaf_x509.is_ca());
        assert!(ca_x509.is_ca());

        // Cryptographically verify leaf signature under CA public key.
        UnparsedPublicKey::new(
            &signature::ECDSA_P256_SHA256_ASN1,
            ca_x509.public_key().subject_public_key.as_ref(),
        )
        .verify(
            leaf_x509.tbs_certificate.as_ref(),
            leaf_x509.signature_value.as_ref(),
        )
        .expect("leaf signature verifies under local CA");

        // Verify AKI == CA SKI.
        let ca_ski = ca_x509
            .extensions()
            .iter()
            .find_map(|ext| match ext.parsed_extension() {
                ParsedExtension::SubjectKeyIdentifier(id) => Some(id.0),
                _ => None,
            })
            .expect("CA SKI");
        let leaf_aki = leaf_x509
            .extensions()
            .iter()
            .find_map(|ext| match ext.parsed_extension() {
                ParsedExtension::AuthorityKeyIdentifier(aki) => {
                    aki.key_identifier.as_ref().map(|k| k.0)
                }
                _ => None,
            })
            .expect("leaf AKI");
        assert_eq!(leaf_aki, ca_ski);

        // Verify exact 3 SANs and EKU.
        let san = leaf_x509
            .subject_alternative_name()
            .unwrap()
            .expect("SAN extension");
        let dns_names: Vec<&str> = san
            .value
            .general_names
            .iter()
            .filter_map(|gn| match gn {
                GeneralName::DNSName(d) => Some(*d),
                _ => None,
            })
            .collect();
        assert_eq!(dns_names, LEAF_SANS);

        let eku = leaf_x509
            .extended_key_usage()
            .unwrap()
            .expect("EKU extension");
        assert!(eku.value.server_auth);
        assert!(!eku.value.client_auth);

        // Verify coverage via org_host_tls::check for apex, direct subdomain, and *.apps subdomain.
        for origin_str in [
            "https://agentic-org.internal",
            "https://api.agentic-org.internal",
            "https://demo.apps.agentic-org.internal",
        ] {
            let origin = ListenOrigin::parse(origin_str).unwrap();
            org_host_tls::check(
                leaf.checked.chain(),
                leaf.checked.key(),
                &[&origin],
                Some(NOW),
            )
            .expect(origin_str);
        }
        let outsider = ListenOrigin::parse("https://example.com").unwrap();
        assert!(org_host_tls::check(
            leaf.checked.chain(),
            leaf.checked.key(),
            &[&outsider],
            Some(NOW)
        )
        .is_err());

        // Extract CA back out of stored chain.
        let (extracted_ca_pem, extracted_fp) = ca_cert_from_chain(leaf.checked.chain()).unwrap();
        assert_eq!(extracted_fp, ca.fingerprint);
        assert!(extracted_ca_pem.contains("BEGIN CERTIFICATE"));
    }

    #[test]
    fn key_preserving_renewal_keeps_same_key_and_spki_pin_with_new_validity() {
        let ca = mint_local_ca(NOW).unwrap();
        let initial = mint_leaf(&ca.cert_pem, &ca.key_pem, NOW).unwrap();
        let later = NOW + 370 * DAY_SECS;
        let renewed =
            renew_leaf_with_existing_key(&ca.cert_pem, &ca.key_pem, initial.checked.key(), later)
                .unwrap();

        assert_eq!(renewed.spki_sha256, initial.spki_sha256);
        assert_eq!(renewed.checked.key(), initial.checked.key());
        assert_ne!(
            renewed.checked.fingerprint(),
            initial.checked.fingerprint(),
            "renewed certificate must be a freshly signed cert"
        );
        assert!(renewed.checked.not_after() > initial.checked.not_after());
        assert!(!renewed.checked.expiring(later));
    }
}
