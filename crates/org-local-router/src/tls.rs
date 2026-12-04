//! Live-reloadable TLS server configuration backed by [`TlsCertProvider`].
//!
//! Supports graceful pre-unlock boot (e.g. macOS launchd starting before the user unlocks their
//! Data Protection Keychain): `current` starts `None` if `load_cached()` returns a transient error
//! and is hot-swapped live as soon as the background renewal/retry thread succeeds.

use std::fmt;
use std::sync::{Arc, RwLock};

use org_local_ingress::provider::CertifiedKeyPem;
use tokio_rustls::rustls;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::server::{ClientHello, ResolvesServerCert};
use tokio_rustls::rustls::sign::CertifiedKey;

/// Hot-swappable TLS certificate store shared across all incoming `:443` connections.
pub(crate) struct RouterTls {
    resolver: Arc<LiveCertResolver>,
    config: Arc<rustls::ServerConfig>,
}

struct LiveCertResolver {
    current: RwLock<Option<Arc<CertifiedKey>>>,
}

impl fmt::Debug for LiveCertResolver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LiveCertResolver { .. }")
    }
}

impl ResolvesServerCert for LiveCertResolver {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.current
            .read()
            .ok()
            .and_then(|guard| guard.as_ref().map(Arc::clone))
    }
}

impl RouterTls {
    /// Builds a TLS server configuration with an optional initial certificate bundle.
    pub(crate) fn new(initial: Option<&CertifiedKeyPem>) -> Result<Self, String> {
        let parsed = match initial {
            Some(bundle) => Some(parse_certified_key(bundle)?),
            None => None,
        };
        let resolver = Arc::new(LiveCertResolver {
            current: RwLock::new(parsed),
        });
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|err| format!("configure TLS protocol versions: {err}"))?
        .with_no_client_auth()
        .with_cert_resolver(resolver.clone());
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        config.max_early_data_size = 0;
        // Disable session resumption tickets so leaf certificate rotations take effect immediately.
        config.session_storage = Arc::new(rustls::server::NoServerSessionStorage {});
        config.send_tls13_tickets = 0;

        Ok(Self {
            resolver,
            config: Arc::new(config),
        })
    }

    /// Atomically replaces the active leaf certificate for all subsequent TLS handshakes.
    pub(crate) fn replace(&self, bundle: &CertifiedKeyPem) -> Result<(), String> {
        let fresh = parse_certified_key(bundle)?;
        let mut guard = self
            .resolver
            .current
            .write()
            .map_err(|_| "TLS resolver lock poisoned".to_owned())?;
        *guard = Some(fresh);
        Ok(())
    }

    /// Returns `true` once a valid certificate bundle is loaded.
    pub(crate) fn has_certificate(&self) -> bool {
        self.resolver
            .current
            .read()
            .map(|g| g.is_some())
            .unwrap_or(false)
    }

    pub(crate) fn server_config(&self) -> Arc<rustls::ServerConfig> {
        Arc::clone(&self.config)
    }
}

fn parse_certified_key(bundle: &CertifiedKeyPem) -> Result<Arc<CertifiedKey>, String> {
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(bundle.chain_pem.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("parse leaf certificate chain PEM: {err}"))?;
    if chain.is_empty() {
        return Err("leaf certificate chain PEM is empty".to_owned());
    }
    let key = PrivateKeyDer::from_pem_slice(bundle.key_pem.as_bytes())
        .map_err(|err| format!("parse leaf private key PEM: {err}"))?;
    let provider = rustls::crypto::ring::default_provider();
    let certified = CertifiedKey::from_der(chain, key, &provider)
        .map_err(|err| format!("build rustls CertifiedKey: {err}"))?;
    certified
        .keys_match()
        .map_err(|err| format!("leaf certificate and private key mismatch: {err}"))?;
    Ok(Arc::new(certified))
}
