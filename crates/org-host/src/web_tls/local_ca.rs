//! Local Root CA and 3-SAN leaf lifecycle for `https://agentic-org.internal` (ADR-0046).
//! `ensure_local_ca` persists both CA key (`local-ca.<64hex>`) and initial `Source::LocalCa`
//! leaf+CA chain before returning `ca_cert_pem` so `prepare()` -> `enable()` is idempotent.

use org_host_control::listen::ListenOrigin;
use org_local_ingress::pki;

use super::storage::{install_pair_row, key_text, secret_name};
use super::{check, Checked, Fingerprint, Source};
use crate::host_secrets::{HostSecrets, Name, Value};
use crate::hostdb::web_tls::StoredPair;
use crate::hostdb::WebTlsStore;

fn stored_local_pair(db: &dyn WebTlsStore) -> Option<StoredPair> {
    db.web_tls_pair()
        .ok()
        .flatten()
        .filter(|p| p.source == Source::LocalCa)
}

/// Returns the persisted Local Root CA PEM and SHA-256 fingerprint when present in DB + secrets.
pub(crate) fn existing_local_ca(
    db: &dyn WebTlsStore,
    secrets: &dyn HostSecrets,
) -> Option<(String, [u8; 32])> {
    let stored = stored_local_pair(db)?;
    let (ca_pem, ca_fp) = pki::ca_cert_from_chain(&stored.cert_pem).ok()?;
    let name = Name::parse(&pki::ca_secret_name(&ca_fp)).ok()?;
    secrets.load(&name).ok()??;
    Some((ca_pem, ca_fp))
}

/// Idempotently ensures a Local Root CA and `Source::LocalCa` leaf+CA chain are persisted for
/// `domain` (`agentic-org.internal` or `<name>.agentic-org.internal`).
pub(crate) fn ensure_local_ca(
    db: &dyn WebTlsStore,
    secrets: &dyn HostSecrets,
    domain: &str,
    now: i64,
) -> Result<(String, [u8; 32]), String> {
    if let Some(existing) = existing_local_ca(db, secrets) {
        return Ok(existing);
    }
    let (ca_cert_pem, ca_fp) = mint_and_store_ca_key(secrets, domain, now)?;
    install_local_ca_leaf(db, secrets, &ca_cert_pem, &ca_fp, domain, now)?;
    Ok((ca_cert_pem, ca_fp))
}

/// Fail-closed check for `enable(expected_ca_fingerprint)`: never silently mints a second CA.
pub(crate) fn verify_expected_local_ca(
    db: &dyn WebTlsStore,
    secrets: &dyn HostSecrets,
    expected_fingerprint: &str,
) -> Result<(String, [u8; 32]), String> {
    let (ca_pem, ca_fp) = existing_local_ca(db, secrets).ok_or_else(|| {
        "prepared Local Root CA is missing from host storage; re-run local domain enable".to_owned()
    })?;
    if Fingerprint(ca_fp).to_string() != expected_fingerprint {
        return Err("prepared Local Root CA fingerprint does not match stored Local CA; re-run local domain enable".to_owned());
    }
    Ok((ca_pem, ca_fp))
}

/// Preserves an already-valid `Source::LocalCa` leaf under `ca_fp` covering `domain`, or
/// mints/renews one.
pub(crate) fn ensure_local_ca_leaf_valid(
    db: &dyn WebTlsStore,
    secrets: &dyn HostSecrets,
    ca_cert_pem: &str,
    ca_fp: &[u8; 32],
    domain: &str,
    now: i64,
) -> Result<Fingerprint, String> {
    if let Some(fp) = valid_stored_local_leaf(db, secrets, ca_fp, domain, now) {
        return Ok(fp);
    }
    install_local_ca_leaf(db, secrets, ca_cert_pem, ca_fp, domain, now)
}

/// Mints or key-preservingly renews a 3-SAN leaf under `ca_fp` for `domain` and installs it in
/// `web_tls_pair`.
pub(crate) fn install_local_ca_leaf(
    db: &dyn WebTlsStore,
    secrets: &dyn HostSecrets,
    ca_cert_pem: &str,
    ca_fp: &[u8; 32],
    domain: &str,
    now: i64,
) -> Result<Fingerprint, String> {
    let existing_leaf_key = stored_local_pair(db)
        .and_then(|p| secret_name(&p.pair_fp).ok())
        .and_then(|n| secrets.load(&n).ok().flatten());
    let checked = sign_local_ca_leaf(
        secrets,
        ca_cert_pem,
        ca_fp,
        domain,
        existing_leaf_key.as_ref().and_then(key_text),
        now,
    )?;
    drop(existing_leaf_key);
    install_pair_row(db, secrets, &checked, Source::LocalCa)
}

