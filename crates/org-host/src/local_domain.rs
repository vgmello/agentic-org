//! Live Main HQ local-domain ingress controller (`https://agentic-org.internal`, ADR-0046).
//!
//! Coordinates:
//! - the `LocalIngressPlatform` bridge to `org_platform_host::local_ingress`,
//! - the embedded RFC 1035 responder (`127.0.0.2:5353`),
//! - the `SCM_RIGHTS` FD-bridge lease (`:443`, `:80`) + optional legacy Tier-1 redirect socket,
//! - live `web::Supervisor` + `web_tls::Renewal` swap WITHOUT restarting `agentic-org-office`.

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_host_control::listen::{Hsts, ListenConfig};
use org_host_control::local_domain::{LocalDomainPrepareResult, LocalDomainView};
use org_host_control::WebState;
use org_local_ingress::bootstrap::{
    self, InstallSpec, LocalIngressPlatform, PlatformError, PlatformStatus, PortConflict,
    PreflightReport, UninstallSpec,
};
use org_local_ingress::dns::DnsServer;
use org_local_ingress::fd_bridge::{self, BridgeLease};
use org_proto::{ApiError, ErrorCode};

use crate::cloexec::SPAWN_LOCK;
use crate::control_listener::Handler;
use crate::host_secrets::HostSecrets;
use crate::hostdb::WebTlsStore;
use crate::instance::registry::Instance;
use crate::{host_log, sync, web, web_tls};

const BRIDGE_CONNECT_RETRY_TIMEOUT: Duration = Duration::from_secs(3);
const SWAP_STOP_GRACE: Duration = Duration::from_secs(5);

/// Host OS adapter implementing `org_local_ingress::bootstrap::LocalIngressPlatform` via
/// `org_platform_host::local_ingress`.
pub struct HostOsPlatform;

impl LocalIngressPlatform for HostOsPlatform {
    fn preflight(&self) -> Result<PreflightReport, PlatformError> {
        org_platform_host::local_ingress::preflight()
            .map(map_preflight)
            .map_err(map_err)
    }

    fn install(&self, spec: &InstallSpec) -> Result<(), PlatformError> {
        let host_spec = org_platform_host::local_ingress::InstallSpec {
            ca_cert_pem: spec.ca_cert_pem.clone(),
            target_user: spec.target_user.clone(),
            target_group: spec.target_group.clone(),
            agentic_org_bin: spec.agentic_org_bin.clone(),
            bridge_socket_path: spec.bridge_socket_path.clone(),
        };
        org_platform_host::local_ingress::install(&host_spec).map_err(map_err)
    }

    fn uninstall(&self, spec: &UninstallSpec) -> Result<(), PlatformError> {
        let host_spec = org_platform_host::local_ingress::UninstallSpec {
            bridge_socket_path: spec.bridge_socket_path.clone(),
        };
        org_platform_host::local_ingress::uninstall(&host_spec).map_err(map_err)
    }

    fn status(&self, bridge_socket_path: &Path) -> Result<PlatformStatus, PlatformError> {
        org_platform_host::local_ingress::status(bridge_socket_path)
            .map(|st| PlatformStatus {
                dns_configured: st.dns_configured,
                socket_activation_installed: st.socket_activation_installed,
                socket_activation_active: st.socket_activation_active,
                ca_trusted: st.ca_trusted,
                bridge_socket_present: st.bridge_socket_present,
                detail: st.detail,
            })
            .map_err(map_err)
    }

    fn check_port_conflicts(&self) -> Result<Vec<PortConflict>, PlatformError> {
        org_platform_host::local_ingress::check_port_conflicts()
            .map(|v| v.into_iter().map(map_conflict).collect())
            .map_err(map_err)
    }
}

fn map_conflict(c: org_platform_host::local_ingress::PortConflict) -> PortConflict {
    PortConflict {
        port: c.port,
        address: c.address,
        detail: c.detail,
    }
}

fn map_preflight(r: org_platform_host::local_ingress::PreflightReport) -> PreflightReport {
    PreflightReport {
        ok: r.ok,
        conflicts: r.conflicts.into_iter().map(map_conflict).collect(),
        issues: r.issues,
        notes: r.notes,
    }
}

