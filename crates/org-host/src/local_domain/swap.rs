//! Eligibility, CA verification, FD-bridge acquisition, supervisor spawn, and teardown helpers
//! for live Tier-1 <-> Tier-2 web swaps (ADR-0046).

use std::net::{IpAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_host_control::listen::{ListenConfig, ListenMode};
use org_host_control::WebState;
use org_local_ingress::bootstrap::LocalIngressTarget;
use org_local_ingress::dns::DnsServer;
use org_local_ingress::fd_bridge::{self, BridgeLease};
use org_proto::{ApiError, ErrorCode};

use crate::cloexec::SPAWN_LOCK;
use crate::control_listener::Handler;
use crate::host_secrets::HostSecrets;
use crate::hostdb::WebTlsStore;
use crate::instance::registry::Instance;
use crate::{host_log, sync, web, web_tls};

/// Immutable pieces captured once at host startup to reconstruct `web::Configuration` during
/// live Tier-1 <-> Tier-2 supervisor swaps without restarting `agentic-org-office`.
#[derive(Clone)]
pub(crate) struct WebSwapTemplate {
    pub program: PathBuf,
    pub instance: String,
    pub runtime: PathBuf,
    pub check: crate::server_check::ServerCheck,
    pub critical_paths: Vec<PathBuf>,
    pub release: Option<org_host_control::web::WebRelease>,
    pub gateway_state: Arc<Mutex<WebState>>,
    pub handler: Arc<dyn Handler>,
    pub eligible: Arc<dyn Fn() -> bool + Send + Sync>,
    pub on_tls_renew: Arc<dyn Fn() + Send + Sync>,
    pub on_renewal_kept: Arc<dyn Fn(&'static str) + Send + Sync>,
    pub on_listen_swapped: Arc<dyn Fn(ListenConfig, Option<Arc<web_tls::WebTls>>) + Send + Sync>,
    pub current_tls: Arc<dyn Fn() -> Option<Arc<web_tls::WebTls>> + Send + Sync>,
}

pub(super) const BRIDGE_CONNECT_RETRY_TIMEOUT: Duration = Duration::from_secs(3);
pub(super) const SWAP_STOP_GRACE: Duration = Duration::from_secs(5);

fn read_browser_config(instance: &Instance) -> Result<ListenConfig, ApiError> {
    instance
        .browser()
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "could not read browser config"))?
        .ok_or_else(|| ApiError::new(ErrorCode::Conflict, "no browser listener is reserved"))
}

/// Checks that `instance`'s browser listener is eligible to enable local-domain ingress
/// (Tier-1 local HTTP or already Tier-2 local-domain) BEFORE any secret, DB, or OS mutation.
pub(super) fn check_enable_eligibility(instance: &Instance) -> Result<ListenConfig, ApiError> {
    let current = read_browser_config(instance)?;
    if current.is_local_domain()
        || (current.allows_local_authless() && current.scheme() != ListenMode::Https)
    {
        return Ok(current);
    }
    Err(ApiError::new(
        ErrorCode::Conflict,
        "local-domain transition requires a Tier-1 local HTTP listener",
    ))
}

/// Checks that `instance` can cleanly revert to Tier-1 loopback HTTP.
pub(super) fn check_disable_eligibility(instance: &Instance) -> Result<ListenConfig, ApiError> {
    let current = read_browser_config(instance)?;
    if !current.is_local_domain() && current.scheme() == ListenMode::Https {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "local-domain disable is only valid for local-domain or Tier-1 HTTP listeners",
        ));
    }
    if current.is_local_domain()
        && instance
            .legacy_browser()
            .map_err(|_| ApiError::new(ErrorCode::StorageError, "could not read browser config"))?
            .is_none()
    {
        return Err(ApiError::new(
            ErrorCode::Conflict,
            "no saved Tier-1 loopback listener to restore",
        ));
    }
    Ok(current)
}

/// Resolves the Local Root CA for `enable`: verifies `expected_ca_fingerprint` fail-closed when
/// provided (never minting a second CA), or ensures one idempotently for `domain`.
pub(super) fn resolve_local_ca(
    tls_store: &dyn WebTlsStore,
    secrets: &dyn HostSecrets,
    domain: &str,
    expected_ca_fingerprint: Option<&str>,
    now: i64,
) -> Result<(String, [u8; 32]), ApiError> {
    match expected_ca_fingerprint {
        Some(expected) => web_tls::verify_expected_local_ca(tls_store, secrets, expected)
            .map_err(|msg| ApiError::new(ErrorCode::Conflict, msg)),
        None => web_tls::ensure_local_ca(tls_store, secrets, domain, now)
            .map_err(|msg| ApiError::new(ErrorCode::StorageError, msg)),
    }
}