/// Re-signs a `Source::LocalCa` leaf preserving its key pair when available (ADR-0045).
pub(super) fn renew_local_ca_leaf(
    secrets: &dyn HostSecrets,
    stored: &StoredPair,
    domain: &str,
    existing_leaf_key: Option<&str>,
    now: i64,
) -> Result<Checked, String> {
    let (ca_cert_pem, ca_fp) = pki::ca_cert_from_chain(&stored.cert_pem)?;
    sign_local_ca_leaf(
        secrets,
        &ca_cert_pem,
        &ca_fp,
        domain,
        existing_leaf_key,
        now,
    )
}

/// Mints the initial Local Root CA + 3-SAN leaf for a cold `WebTls::start` on a local domain.
pub(super) fn mint_initial_local_ca_leaf(
    secrets: &dyn HostSecrets,
    domain: &str,
    now: i64,
) -> Result<Checked, String> {
    let (ca_pem, ca_fp) = mint_and_store_ca_key(secrets, domain, now)?;
    sign_local_ca_leaf(secrets, &ca_pem, &ca_fp, domain, None, now)
}

fn sign_local_ca_leaf(
    secrets: &dyn HostSecrets,
    ca_cert_pem: &str,
    ca_fp: &[u8; 32],
    domain: &str,
    existing_leaf_key: Option<&str>,
    now: i64,
) -> Result<Checked, String> {
    let ca_key = load_ca_key(secrets, ca_fp)?;
    let ca_key_str = key_text(&ca_key).ok_or_else(|| "local CA key is not UTF-8".to_owned())?;
    let leaf = match existing_leaf_key {
        Some(k) => {
            pki::renew_leaf_with_existing_key_for_domain(ca_cert_pem, ca_key_str, domain, k, now)
                .or_else(|_| pki::mint_leaf_for_domain(ca_cert_pem, ca_key_str, domain, now))?
        }
        None => pki::mint_leaf_for_domain(ca_cert_pem, ca_key_str, domain, now)?,
    };
    drop(ca_key);
    Ok(leaf.checked)
}

fn mint_and_store_ca_key(
    secrets: &dyn HostSecrets,
    domain: &str,
    now: i64,
) -> Result<(String, [u8; 32]), String> {
    let ca = pki::mint_local_ca_for_domain(domain, now)?;
    let name = Name::parse(&ca.secret_name()).map_err(|_| "local CA secret name is invalid")?;
    let val = Value::new(ca.key_pem.as_bytes().to_vec())
        .map_err(|e| format!("storing local CA key: {e:?}"))?;
    secrets
        .put(&name, &val)
        .map_err(|e| format!("storing local CA key in host secrets: {e:?}"))?;
    Ok((ca.cert_pem, ca.fingerprint))
}

fn load_ca_key(secrets: &dyn HostSecrets, ca_fp: &[u8; 32]) -> Result<Value, String> {
    let name =
        Name::parse(&pki::ca_secret_name(ca_fp)).map_err(|_| "local CA secret name is invalid")?;
    secrets
        .load(&name)
        .map_err(|e| format!("reading local CA key from host secrets: {e:?}"))?
        .ok_or_else(|| "local CA private key is missing from host secrets".to_owned())
}

fn valid_stored_local_leaf(
    db: &dyn WebTlsStore,
    secrets: &dyn HostSecrets,
    expected_ca_fp: &[u8; 32],
    domain: &str,
    now: i64,
) -> Option<Fingerprint> {
    let stored = stored_local_pair(db)?;
    let (_, stored_ca_fp) = pki::ca_cert_from_chain(&stored.cert_pem).ok()?;
    if stored_ca_fp != *expected_ca_fp {
        return None;
    }
    let leaf_key = secrets.load(&secret_name(&stored.pair_fp).ok()?).ok()??;
    let origin = ListenOrigin::parse(&org_local_ingress::origin_for_domain(domain)).ok()?;
    let checked = check(
        &stored.cert_pem,
        key_text(&leaf_key)?,
        &[&origin],
        Some(now),
    )
    .ok()?;
    (!checked.expiring(now)).then(|| checked.fingerprint())
}