fn map_err(err: org_platform_host::local_ingress::PlatformError) -> PlatformError {
    match err {
        org_platform_host::local_ingress::PlatformError::Unsupported(s) => {
            PlatformError::Unsupported(s)
        }
        org_platform_host::local_ingress::PlatformError::PreflightFailed(r) => {
            PlatformError::PreflightFailed(map_preflight(r))
        }
        org_platform_host::local_ingress::PlatformError::HeadlessFallbackRequired {
            command,
            reason,
        } => PlatformError::HeadlessFallbackRequired { command, reason },
        org_platform_host::local_ingress::PlatformError::ElevationCancelled => {
            PlatformError::ElevationCancelled
        }
        org_platform_host::local_ingress::PlatformError::Failed(s) => PlatformError::Failed(s),
    }
}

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
}

#[derive(Default)]
struct LiveWebRuntime {
    template: Option<WebSwapTemplate>,
    web: Option<web::Supervisor>,
    tls_renewal: Option<web_tls::Renewal>,
    dns: Option<DnsServer>,
    bridge_lease: Option<BridgeLease>,
    redirect_http_active: bool,
    redirect_legacy_port: Option<u16>,
    stopped: bool,
}

/// Owns the running `web::Supervisor`, `web_tls::Renewal`, embedded split-DNS responder, and
/// `SCM_RIGHTS` FD-bridge lease so `Host` can shut them down cleanly and `Service` can live-swap
/// between Tier-1 loopback HTTP and Tier-2 `https://agentic-org.internal` without restarting any
/// office worker.
pub(crate) struct LocalDomainController {
    bridge_socket_path: PathBuf,
    swap_lock: Mutex<()>,
    runtime: Mutex<LiveWebRuntime>,
}

