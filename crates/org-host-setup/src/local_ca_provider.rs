//! OS-credential-backed v1 [`TlsCertProvider`] for the shared machine-wide local ingress router
//! (`ADR-0047` §2.7, §4).
//!
//! Security invariants:
//! - Zero plaintext `.key` files under `<state_dir>/tls/` — all private keys (`local-ingress-ca`,
//!   `local-ingress-leaf`, `local-ingress-machine-id`) live strictly in `org-platform-host::credentials`
//!   (macOS Data Protection Keychain on signed release builds; `0700`/`0600` shared directory store
//!   on Linux and unsigned dev builds).
//! - Opens the credential store on demand (open-load-close, `Sharing::Shared`) so steady-state
//!   `_router` never blocks CLI commands with `CredentialError::InUse`.
//! - `local-ingress-ca` is NEVER held in steady-state router memory; `load_cached()` loads ONLY
//!   `local-ingress-leaf` + public `tls/leaf-chain.pem`.

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use org_host_control::listen::ListenOrigin;
use org_local_ingress::pki::{
    mint_leaf_for_domain, mint_local_ca_for_domain, renew_leaf_with_existing_key_for_domain,
};
use org_local_ingress::provider::{
    generate_ed25519_machine_identity, is_valid_machine_id, machine_id_from_pkcs8, CertifiedKeyPem,
    TlsCertProvider,
};
use org_local_ingress::registry::{
    load_state, save_state, tls_dir, MachineIngressState, CA_PEM_FILE, LEAF_CHAIN_PEM_FILE,
};
use org_local_ingress::{MACHINE_CA_SECRET_NAME, MACHINE_ID_SECRET_NAME, MACHINE_LEAF_SECRET_NAME};
use org_platform::Refused;
use org_platform_host::admission::Signing;
#[cfg(not(debug_assertions))]
use org_platform_host::credentials::KeychainItems;
use org_platform_host::credentials::{
    credentials, CredentialLocation, Credentials, DirectoryStore, ItemName, ProtectedStore, Sharing,
};
use zeroize::Zeroizing;

const MAX_PEM_READ_BYTES: u64 = 32 * 1024;
#[cfg(not(debug_assertions))]
const KEYCHAIN_SERVICE: &str = "org.agentic.local-ingress";

#[cfg_attr(
    all(debug_assertions, not(test)),
    expect(dead_code, reason = "release selection")
)]
#[derive(Debug, PartialEq, Eq)]
enum SelectedMachineStore {
    Keychain { access_group: String },
    Directory,
}

/// Pure release-mode credential custody selector matching `org-host/src/host_secrets.rs`:
/// - `Ok(ProtectedStore::Keychain)` -> requires non-empty `ORG_HOST_KEYCHAIN_GROUP` plus
///   hardened, clean own code signature entitled to that group; NEVER falls back to `Directory`.
/// - `Ok(ProtectedStore::ReleaseDirectory)` -> uses shared `0700`/`0600` directory store.
/// - `Err(refused)` -> fails closed.
#[cfg_attr(
    all(debug_assertions, not(test)),
    expect(dead_code, reason = "release selection")
)]
fn select_release_machine_store(
    protected: Result<ProtectedStore, Refused>,
    group: Option<&str>,
    own_signing: impl FnOnce() -> Option<Signing>,
) -> Result<SelectedMachineStore, String> {
    match protected {
        Ok(ProtectedStore::ReleaseDirectory) => Ok(SelectedMachineStore::Directory),
        Ok(ProtectedStore::Keychain) => {
            let group = group
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .ok_or_else(|| {
                    "release macOS build missing ORG_HOST_KEYCHAIN_GROUP for local-ingress custody"
                        .to_owned()
                })?;
            let signing = own_signing().ok_or_else(|| {
                "refusing local-ingress Keychain access: code signature unavailable".to_owned()
            })?;
            if !signing
                .keychain_access_groups
                .as_ref()
                .is_some_and(|groups| groups.iter().any(|g| g == group))
            {
                return Err(format!(
                    "refusing local-ingress Keychain access: binary not entitled for access group {group:?}"
                ));
            }
            if !org_host::release::signing::hardened_and_clean(&signing) {
                return Err(
                    "refusing local-ingress Keychain access: binary is not hardened and clean"
                        .to_owned(),
                );
            }
            Ok(SelectedMachineStore::Keychain {
                access_group: group.to_owned(),
            })
        }
        Err(refused) => Err(format!(
            "refusing local-ingress credential custody: no protected OS store ({refused:?})"
        )),
    }
}

