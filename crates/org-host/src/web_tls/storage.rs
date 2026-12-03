//! Low-level `HostSecrets` and `WebTlsStore` helpers shared by `store`, `store_set`, and `local_ca`.

use super::{hex, Checked, Fingerprint, Source};
use crate::host_secrets::{HostSecrets, Name, Value};
use crate::hostdb::web_tls::StoredPair;
use crate::hostdb::WebTlsStore;

pub(super) fn secret_name(pair: &[u8; 32]) -> Result<Name, String> {
    Name::parse(&format!("tls.{}", hex(pair)))
        .map_err(|_| "the TLS key's name is not a host secret's".to_owned())
}

pub(super) fn wall_ms() -> Option<i64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
}

pub(super) fn key_text(value: &Value) -> Option<&str> {
    std::str::from_utf8(value.expose()).ok()
}

pub(super) fn install_pair_row(
    db: &dyn WebTlsStore,
    secrets: &dyn HostSecrets,
    checked: &Checked,
    source: Source,
) -> Result<Fingerprint, String> {
    let pair = StoredPair {
        source,
        cert_pem: checked.chain().to_owned(),
        pair_fp: checked.pair(),
        set_at_ms: wall_ms().ok_or("the clock is unavailable")?,
    };
    let prev = db
        .web_tls_pair()
        .map_err(|e| format!("reading the stored TLS pair: {e:?}"))?;
    let name = secret_name(&checked.pair())?;
    let val = Value::new(checked.key().as_bytes().to_vec())
        .map_err(|e| format!("keeping the TLS key: {e:?}"))?;
    secrets
        .put(&name, &val)
        .map_err(|e| format!("keeping the TLS key in the host's secrets: {e:?}"))?;
    if let Err(e) = db.set_web_tls_pair(&pair) {
        if prev.as_ref().is_none_or(|p| p.pair_fp != pair.pair_fp) {
            let _ = secrets.delete(&name);
        }
        return Err(format!("storing the TLS pair: {e:?}"));
    }
    if let Some(p) = prev.filter(|p| p.pair_fp != pair.pair_fp) {
        if let Ok(prev_name) = secret_name(&p.pair_fp) {
            let _ = secrets.delete(&prev_name);
        }
    }
    Ok(checked.fingerprint())
}