impl LocalDomainController {
    pub(crate) fn new(runtime_dir: &Path) -> Self {
        Self {
            bridge_socket_path: runtime_dir.join(org_local_ingress::FD_BRIDGE_SOCKET_NAME),
            swap_lock: Mutex::new(()),
            runtime: Mutex::new(LiveWebRuntime::default()),
        }
    }

    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) fn web_ended(&self) -> Option<bool> {
        sync::lock(&self.runtime).web.as_ref().map(|w| w.ended())
    }

    /// Installs the initial web supervisor, renewal thread, and (when configured for Tier-2
    /// local-domain) the embedded DNS responder + FD-bridge listeners + legacy redirect listener.
    pub(crate) fn start_initial(
        &self,
        template: Option<WebSwapTemplate>,
        listen: Option<ListenConfig>,
        legacy_listen: Option<ListenConfig>,
        web_tls: Option<Arc<web_tls::WebTls>>,
        held_first: Option<TcpListener>,
    ) -> std::io::Result<()> {
        let Some(tpl) = template else {
            return Ok(());
        };

        let tls_renewal = start_renewal_with(&web_tls, &tpl.on_tls_renew)?;

        let (dns, bridge_lease, held_listeners, redirect_http_active, redirect_legacy_port) =
            if listen.as_ref().is_some_and(ListenConfig::is_local_domain) {
                let dns = match DnsServer::start(org_local_ingress::dns_listen_addr()) {
                    Ok(server) => Some(server),
                    Err(err) => {
                        host_log::log(&format!(
                            "local-domain DNS responder failed to bind 127.0.0.2:5353: {err}"
                        ));
                        None
                    }
                };
                match request_bridge_with_retry(&self.bridge_socket_path) {
                    Ok(lease) => {
                        let primary = lease.https.try_clone()?;
                        let http_redirect = lease.http.try_clone()?;
                        let (legacy_redirect, legacy_port) = bind_legacy_redirect(&legacy_listen);
                        let listeners = web::WebListeners {
                            primary,
                            http_redirect: Some(http_redirect),
                            legacy_redirect,
                        };
                        (dns, Some(lease), Some(listeners), true, legacy_port)
                    }
                    Err(err) => {
                        host_log::log(&format!(
                            "local-domain FD bridge unavailable at startup: {err}"
                        ));
                        (dns, None, None, false, None)
                    }
                }
            } else {
                (None, None, None, false, None)
            };

        let web = listen.and_then(|listen_cfg| {
            let can_start = !listen_cfg.is_local_domain() || held_listeners.is_some();
            if !can_start {
                *sync::lock(&tpl.gateway_state) = WebState::Failed;
                return None;
            }
            spawn_web_supervisor(&tpl, listen_cfg, web_tls, held_listeners, held_first)
        });

        let mut rt = sync::lock(&self.runtime);
        rt.template = Some(tpl);
        rt.web = web;
        rt.tls_renewal = tls_renewal;
        rt.dns = dns;
        rt.bridge_lease = bridge_lease;
        rt.redirect_http_active = redirect_http_active;
        rt.redirect_legacy_port = redirect_legacy_port;
        Ok(())
    }

    /// Signals the active web supervisor to stop immediately (first phase of `Host::stop`).
    pub(crate) fn stop_web(&self) {
        let mut rt = sync::lock(&self.runtime);
        rt.stopped = true;
        if let Some(web) = &rt.web {
            web.stop();
        }
    }

    /// Joins the active web supervisor, TLS renewal thread, DNS server, drops the FD bridge
    /// lease, and clears the swap template (breaking the `Service` cycle) by `until`.
    pub(crate) fn join_by(&self, until: Instant) {
        let _swap = sync::lock(&self.swap_lock);
        let (template, web, renewal, dns, lease) = {
            let mut rt = sync::lock(&self.runtime);
            rt.stopped = true;
            rt.redirect_http_active = false;
            rt.redirect_legacy_port = None;
            (
                rt.template.take(),
                rt.web.take(),
                rt.tls_renewal.take(),
                rt.dns.take(),
                rt.bridge_lease.take(),
            )
        };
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
        drop(template);
    }

    /// Builds a secret-free status snapshot combining host runtime state and OS adapter state.
    pub(crate) fn status(
        &self,
        active_listen: Option<&ListenConfig>,
        tls_store: Option<&dyn WebTlsStore>,
        headless_fallback_command: Option<String>,
        extra_issues: Vec<String>,
    ) -> LocalDomainView {
        let (dns_running, redirect_http_active, redirect_legacy_port) = {
            let rt = sync::lock(&self.runtime);
            (
                rt.dns.is_some(),
                rt.redirect_http_active,
                rt.redirect_legacy_port,
            )
        };
        let enabled = active_listen.is_some_and(ListenConfig::is_local_domain);
        let active_origin = active_listen
            .map(|l| l.origin().as_str().to_owned())
            .unwrap_or_default();

        let (ca_fingerprint, leaf_fingerprint) = stored_fingerprints(tls_store);
        let mut issues = extra_issues;
        let os_status = match bootstrap::status(&HostOsPlatform, &self.bridge_socket_path) {
            Ok(st) => st,
            Err(err) => {
                issues.push(err.to_string());
                PlatformStatus {
                    dns_configured: false,
                    socket_activation_installed: false,
                    socket_activation_active: false,
                    ca_trusted: false,
                    bridge_socket_present: self.bridge_socket_path.exists(),
                    detail: Vec::new(),
                }
            }
        };

        LocalDomainView {
            enabled,
            domain: org_local_ingress::LOCAL_DOMAIN.to_owned(),
            origin: org_local_ingress::LOCAL_ORIGIN.to_owned(),
            active_origin,
            dns_running,
            redirect_http_active,
            redirect_legacy_port,
            ca_fingerprint,
            leaf_fingerprint,
            os_dns_configured: os_status.dns_configured,
            os_socket_activation_installed: os_status.socket_activation_installed,
            os_socket_activation_active: os_status.socket_activation_active,
            os_ca_trusted: os_status.ca_trusted,
            bridge_socket_present: os_status.bridge_socket_present,
            headless_fallback_command,
            issues,
        }
    }

    /// Ensures the Local Root CA exists in `HostSecrets` and returns ONLY its public PEM cert
    /// and FD-holder metadata for privileged OS setup (`sudo agentic-org domain enable`).
    pub(crate) fn prepare(
        &self,
        tls_store: &dyn WebTlsStore,
        secrets: &dyn HostSecrets,
    ) -> Result<LocalDomainPrepareResult, ApiError> {
        let now = web_tls::now()
            .ok_or_else(|| ApiError::new(ErrorCode::Unavailable, "clock unavailable"))?;
        let (ca_cert_pem, ca_fp) = web_tls::WebTls::ensure_local_ca(tls_store, secrets, now)
            .map_err(|msg| ApiError::new(ErrorCode::StorageError, msg))?;
        let (target_user, target_group) = current_account_user_group()?;
        Ok(LocalDomainPrepareResult {
            ca_cert_pem,
            ca_fingerprint: web_tls::hex(&ca_fp),
            bridge_socket_path: self.bridge_socket_path.to_string_lossy().into_owned(),
            target_user,
            target_group,
        })
    }

    /// Enables `https://agentic-org.internal` and performs a live `web::Supervisor` swap without
    /// restarting `agentic-org-office`.
    pub(crate) fn enable(
        &self,
        instance: &Instance,
        tls_store: Arc<dyn WebTlsStore>,
        secrets: Arc<dyn HostSecrets>,
        skip_os_install: bool,
        on_swapped: impl FnOnce(ListenConfig, Option<Arc<web_tls::WebTls>>),
    ) -> Result<LocalDomainView, ApiError> {
        let _swap = sync::lock(&self.swap_lock);
        let tpl = {
            let rt = sync::lock(&self.runtime);
            if rt.stopped {
                return Err(ApiError::new(ErrorCode::Unavailable, "host is stopping"));
            }
            rt.template.clone().ok_or_else(|| {
                ApiError::new(
                    ErrorCode::Unavailable,
                    "web supervisor is not configured on this host",
                )
            })?
        };
        let now = web_tls::now()
            .ok_or_else(|| ApiError::new(ErrorCode::Unavailable, "clock unavailable"))?;

        let (ca_cert_pem, ca_fp) = web_tls::WebTls::ensure_local_ca(&*tls_store, &*secrets, now)
            .map_err(|msg| ApiError::new(ErrorCode::StorageError, msg))?;

        if !skip_os_install {
            let (target_user, target_group) = current_account_user_group()?;
            let agentic_org_bin = std::env::current_exe().map_err(|err| {
                ApiError::new(
                    ErrorCode::Unavailable,
                    format!("cannot resolve agentic-org executable: {err}"),
                )
            })?;
            let spec = InstallSpec {
                ca_cert_pem: ca_cert_pem.clone(),
                target_user,
                target_group,
                agentic_org_bin,
                bridge_socket_path: self.bridge_socket_path.clone(),
            };
            match bootstrap::enable(&HostOsPlatform, &spec) {
                Ok(_) => {}
                Err(PlatformError::HeadlessFallbackRequired { command, reason }) => {
                    let current = instance.browser().ok().flatten();
                    return Ok(self.status(
                        current.as_ref(),
                        Some(&*tls_store),
                        Some(command),
                        vec![reason],
                    ));
                }
                Err(PlatformError::PreflightFailed(report)) => {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        PlatformError::PreflightFailed(report).to_string(),
                    ));
                }
                Err(PlatformError::ElevationCancelled) => {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "privilege elevation was cancelled",
                    ));
                }
                Err(err) => {
                    return Err(ApiError::new(ErrorCode::Unavailable, err.to_string()));
                }
            }
        }

        web_tls::WebTls::install_local_ca_leaf(&*tls_store, &*secrets, &ca_cert_pem, &ca_fp, now)
            .map_err(|msg| ApiError::new(ErrorCode::StorageError, msg))?;

        let local_listen = ListenConfig::local_domain(Hsts::Off);
        let new_tls = web_tls::WebTls::start(
            Arc::clone(&tls_store),
            Arc::clone(&secrets),
            local_listen.origin().clone(),
            None,
            now,
        )
        .map_err(|why| ApiError::new(ErrorCode::StorageError, why.0))?;

        // Ensure embedded DNS responder is running on 127.0.0.2:5353.
        let need_dns = sync::lock(&self.runtime).dns.is_none();
        let new_dns = if need_dns {
            Some(
                DnsServer::start(org_local_ingress::dns_listen_addr()).map_err(|err| {
                    ApiError::new(
                        ErrorCode::Unavailable,
                        format!("failed to bind split-DNS responder on 127.0.0.2:5353: {err}"),
                    )
                })?,
            )
        } else {
            None
        };

        // Acquire :443 and :80 from PID 1-activated FD holder BEFORE tearing down Tier-1!
        let lease = request_bridge_with_retry(&self.bridge_socket_path).map_err(|err| {
            ApiError::new(
                ErrorCode::Unavailable,
                format!("failed to obtain :443/:80 listeners from FD holder: {err}"),
            )
        })?;
        let primary = lease.https.try_clone().map_err(|err| {
            ApiError::new(
                ErrorCode::Unavailable,
                format!("clone :443 listener: {err}"),
            )
        })?;
        let http_redirect = lease.http.try_clone().map_err(|err| {
            ApiError::new(ErrorCode::Unavailable, format!("clone :80 listener: {err}"))
        })?;

        let legacy_listen = instance
            .enable_local_domain(&local_listen)
            .map_err(|err| ApiError::new(ErrorCode::Conflict, err.to_string()))?;

        // Stop old Tier-1 web supervisor + renewal so its Tier-1 port frees cleanly.
        let (old_web, old_renewal, old_lease) = {
            let mut rt = sync::lock(&self.runtime);
            (rt.web.take(), rt.tls_renewal.take(), rt.bridge_lease.take())
        };
        let stop_until = Instant::now() + SWAP_STOP_GRACE;
        if let Some(old_web) = old_web {
            let _ = old_web.join_by(stop_until);
        }
        if let Some(old_renewal) = old_renewal {
            let _ = old_renewal.join_by(stop_until);
        }
        drop(old_lease);

        let (legacy_redirect, legacy_port) = bind_legacy_redirect(&legacy_listen);
        let new_renewal = start_renewal_with(&Some(Arc::clone(&new_tls)), &tpl.on_tls_renew)
            .map_err(|err| {
                ApiError::new(
                    ErrorCode::Unavailable,
                    format!("failed to start TLS renewal thread: {err}"),
                )
            })?;

        on_swapped(local_listen.clone(), Some(Arc::clone(&new_tls)));

        let listeners = web::WebListeners {
            primary,
            http_redirect: Some(http_redirect),
            legacy_redirect,
        };
        let new_web = spawn_web_supervisor(
            &tpl,
            local_listen.clone(),
            Some(new_tls),
            Some(listeners),
            None,
        );

        {
            let mut rt = sync::lock(&self.runtime);
            rt.web = new_web;
            rt.tls_renewal = new_renewal;
            if let Some(dns) = new_dns {
                rt.dns = Some(dns);
            }
            rt.bridge_lease = Some(lease);
            rt.redirect_http_active = true;
            rt.redirect_legacy_port = legacy_port;
        }

        Ok(self.status(Some(&local_listen), Some(&*tls_store), None, Vec::new()))
    }

    /// Reverts back to the saved Tier-1 loopback HTTP listener without restarting
    /// `agentic-org-office` and tears down OS local-domain artifacts.
    pub(crate) fn disable(
        &self,
        instance: &Instance,
        tls_store: Option<&dyn WebTlsStore>,
        skip_os_uninstall: bool,
        on_swapped: impl FnOnce(ListenConfig, Option<Arc<web_tls::WebTls>>),
    ) -> Result<LocalDomainView, ApiError> {
        let _swap = sync::lock(&self.swap_lock);
        let tpl = {
            let rt = sync::lock(&self.runtime);
            if rt.stopped {
                return Err(ApiError::new(ErrorCode::Unavailable, "host is stopping"));
            }
            rt.template.clone().ok_or_else(|| {
                ApiError::new(
                    ErrorCode::Unavailable,
                    "web supervisor is not configured on this host",
                )
            })?
        };

        let tier1 = instance
            .disable_local_domain()
            .map_err(|err| ApiError::new(ErrorCode::Conflict, err.to_string()))?;

        let (old_web, old_renewal, old_dns, old_lease) = {
            let mut rt = sync::lock(&self.runtime);
            rt.redirect_http_active = false;
            rt.redirect_legacy_port = None;
            (
                rt.web.take(),
                rt.tls_renewal.take(),
                rt.dns.take(),
                rt.bridge_lease.take(),
            )
        };
        let stop_until = Instant::now() + SWAP_STOP_GRACE;
        if let Some(old_web) = old_web {
            let _ = old_web.join_by(stop_until);
        }
        if let Some(old_renewal) = old_renewal {
            let _ = old_renewal.join_by(stop_until);
        }
        if let Some(old_dns) = old_dns {
            old_dns.stop();
        }
        drop(old_lease);

        on_swapped(tier1.clone(), None);

        let new_web = spawn_web_supervisor(&tpl, tier1.clone(), None, None, None);
        {
            let mut rt = sync::lock(&self.runtime);
            rt.web = new_web;
        }

        let mut headless = None;
        let mut issues = Vec::new();
        if !skip_os_uninstall {
            let spec = UninstallSpec {
                bridge_socket_path: self.bridge_socket_path.clone(),
            };
            match bootstrap::disable(&HostOsPlatform, &spec) {
                Ok(()) => {}
                Err(PlatformError::HeadlessFallbackRequired { command, reason }) => {
                    headless = Some(command);
                    issues.push(reason);
                }
                Err(err) => {
                    issues.push(err.to_string());
                }
            }
        }

        Ok(self.status(Some(&tier1), tls_store, headless, issues))
    }
}