/// Opens the machine local-ingress credential store on demand (`Sharing::Shared` on directory
/// stores so `_router` and CLI never contend on an exclusive lock).
fn open_machine_credentials(state_dir: &Path) -> Result<Credentials, String> {
    #[cfg(not(debug_assertions))]
    {
        match select_release_machine_store(
            org_platform_host::credentials::protected_store(),
            option_env!("ORG_HOST_KEYCHAIN_GROUP"),
            org_platform_host::admission::own_signing,
        )? {
            SelectedMachineStore::Keychain { access_group } => {
                return credentials(CredentialLocation::Keychain(KeychainItems {
                    access_group: &access_group,
                    service: KEYCHAIN_SERVICE,
                }))
                .map_err(|err| format!("open macOS Keychain local-ingress store: {err:?}"));
            }
            SelectedMachineStore::Directory => {}
        }
    }
    org_platform::fs::create_owner_only_dir_all(state_dir)
        .map_err(|err| format!("create local-ingress state dir: {err}"))?;
    credentials(CredentialLocation::Directory(DirectoryStore {
        anchor: state_dir,
        below: &["credentials"],
        create: true,
        sharing: Sharing::Shared,
        suffix: "",
    }))
    .map_err(|err| format!("open local-ingress credential store: {err:?}"))
}

fn secret_item(name: &str) -> Result<ItemName, String> {
    ItemName::new(name).map_err(|_| format!("invalid credential name {name:?}"))
}

fn load_secret_string(
    store: &Credentials,
    name: &str,
) -> Result<Option<Zeroizing<String>>, String> {
    let item = secret_item(name)?;
    let Some(secret) = store
        .load(&item)
        .map_err(|err| format!("load credential {name}: {err:?}"))?
    else {
        return Ok(None);
    };
    let text = String::from_utf8(secret.into_bytes())
        .map_err(|_| format!("credential {name} is not valid UTF-8"))?;
    Ok(Some(Zeroizing::new(text)))
}

fn store_secret_bytes(store: &Credentials, name: &str, bytes: &[u8]) -> Result<(), String> {
    let item = secret_item(name)?;
    store
        .replace(&item, bytes)
        .map_err(|err| format!("store credential {name}: {:?}", err.kind))
}

fn read_public_pem(path: &Path) -> Result<Option<String>, String> {
    let mut file = match org_platform::fs::open_nofollow_ro(path) {
        Ok(f) => f,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("open {}: {err}", path.display())),
    };
    let mut buf = Vec::new();
    file.by_ref()
        .take(MAX_PEM_READ_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|err| format!("read {}: {err}", path.display()))?;
    if buf.len() as u64 > MAX_PEM_READ_BYTES {
        return Err(format!("{} exceeds PEM size limit", path.display()));
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| format!("{} is not valid UTF-8", path.display()))
}

fn write_public_pem(path: &Path, pem: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    org_platform::fs::create_owner_only_dir_all(parent)
        .map_err(|err| format!("create {}: {err}", parent.display()))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no filename", path.display()))?;
    static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = parent.join(format!(".{name}.tmp.{}.{seq}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    org_platform::fs::write_owner_only_file(&tmp, pem.as_bytes())
        .map_err(|err| format!("write temp {}: {err}", tmp.display()))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644))
        .map_err(|err| format!("chmod {}: {err}", tmp.display()))?;
    if let Err(err) = fs::File::open(&tmp).and_then(|f| f.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("sync temp {}: {err}", tmp.display()));
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("publish {}: {err}", path.display()));
    }
    Ok(())
}

fn now_unix() -> Result<i64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .map_err(|_| "system clock before UNIX_EPOCH".to_owned())
}

