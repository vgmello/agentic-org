//! Eligibility, Unix ingress binding, supervisor spawn, and teardown helpers for live
//! Tier-1 <-> Tier-2 (`LocalRouterUnix`) web swaps (`ADR-0047`).

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_host_control::listen::{ListenConfig, ListenMode};
use org_host_control::WebState;
use org_proto::{ApiError, ErrorCode};
use org_socket::local::LocalListener;

use crate::cloexec::SPAWN_LOCK;
use crate::control_listener::Handler;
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

pub(super) const SWAP_STOP_GRACE: Duration = Duration::from_secs(5);

fn read_browser_config(instance: &Instance) -> Result<ListenConfig, ApiError> {
    instance
        .browser()
        .map_err(|_| ApiError::new(ErrorCode::StorageError, "could not read browser config"))?
        .ok_or_else(|| ApiError::new(ErrorCode::Conflict, "no browser listener is reserved"))
}

/// Checks that `instance`'s browser listener is eligible to enable local-domain ingress
/// (Tier-1 local HTTP or already Tier-2 `LocalRouterUnix`).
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

/// Binds this HQ's owner-only `0600` Unix ingress socket (`<run>/web-ingress.sock`) plus optional
/// legacy Tier-1 redirect listener, cloning the Unix FD for confined `agentic-org-web`.
pub(super) fn bind_unix_ingress(
    socket_path: &Path,
    legacy_listen: &Option<ListenConfig>,
) -> Result<(LocalListener, web::WebListeners, Option<u16>), ApiError> {
    let local = {
        let _fence = sync::lock(&SPAWN_LOCK);
        LocalListener::bind(socket_path).map_err(|err| {
            ApiError::new(
                ErrorCode::Unavailable,
                format!("bind web-ingress Unix socket: {err}"),
            )
        })?
    };
    let primary_fd = local.try_clone_raw().map_err(|err| {
        ApiError::new(
            ErrorCode::Unavailable,
            format!("clone web-ingress Unix socket fd: {err}"),
        )
    })?;
    let (legacy_redirect, legacy_port) = bind_legacy_redirect(legacy_listen);
    let listeners = web::WebListeners {
        primary: web::PrimaryListenerFd::Unix(primary_fd),
        legacy_redirect,
    };
    Ok((local, listeners, legacy_port))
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
    unix_listener: Option<LocalListener>,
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
    drop(unix_listener);
}