pub(super) fn non_default_instance_name(instance: &Instance) -> Option<String> {
    let name = instance.name();
    (name != "default").then(|| name.to_owned())
}

/// Derives the local-ingress target for an already-enabled Tier-2 listener.
pub(super) fn target_from_listen(
    instance_name: Option<String>,
    listen: &ListenConfig,
    saved_dns_port: Option<u16>,
) -> LocalIngressTarget {
    let domain = ListenConfig::local_domain_host(listen.origin())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            org_local_ingress::instance_domain(instance_name.as_deref())
                .unwrap_or_else(|_| org_local_ingress::LOCAL_DOMAIN.to_owned())
        });
    let loopback_ip = match listen.address() {
        IpAddr::V4(v4) => v4,
        IpAddr::V6(_) => org_local_ingress::LOOPBACK_IP,
    };
    let slot = org_local_ingress::slot_from_loopback_ip(loopback_ip)
        .unwrap_or(org_local_ingress::DEFAULT_SLOT);
    let dns_port =
        saved_dns_port.unwrap_or_else(|| org_local_ingress::slot_preferred_dns_port(slot));
    LocalIngressTarget {
        instance_name,
        domain,
        loopback_ip,
        dns_port,
        slot,
    }
}

/// Allocates or reuses the deterministic slot-symmetry [`LocalIngressTarget`] for `instance`.
/// Always re-verifies any cached `prepared` target against live sibling allocations so a slot
/// claimed by another instance after a cancelled/failed enable never collides.
pub(super) fn allocate_instance_target(
    instance: &Instance,
    current: &ListenConfig,
    prepared: Option<&LocalIngressTarget>,
) -> Result<LocalIngressTarget, ApiError> {
    let instance_name = non_default_instance_name(instance);
    if current.is_local_domain() {
        return Ok(target_from_listen(
            instance_name,
            current,
            instance.local_domain_dns_port().ok().flatten(),
        ));
    }
    let (used_slots, used_ports) = instance.sibling_local_domain_allocations();
    if let Some(cached) = prepared {
        if !used_slots.contains(&cached.slot) && !used_ports.contains(&cached.dns_port) {
            return Ok(cached.clone());
        }
    }
    let domain = org_local_ingress::instance_domain(instance_name.as_deref())
        .map_err(|msg| ApiError::new(ErrorCode::Conflict, msg))?;
    let used_ips: Vec<std::net::Ipv4Addr> = used_slots
        .into_iter()
        .map(org_local_ingress::slot_loopback_ip)
        .collect();
    let slot = org_local_ingress::pick_slot(instance_name.as_deref(), &used_ips)
        .map_err(|msg| ApiError::new(ErrorCode::Conflict, msg))?;
    let loopback_ip = org_local_ingress::slot_loopback_ip(slot);
    let preferred = org_local_ingress::slot_preferred_dns_port(slot);
    let dns_port = org_local_ingress::pick_free_dns_port(preferred, &used_ports)
        .ok_or_else(|| ApiError::new(ErrorCode::Unavailable, "no free local DNS port available"))?;
    Ok(LocalIngressTarget {
        instance_name,
        domain,
        loopback_ip,
        dns_port,
        slot,
    })
}

/// Fallback target used by `status()` / `disable()` when the instance is currently on Tier-1 HTTP.
pub(super) fn fallback_target_for_name(instance_name: Option<&str>) -> LocalIngressTarget {
    let named = instance_name.filter(|n| *n != "default").map(str::to_owned);
    let slot = if named.is_some() {
        org_local_ingress::FIRST_NAMED_SLOT
    } else {
        org_local_ingress::DEFAULT_SLOT
    };
    let domain = org_local_ingress::instance_domain(named.as_deref())
        .unwrap_or_else(|_| org_local_ingress::LOCAL_DOMAIN.to_owned());
    LocalIngressTarget {
        instance_name: named,
        domain,
        loopback_ip: org_local_ingress::slot_loopback_ip(slot),
        dns_port: org_local_ingress::slot_preferred_dns_port(slot),
        slot,
    }
}