/// Idempotently ensures the machine-wide Local Root CA, 3-SAN wildcard leaf, Ed25519 self-certifying
/// `machine_id`, public `tls/{ca,leaf-chain}.pem`, and `state.json` exist.
///
/// Returns `(ca_cert_pem, machine_state)`. Never rotates an existing valid CA.
pub(crate) fn ensure_machine_pki(
    state_dir: &Path,
    base_domain: &str,
    dns_port: u16,
) -> Result<(String, MachineIngressState), String> {
    let uid = org_platform::posix::effective_uid();
    let now = now_unix()?;
    let store = open_machine_credentials(state_dir)?;

    // 1. Ensure self-certifying Ed25519 machine identity (`machine_id`).
    let machine_id = match store
        .load(&secret_item(MACHINE_ID_SECRET_NAME)?)
        .map_err(|err| format!("load machine identity: {err:?}"))?
    {
        Some(existing) => {
            let id = machine_id_from_pkcs8(existing.expose())?;
            if is_valid_machine_id(&id) {
                id
            } else {
                return Err("stored Ed25519 machine identity yielded invalid machine_id".to_owned());
            }
        }
        None => {
            let (pkcs8, id) = generate_ed25519_machine_identity()?;
            store_secret_bytes(&store, MACHINE_ID_SECRET_NAME, &pkcs8)?;
            id
        }
    };

    let ca_path = tls_dir(state_dir).join(CA_PEM_FILE);
    let leaf_path = tls_dir(state_dir).join(LEAF_CHAIN_PEM_FILE);
    let apex_origin = ListenOrigin::parse(&format!("https://{base_domain}"))
        .map_err(|err| format!("invalid base domain {base_domain:?}: {err}"))?;

    // 2. Ensure Machine Local Root CA (reuse if already present in OS store + public ca.pem).
    let (ca_pem, ca_key_pem, ca_fp_hex) = match (
        read_public_pem(&ca_path)?,
        load_secret_string(&store, MACHINE_CA_SECRET_NAME)?,
    ) {
        (Some(pem), Some(key)) if pem.contains("BEGIN CERTIFICATE") => {
            let fp = org_host_tls::leaf_fingerprint(&pem).to_string();
            (pem, key, fp)
        }
        _ => {
            let ca = mint_local_ca_for_domain(base_domain, now)?;
            store_secret_bytes(&store, MACHINE_CA_SECRET_NAME, ca.key_pem.as_bytes())?;
            write_public_pem(&ca_path, &ca.cert_pem)?;
            let fp = org_host_tls::Fingerprint(ca.fingerprint).to_string();
            (ca.cert_pem, ca.key_pem, fp)
        }
    };

    // 3. Ensure 3-SAN wildcard leaf (`<base_domain>`, `*.<base_domain>`, `*.apps.<base_domain>`).
    let existing_leaf_pem = read_public_pem(&leaf_path)?;
    let existing_leaf_key = load_secret_string(&store, MACHINE_LEAF_SECRET_NAME)?;
    let leaf_valid = match (&existing_leaf_pem, &existing_leaf_key) {
        (Some(chain), Some(key)) => org_host_tls::check(chain, key, &[&apex_origin], Some(now))
            .is_ok_and(|checked| !checked.expiring(now)),
        _ => false,
    };

    let leaf_spki_hex = if leaf_valid {
        load_state(state_dir, uid)
            .ok()
            .flatten()
            .and_then(|s| s.leaf_spki_sha256)
            .unwrap_or_default()
    } else {
        let leaf = match existing_leaf_key.as_deref() {
            Some(existing_key) => renew_leaf_with_existing_key_for_domain(
                &ca_pem,
                &ca_key_pem,
                base_domain,
                existing_key,
                now,
            )
            .or_else(|_| mint_leaf_for_domain(&ca_pem, &ca_key_pem, base_domain, now))?,
            None => mint_leaf_for_domain(&ca_pem, &ca_key_pem, base_domain, now)?,
        };
        store_secret_bytes(
            &store,
            MACHINE_LEAF_SECRET_NAME,
            leaf.checked.key().as_bytes(),
        )?;
        write_public_pem(&leaf_path, leaf.checked.chain())?;
        org_host_tls::hex(&leaf.spki_sha256)
    };

    // Explicitly drop CA key and close credential store before returning.
    drop(ca_key_pem);
    drop(store);

    let mut state = load_state(state_dir, uid)
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            let mut fresh = MachineIngressState::internal_default(machine_id.clone(), dns_port);
            // Never mark the shared router enabled before privileged OS install succeeds.
            fresh.enabled = false;
            fresh
        });
    state.base_domain = base_domain.to_owned();
    state.machine_id = machine_id;
    state.dns_port = dns_port;
    state.ca_fingerprint = Some(ca_fp_hex);
    if !leaf_spki_hex.is_empty() {
        state.leaf_spki_sha256 = Some(leaf_spki_hex);
    }
    save_state(state_dir, &state).map_err(|err| format!("save state.json: {err}"))?;
    Ok((ca_pem, state))
}