fn start_renewal_with(
    web_tls: &Option<Arc<web_tls::WebTls>>,
    on_tls_renew: &Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<Option<web_tls::Renewal>> {
    let Some(tls) = web_tls else {
        return Ok(None);
    };
    let announce = Arc::clone(on_tls_renew);
    let renewal = web_tls::start_renewal(
        Arc::clone(tls),
        web_tls::RENEW_EVERY,
        Box::new(move || announce()),
    )?;
    Ok(Some(renewal))
}

fn spawn_web_supervisor(
    tpl: &WebSwapTemplate,
    listen: ListenConfig,
    tls: Option<Arc<web_tls::WebTls>>,
    held_listeners: Option<web::WebListeners>,
    held_first: Option<TcpListener>,
) -> Option<web::Supervisor> {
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
    match web::Supervisor::start(
        cfg,
        held_first,
        Arc::clone(&tpl.handler),
        Arc::clone(&tpl.gateway_state),
        Arc::clone(&tpl.eligible),
    ) {
        Ok(sup) => Some(sup),
        Err(error) => {
            *sync::lock(&tpl.gateway_state) = WebState::Failed;
            host_log::log(&format!(
                "browser service not started: {}",
                host_log::untrusted(&error.to_string())
            ));
            None
        }
    }
}

fn request_bridge_with_retry(socket_path: &Path) -> std::io::Result<BridgeLease> {
    let deadline = Instant::now() + BRIDGE_CONNECT_RETRY_TIMEOUT;
    loop {
        match fd_bridge::request_listeners(socket_path, Duration::from_secs(2), &SPAWN_LOCK) {
            Ok(lease) => return Ok(lease),
            Err(err) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
                let _ = err;
            }
            Err(err) => return Err(err),
        }
    }
}