pub(super) fn clone_bridge_listeners(
    lease: &BridgeLease,
    legacy_listen: &Option<ListenConfig>,
) -> Result<(web::WebListeners, Option<u16>), ApiError> {
    let primary = lease
        .https
        .try_clone()
        .map_err(|e| ApiError::new(ErrorCode::Unavailable, format!("clone :443 listener: {e}")))?;
    let http_redirect = lease
        .http
        .try_clone()
        .map_err(|e| ApiError::new(ErrorCode::Unavailable, format!("clone :80 listener: {e}")))?;
    let (legacy_redirect, legacy_port) = bind_legacy_redirect(legacy_listen);
    let listeners = web::WebListeners {
        primary,
        http_redirect: Some(http_redirect),
        legacy_redirect,
    };
    Ok((listeners, legacy_port))
}

pub(super) fn start_renewal_with(
    web_tls: &Option<Arc<web_tls::WebTls>>,
    on_tls_renew: &Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<Option<web_tls::Renewal>> {
    let Some(tls) = web_tls else {
        return Ok(None);
    };
    let announce = Arc::clone(on_tls_renew);
    web_tls::start_renewal(
        Arc::clone(tls),
        web_tls::RENEW_EVERY,
        Box::new(move || announce()),
    )
    .map(Some)
}

pub(super) fn spawn_web_supervisor(
    tpl: &WebSwapTemplate,
    listen: ListenConfig,
    tls: Option<Arc<web_tls::WebTls>>,
    held_listeners: Option<web::WebListeners>,
    held_first: Option<TcpListener>,
) -> Result<web::Supervisor, String> {
    let cfg = web::Configuration {
        program: tpl.program.clone(),
        instance: tpl.instance.clone(),
        runtime: tpl.runtime.clone(),
        listen,
        check: tpl.check.clone(),
        critical_paths: tpl.critical_paths.clone(),
        release: tpl.release.clone(),
        tls,
        held_listeners,
        on_renewal_kept: Some(Arc::clone(&tpl.on_renewal_kept)),
    };
    web::Supervisor::start(
        cfg,
        held_first,
        Arc::clone(&tpl.handler),
        Arc::clone(&tpl.gateway_state),
        Arc::clone(&tpl.eligible),
    )
    .map_err(|error| {
        *sync::lock(&tpl.gateway_state) = WebState::Failed;
        let sanitized = host_log::untrusted(&error.to_string());
        host_log::log(&format!("browser service not started: {sanitized}"));
        sanitized
    })
}

pub(super) fn request_bridge_with_retry(socket_path: &Path) -> std::io::Result<BridgeLease> {
    let deadline = Instant::now() + BRIDGE_CONNECT_RETRY_TIMEOUT;
    loop {
        match fd_bridge::request_listeners(socket_path, Duration::from_secs(2), &SPAWN_LOCK) {
            Ok(lease) => return Ok(lease),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(err) => return Err(err),
        }
    }
}

pub(super) fn bind_legacy_redirect(
    legacy: &Option<ListenConfig>,
) -> (Option<TcpListener>, Option<u16>) {
    let Some(cfg) = legacy else {
        return (None, None);
    };
    let _fence = sync::lock(&SPAWN_LOCK);
    match TcpListener::bind((cfg.address(), cfg.port())) {
        Ok(listener) => (Some(listener), Some(cfg.port())),
        Err(err) => {
            host_log::log(&format!(
                "legacy Tier-1 redirect port {} unavailable: {err}",
                cfg.port()
            ));
            (None, None)
        }
    }
}

pub(super) fn stop_handles_by(
    web: Option<web::Supervisor>,
    renewal: Option<web_tls::Renewal>,
    dns: Option<DnsServer>,
    lease: Option<BridgeLease>,
    until: Option<Instant>,
) {
    let until = until.unwrap_or_else(|| Instant::now() + SWAP_STOP_GRACE);
    if let Some(web) = web {
        if !web.join_by(until) {
            host_log::log("the browser web process's connection did not end with the host");
        }
    }
    if let Some(renewal) = renewal {
        if !renewal.join_by(until) {
            host_log::log("the TLS certificate's renewal did not end with the host");
        }
    }
    if let Some(dns) = dns {
        dns.stop();
    }
    drop(lease);
}

pub(super) fn stored_fingerprints(
    tls_store: Option<&dyn WebTlsStore>,
) -> (Option<String>, Option<String>) {
    let Some(stored) = tls_store.and_then(|s| s.web_tls_pair().ok().flatten()) else {
        return (None, None);
    };
    let leaf = Some(web_tls::leaf_fingerprint(&stored.cert_pem));
    let ca = (stored.source == web_tls::Source::LocalCa)
        .then(|| {
            org_local_ingress::pki::ca_cert_from_chain(&stored.cert_pem)
                .ok()
                .map(|(_, fp)| web_tls::Fingerprint(fp).to_string())
        })
        .flatten();
    (ca, leaf)
}