/// v1 OS-credential-backed [`TlsCertProvider`] used by `agentic-org domain _router`.
pub(crate) struct LocalCaProvider {
    state_dir: PathBuf,
    base_domain: String,
}

impl LocalCaProvider {
    pub(crate) fn new(state_dir: PathBuf, base_domain: String) -> Self {
        Self {
            state_dir,
            base_domain,
        }
    }
}

impl TlsCertProvider for LocalCaProvider {
    fn base_domain(&self) -> &str {
        &self.base_domain
    }

    fn requires_local_dns(&self) -> bool {
        true
    }

    fn requires_os_ca_trust(&self) -> bool {
        true
    }

    fn load_cached(&self) -> Result<CertifiedKeyPem, String> {
        let leaf_path = tls_dir(&self.state_dir).join(LEAF_CHAIN_PEM_FILE);
        let chain_pem = read_public_pem(&leaf_path)?
            .ok_or_else(|| format!("missing cached leaf chain {}", leaf_path.display()))?;
        let store = open_machine_credentials(&self.state_dir)?;
        let key_pem = load_secret_string(&store, MACHINE_LEAF_SECRET_NAME)?.ok_or_else(|| {
            "missing local-ingress-leaf private key in OS credential store".to_owned()
        })?;
        drop(store);

        let apex_origin = ListenOrigin::parse(&format!("https://{}", self.base_domain))
            .map_err(|err| format!("invalid base domain: {err}"))?;
        let checked = org_host_tls::check(&chain_pem, &key_pem, &[&apex_origin], None)
            .map_err(|refusal| format!("cached leaf certificate invalid: {refusal:?}"))?;
        let uid = org_platform::posix::effective_uid();
        let spki_sha256 = load_state(&self.state_dir, uid)
            .ok()
            .flatten()
            .and_then(|s| s.leaf_spki_sha256)
            .unwrap_or_default();

        Ok(CertifiedKeyPem {
            chain_pem,
            key_pem,
            not_after_unix: checked.not_after(),
            spki_sha256,
        })
    }