fn bind_legacy_redirect(legacy: &Option<ListenConfig>) -> (Option<TcpListener>, Option<u16>) {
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

fn stored_fingerprints(tls_store: Option<&dyn WebTlsStore>) -> (Option<String>, Option<String>) {
    let Some(stored) = tls_store.and_then(|s| s.web_tls_pair().ok().flatten()) else {
        return (None, None);
    };
    let leaf = Some(web_tls::leaf_fingerprint(&stored.cert_pem));
    let ca = if stored.source == web_tls::Source::LocalCa {
        org_local_ingress::pki::ca_cert_from_chain(&stored.cert_pem)
            .ok()
            .map(|(_, fp)| web_tls::Fingerprint(fp).to_string())
    } else {
        None
    };
    (ca, leaf)
}

fn current_account_user_group() -> Result<(String, String), ApiError> {
    let uid = org_platform::posix::effective_uid();
    let entry = org_platform::posix::account_by_uid(uid)
        .map_err(|_| ApiError::new(ErrorCode::Unavailable, "cannot inspect OS user account"))?
        .ok_or_else(|| ApiError::new(ErrorCode::Unavailable, "OS user account not found"))?;
    let user = entry
        .name
        .and_then(|n| n.into_string().ok())
        .ok_or_else(|| ApiError::new(ErrorCode::Unavailable, "OS username is not UTF-8"))?;
    let group = std::process::Command::new("/usr/bin/id")
        .arg("-gn")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|g| !g.is_empty())
        .unwrap_or_else(|| entry.gid.to_string());
    Ok((user, group))
}