    fn renew_if_due(&self) -> Result<Option<CertifiedKeyPem>, String> {
        let now = now_unix()?;
        let cached = self.load_cached()?;
        let apex_origin = ListenOrigin::parse(&format!("https://{}", self.base_domain))
            .map_err(|err| format!("invalid base domain: {err}"))?;
        let checked = org_host_tls::check(
            &cached.chain_pem,
            &cached.key_pem,
            &[&apex_origin],
            Some(now),
        )
        .ok();
        if checked.is_some_and(|c| !c.expiring(now)) {
            return Ok(None);
        }

        // Open credential store briefly to re-sign with `local-ingress-ca`, preserving the leaf key.
        let ca_path = tls_dir(&self.state_dir).join(CA_PEM_FILE);
        let ca_pem = read_public_pem(&ca_path)?
            .ok_or_else(|| format!("missing public CA PEM {}", ca_path.display()))?;
        let store = open_machine_credentials(&self.state_dir)?;
        let ca_key_pem = load_secret_string(&store, MACHINE_CA_SECRET_NAME)?
            .ok_or_else(|| "missing local-ingress-ca key in OS credential store".to_owned())?;
        let renewed = renew_leaf_with_existing_key_for_domain(
            &ca_pem,
            &ca_key_pem,
            &self.base_domain,
            &cached.key_pem,
            now,
        )?;
        drop(ca_key_pem);
        drop(store);

        let leaf_path = tls_dir(&self.state_dir).join(LEAF_CHAIN_PEM_FILE);
        write_public_pem(&leaf_path, renewed.checked.chain())?;
        let spki_hex = org_host_tls::hex(&renewed.spki_sha256);
        let uid = org_platform::posix::effective_uid();
        if let Ok(Some(mut state)) = load_state(&self.state_dir, uid) {
            state.leaf_spki_sha256 = Some(spki_hex.clone());
            let _ = save_state(&self.state_dir, &state);
        }

        let not_after_unix = renewed.checked.not_after();
        let chain_pem = renewed.checked.chain().to_owned();
        let key_pem = Zeroizing::new(renewed.checked.key().to_owned());
        Ok(Some(CertifiedKeyPem {
            chain_pem,
            key_pem,
            not_after_unix,
            spki_sha256: spki_hex,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_machine_pki_is_idempotent_keeps_keys_out_of_tls_dir_and_loads_cached() {
        let tmp = tempfile::tempdir().unwrap();
        let state_dir = tmp.path().join("local-ingress");

        let (ca1, st1) =
            ensure_machine_pki(&state_dir, org_local_ingress::LOCAL_DOMAIN, 15352).unwrap();
        assert!(
            !st1.enabled,
            "fresh PKI must not mark router enabled before OS install"
        );
        assert!(is_valid_machine_id(&st1.machine_id));
        assert!(st1.ca_fingerprint.is_some());
        assert!(st1.leaf_spki_sha256.is_some());

        // Public `tls/` holds ONLY `ca.pem` and `leaf-chain.pem` — zero `.key` files.
        let mut tls_names: Vec<String> = fs::read_dir(tls_dir(&state_dir))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        tls_names.sort();
        assert_eq!(tls_names, vec!["ca.pem", "leaf-chain.pem"]);

        // Second call is idempotent (same CA, same machine_id, same SPKI).
        let (ca2, st2) =
            ensure_machine_pki(&state_dir, org_local_ingress::LOCAL_DOMAIN, 15352).unwrap();
        assert_eq!(ca1, ca2);
        assert_eq!(st1.machine_id, st2.machine_id);
        assert_eq!(st1.ca_fingerprint, st2.ca_fingerprint);
        assert_eq!(st1.leaf_spki_sha256, st2.leaf_spki_sha256);

        // `LocalCaProvider::load_cached()` succeeds and `renew_if_due()` returns `Ok(None)` while fresh.
        let provider = LocalCaProvider::new(state_dir, org_local_ingress::LOCAL_DOMAIN.to_owned());
        let cached = provider.load_cached().unwrap();
        assert!(cached.chain_pem.contains("BEGIN CERTIFICATE"));
        assert!(cached.key_pem.contains("PRIVATE KEY"));
        assert!(provider.renew_if_due().unwrap().is_none());
    }

    #[test]
    fn release_machine_store_fails_closed_for_keychain_and_never_falls_back_to_directory() {
        let hardened_entitled = || Signing {
            flags: Some(org_host::release::signing::HARDENED_RUNTIME),
            entitlements: None,
            keychain_access_groups: Some(vec!["TEAM123456.org.agentic.agentic-org".to_owned()]),
        };
        assert_eq!(
            select_release_machine_store(
                Ok(ProtectedStore::Keychain),
                Some("TEAM123456.org.agentic.agentic-org"),
                || Some(hardened_entitled()),
            )
            .unwrap(),
            SelectedMachineStore::Keychain {
                access_group: "TEAM123456.org.agentic.agentic-org".to_owned(),
            }
        );
        // Missing ORG_HOST_KEYCHAIN_GROUP fails closed (never falls back to Directory).
        assert!(
            select_release_machine_store(Ok(ProtectedStore::Keychain), None, || {
                Some(hardened_entitled())
            })
            .is_err()
        );
        // Missing entitlement or unhardened signature fails closed.
        assert!(select_release_machine_store(
            Ok(ProtectedStore::Keychain),
            Some("OTHER.group"),
            || Some(hardened_entitled()),
        )
        .is_err());
        assert!(select_release_machine_store(
            Ok(ProtectedStore::Keychain),
            Some("TEAM123456.org.agentic.agentic-org"),
            || None,
        )
        .is_err());
        // Linux ReleaseDirectory selects Directory.
        assert_eq!(
            select_release_machine_store(Ok(ProtectedStore::ReleaseDirectory), None, || None)
                .unwrap(),
            SelectedMachineStore::Directory
        );
        // Refused OS store fails closed.
        assert!(select_release_machine_store(
            Err(Refused::Unsupported {
                capability: "credentials",
                os: "test",
            }),
            None,
            || None,
        )
        .is_err());
    }
}
