//! Unprivileged per-HQ local-domain ingress controller (`ADR-0047`).
//!
//! Each HQ owns ONLY its own `0600` Unix socket (`<run>/web-ingress.sock`) and its own route file
//! (`<app_base>/local-ingress/routes/<slug>.json`). The shared machine-wide router (`127.0.0.2:443`,
//! `:80`, UDP DNS, and OS trust) is managed once per machine via `agentic-org domain enable` /
//! `agentic-org domain uninstall-router`.

mod platform;
mod swap;
#[cfg(test)]
mod tests;

pub use platform::HostOsPlatform;
pub(crate) use swap::WebSwapTemplate;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_host_control::listen::{Hsts, ListenConfig};
use org_host_control::local_domain::LocalDomainView;
use org_host_control::WebState;
use org_local_ingress::bootstrap::{self, LocalIngressTarget, PlatformStatus};
use org_local_ingress::registry::{
    load_route, load_state, register_route, unregister_route, HqRouteEntry,
};
use org_proto::{ApiError, ErrorCode};
use org_socket::local::LocalListener;

use crate::instance::registry::Instance;
use crate::{host_log, sync, web, web_tls};

use swap::{
    bind_unix_ingress, check_disable_eligibility, check_enable_eligibility, spawn_web_supervisor,
    start_renewal_with, stop_handles_by,
};

const BROWSER_SWAP_FLUSH_DELAY: Duration = Duration::from_millis(150);

fn unavail(msg: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::Unavailable, msg)
}

#[derive(Default)]
struct LiveWebRuntime {
    template: Option<WebSwapTemplate>,
    web: Option<web::Supervisor>,
    tls_renewal: Option<web_tls::Renewal>,
    unix_listener: Option<LocalListener>,
    redirect_legacy_port: Option<u16>,
    last_error: Option<String>,
    stopped: bool,
}

struct SwapGuard(Arc<AtomicBool>);
impl Drop for SwapGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct RollbackState {
    prev_listen: ListenConfig,
    prev_legacy: Option<ListenConfig>,
    prev_tls: Option<Arc<web_tls::WebTls>>,
}

/// Owns the running `web::Supervisor`, `web_tls::Renewal`, and per-HQ `web-ingress.sock`
/// listener for zero-privilege live Tier-1 <-> Tier-2 (`LocalRouterUnix`) swaps.
pub(crate) struct LocalDomainController {
    instance_id: String,
    route_slug: Result<String, String>,
    state_dir: PathBuf,
    ingress_socket_path: PathBuf,
    swap_in_progress: Arc<AtomicBool>,
    runtime: Mutex<LiveWebRuntime>,
}

impl LocalDomainController {
    pub(crate) fn new(
        runtime_dir: &Path,
        state_dir: PathBuf,
        instance_id: String,
        instance_name: Option<String>,
    ) -> Self {
        let route_slug = org_local_ingress::instance_route_slug(instance_name.as_deref());
        Self {
            instance_id,
            route_slug,
            state_dir,
            ingress_socket_path: runtime_dir.join(org_local_ingress::WEB_INGRESS_SOCKET_NAME),
            swap_in_progress: Arc::new(AtomicBool::new(false)),
            runtime: Mutex::new(LiveWebRuntime::default()),
        }
    }

    fn require_route_slug(&self) -> Result<&str, ApiError> {
        self.route_slug
            .as_deref()
            .map_err(|msg| ApiError::new(ErrorCode::Conflict, msg.clone()))
    }

    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) fn web_ended(&self) -> Option<bool> {
        sync::lock(&self.runtime).web.as_ref().map(|w| w.ended())
    }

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
        let mut unix_listener = None;
        let mut held_listeners = None;
        let mut redirect_legacy_port = None;

        if listen.as_ref().is_some_and(ListenConfig::is_local_domain) {
            match bind_unix_ingress(&self.ingress_socket_path, &legacy_listen) {
                Ok((local, listeners, legacy_port)) => {
                    unix_listener = Some(local);
                    held_listeners = Some(listeners);
                    redirect_legacy_port = legacy_port;
                    if let Err(err) = self.register_route_entry(&legacy_listen) {
                        host_log::log(&format!(
                            "local-domain route registration failed at startup: {err}"
                        ));
                    }
                }
                Err(err) => {
                    host_log::log(&format!(
                        "local-domain Unix ingress socket unavailable at startup: {}",
                        err.message
                    ));
                }
            }
        }

        let web = listen.and_then(|cfg| {
            if cfg.is_local_domain() && held_listeners.is_none() {
                *sync::lock(&tpl.gateway_state) = WebState::Failed;
                return None;
            }
            spawn_web_supervisor(&tpl, cfg, web_tls, held_listeners, held_first).ok()
        });
        let mut rt = sync::lock(&self.runtime);
        rt.template = Some(tpl);
        rt.web = web;
        rt.tls_renewal = tls_renewal;
        rt.unix_listener = unix_listener;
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

    /// Joins the active web supervisor, TLS renewal thread, drops the per-HQ `web-ingress.sock`
    /// listener (unlinking the socket so the router switcher immediately reports Stopped while
    /// preserving the registered route entry), and clears the swap template by `until`.
    pub(crate) fn join_by(&self, until: Instant) {
        let (template, web, renewal, unix_listener) = {
            let mut rt = sync::lock(&self.runtime);
            rt.stopped = true;
            rt.redirect_legacy_port = None;
            (
                rt.template.take(),
                rt.web.take(),
                rt.tls_renewal.take(),
                rt.unix_listener.take(),
            )
        };
        stop_handles_by(web, renewal, unix_listener, Some(until));
        drop(template);
    }

    /// Builds a secret-free status snapshot combining HQ route state and shared machine-router state.
    pub(crate) fn status(
        &self,
        active_listen: Option<&ListenConfig>,
        headless_fallback_command: Option<String>,
        extra_issues: Vec<String>,
    ) -> LocalDomainView {
        let pending = self.swap_in_progress.load(Ordering::Acquire);
        let (redirect_legacy_port, last_error) = {
            let rt = sync::lock(&self.runtime);
            (rt.redirect_legacy_port, rt.last_error.clone())
        };
        let uid = org_platform::posix::effective_uid();
        let machine_state = load_state(&self.state_dir, uid).ok().flatten();
        let base_domain = machine_state
            .as_ref()
            .map(|s| s.base_domain.clone())
            .unwrap_or_else(|| org_local_ingress::LOCAL_DOMAIN.to_owned());
        let dns_port = machine_state
            .as_ref()
            .map(|s| s.dns_port)
            .unwrap_or(org_local_ingress::DNS_PORT);
        let ca_fingerprint = machine_state
            .as_ref()
            .and_then(|s| s.ca_fingerprint.clone());
        let leaf_fingerprint = machine_state
            .as_ref()
            .and_then(|s| s.leaf_spki_sha256.clone());

        let mut issues = extra_issues;
        let enabled = active_listen.is_some_and(ListenConfig::is_local_domain);
        let (domain, route_registered) = match &self.route_slug {
            Ok(slug) => {
                let dom = active_listen
                    .and_then(|l| ListenConfig::local_domain_host(l.origin()).map(str::to_owned))
                    .unwrap_or_else(|| org_local_ingress::hostname_for_slug(slug, &base_domain));
                let reg = load_route(&self.state_dir, slug, uid)
                    .ok()
                    .flatten()
                    .is_some();
                (dom, reg)
            }
            Err(reason) => {
                issues.push(reason.clone());
                (String::new(), false)
            }
        };
        let active_origin = active_listen
            .map(|l| l.origin().as_str().to_owned())
            .unwrap_or_default();

        let target = LocalIngressTarget {
            domain: base_domain.clone(),
            loopback_ip: org_local_ingress::LOOPBACK_IP,
            dns_port,
        };
        let os_status = bootstrap::status(&HostOsPlatform, &target, &self.state_dir)
            .unwrap_or_else(|err| {
                issues.push(err.to_string());
                PlatformStatus::default()
            });

        let origin = if domain.is_empty() {
            String::new()
        } else {
            org_local_ingress::origin_for_domain(&domain)
        };

        LocalDomainView {
            enabled,
            domain,
            origin,
            active_origin,
            switcher_url: format!("https://{base_domain}/__hqs"),
            loopback_ip: Some(org_local_ingress::LOOPBACK_IP.to_string()),
            dns_port: Some(dns_port),
            redirect_legacy_port,
            ca_fingerprint,
            leaf_fingerprint,
            os_dns_configured: os_status.dns_configured,
            os_socket_activation_installed: os_status.socket_activation_installed,
            os_socket_activation_active: os_status.socket_activation_active,
            os_ca_trusted: os_status.ca_trusted,
            router_running: os_status.router_running,
            route_registered,
            headless_fallback_command,
            pending,
            last_error,
            issues,
        }
    }

    /// Synchronously registers this HQ with the shared machine router and live-swaps its
    /// `web::Supervisor` onto `LocalRouterUnix` (`<run>/web-ingress.sock`) with zero OS elevation.
    pub(crate) fn enable(&self, instance: &Instance) -> Result<LocalDomainView, ApiError> {
        self.run_sync_swap(|| self.enable_with_guard(instance))
    }

    /// Validates eligibility synchronously and performs the unprivileged live swap on a background
    /// thread so the browser HTTP response flushes cleanly first.
    pub(crate) fn start_enable_async(
        self: &Arc<Self>,
        instance: Arc<Instance>,
        active_listen: Option<ListenConfig>,
    ) -> Result<LocalDomainView, ApiError> {
        let _ = self.require_route_slug()?;
        check_enable_eligibility(&instance)?;
        self.require_machine_router_state()?;
        self.spawn_async_swap("local-domain-enable", active_listen.as_ref(), move |ctrl| {
            ctrl.enable_with_guard(&instance)
        })
    }

    /// Synchronously unregisters this HQ from the shared machine router and live-swaps back to
    /// Tier-1 loopback HTTP with zero OS elevation (never affects the shared router or sibling HQs).
    pub(crate) fn disable(&self, instance: &Instance) -> Result<LocalDomainView, ApiError> {
        self.run_sync_swap(|| self.disable_with_guard(instance))
    }

    /// Validates disable eligibility synchronously and runs the unprivileged live swap back to
    /// Tier-1 loopback HTTP on a background thread.
    pub(crate) fn start_disable_async(
        self: &Arc<Self>,
        instance: Arc<Instance>,
        active_listen: Option<ListenConfig>,
    ) -> Result<LocalDomainView, ApiError> {
        check_disable_eligibility(&instance)?;
        self.spawn_async_swap(
            "local-domain-disable",
            active_listen.as_ref(),
            move |ctrl| ctrl.disable_with_guard(&instance),
        )
    }

    fn run_sync_swap(
        &self,
        work: impl FnOnce() -> Result<LocalDomainView, ApiError>,
    ) -> Result<LocalDomainView, ApiError> {
        let guard = self.try_begin_swap()?;
        let res = work();
        drop(guard);
        res.map(|mut view| {
            view.pending = false;
            view
        })
    }

    fn spawn_async_swap(
        self: &Arc<Self>,
        name: &str,
        active_listen: Option<&ListenConfig>,
        work: impl FnOnce(&Self) -> Result<LocalDomainView, ApiError> + Send + 'static,
    ) -> Result<LocalDomainView, ApiError> {
        self.require_swap_template()?;
        let guard = self.try_begin_swap()?;
        let view = self.status(active_listen, None, Vec::new());
        let controller = Arc::clone(self);
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                let _guard = guard;
                std::thread::sleep(BROWSER_SWAP_FLUSH_DELAY);
                let res = work(&controller);
                controller.record_async_outcome(res);
            })
            .map_err(|err| unavail(format!("failed to spawn {name} worker: {err}")))?;
        Ok(view)
    }

    fn require_machine_router_state(
        &self,
    ) -> Result<org_local_ingress::registry::MachineIngressState, ApiError> {
        let uid = org_platform::posix::effective_uid();
        match load_state(&self.state_dir, uid) {
            Ok(Some(state)) if state.enabled => Ok(state),
            Ok(_) => Err(ApiError::new(
                ErrorCode::Conflict,
                "shared machine local router is not installed; run `agentic-org domain enable` in a terminal to install it once for this machine",
            )),
            Err(err) => Err(ApiError::new(
                ErrorCode::StorageError,
                format!("cannot read shared local-ingress state: {err}"),
            )),
        }
    }

    fn register_route_entry(&self, legacy_listen: &Option<ListenConfig>) -> Result<(), String> {
        let slug = self.route_slug.as_deref().map_err(Clone::clone)?;
        let uid = org_platform::posix::effective_uid();
        let entry = HqRouteEntry {
            instance_id: self.instance_id.clone(),
            instance_name: slug.to_owned(),
            upstream_socket: self.ingress_socket_path.clone(),
            legacy_http_url: legacy_listen
                .as_ref()
                .map(|l| l.origin().as_str().to_owned()),
        };
        register_route(&self.state_dir, &entry, uid)
    }

    fn enable_with_guard(&self, instance: &Instance) -> Result<LocalDomainView, ApiError> {
        let slug = self.require_route_slug()?;
        let prev_listen = check_enable_eligibility(instance)?;
        let state = self.require_machine_router_state()?;
        let tpl = self.require_swap_template()?;

        let domain = org_local_ingress::hostname_for_slug(slug, &state.base_domain);
        let local_listen = ListenConfig::local_domain_for(&domain, Hsts::Off)
            .map_err(|err| ApiError::new(ErrorCode::Conflict, err.to_string()))?;

        let rollback = RollbackState {
            prev_listen: prev_listen.clone(),
            prev_legacy: instance.legacy_browser().ok().flatten(),
            prev_tls: (tpl.current_tls)(),
        };
        let legacy = instance
            .enable_local_domain(&local_listen)
            .map_err(|err| ApiError::new(ErrorCode::Conflict, err.to_string()))?;

        // Stop current supervisor (releasing old Tier-1 port if legacy redirect wants to bind it,
        // or releasing existing `web-ingress.sock` if re-enabling idempotently).
        self.stop_active_web_and_unix();

        let (local, listeners, legacy_port) =
            match bind_unix_ingress(&self.ingress_socket_path, &legacy) {
                Ok(bound) => bound,
                Err(err) => {
                    self.restore_previous_runtime(instance, &tpl, rollback);
                    return Err(err);
                }
            };
        if let Err(err) = self.register_route_entry(&legacy) {
            drop(local);
            self.restore_previous_runtime(instance, &tpl, rollback);
            return Err(ApiError::new(
                ErrorCode::StorageError,
                format!("register HQ route: {err}"),
            ));
        }

        (tpl.on_listen_swapped)(local_listen.clone(), None);
        let new_web =
            match spawn_web_supervisor(&tpl, local_listen.clone(), None, Some(listeners), None) {
                Ok(sup) => sup,
                Err(err) => {
                    let _ = unregister_route(&self.state_dir, slug);
                    drop(local);
                    self.restore_previous_runtime(instance, &tpl, rollback);
                    return Err(unavail(format!(
                        "failed to start local-domain web supervisor: {err}"
                    )));
                }
            };

        self.install_enabled_runtime(new_web, local, legacy_port)?;
        Ok(self.status(Some(&local_listen), None, Vec::new()))
    }

    fn install_enabled_runtime(
        &self,
        new_web: web::Supervisor,
        local: LocalListener,
        legacy_port: Option<u16>,
    ) -> Result<(), ApiError> {
        let mut rt = sync::lock(&self.runtime);
        if rt.stopped {
            drop(rt);
            stop_handles_by(Some(new_web), None, Some(local), None);
            return Err(unavail("host is stopping"));
        }
        rt.web = Some(new_web);
        rt.unix_listener = Some(local);
        rt.redirect_legacy_port = legacy_port;
        Ok(())
    }

    fn disable_with_guard(&self, instance: &Instance) -> Result<LocalDomainView, ApiError> {
        let prev_listen = check_disable_eligibility(instance)?;

        let tier1 = if prev_listen.is_local_domain() {
            let tpl = self.require_swap_template()?;
            let rollback = RollbackState {
                prev_listen,
                prev_legacy: instance.legacy_browser().ok().flatten(),
                prev_tls: (tpl.current_tls)(),
            };
            let tier1 = instance
                .disable_local_domain()
                .map_err(|err| ApiError::new(ErrorCode::Conflict, err.to_string()))?;

            if let Ok(slug) = self.route_slug.as_deref() {
                let _ = unregister_route(&self.state_dir, slug);
            }
            self.stop_active_web_and_unix();
            (tpl.on_listen_swapped)(tier1.clone(), None);
            let new_web = match spawn_web_supervisor(&tpl, tier1.clone(), None, None, None) {
                Ok(sup) => sup,
                Err(err) => {
                    self.restore_previous_runtime(instance, &tpl, rollback);
                    return Err(unavail(format!(
                        "failed to start Tier-1 web supervisor: {err}"
                    )));
                }
            };
            self.install_disabled_runtime(new_web)?;
            tier1
        } else {
            if let Ok(slug) = self.route_slug.as_deref() {
                let _ = unregister_route(&self.state_dir, slug);
            }
            let old_unix = {
                let mut rt = sync::lock(&self.runtime);
                rt.redirect_legacy_port = None;
                rt.unix_listener.take()
            };
            drop(old_unix);
            prev_listen
        };

        Ok(self.status(Some(&tier1), None, Vec::new()))
    }

    fn install_disabled_runtime(&self, new_web: web::Supervisor) -> Result<(), ApiError> {
        let (old_unix, aborted_web) = {
            let mut rt = sync::lock(&self.runtime);
            rt.redirect_legacy_port = None;
            let unix = rt.unix_listener.take();
            if rt.stopped {
                (unix, Some(new_web))
            } else {
                rt.web = Some(new_web);
                (unix, None)
            }
        };
        let aborted = aborted_web.is_some();
        stop_handles_by(aborted_web, None, old_unix, None);
        if aborted {
            return Err(unavail("host is stopping"));
        }
        Ok(())
    }

    fn restore_previous_runtime(
        &self,
        instance: &Instance,
        tpl: &WebSwapTemplate,
        rollback: RollbackState,
    ) {
        let _ = instance.restore_browser_config(
            Some(rollback.prev_listen.clone()),
            rollback.prev_legacy.clone(),
        );
        (tpl.on_listen_swapped)(rollback.prev_listen.clone(), rollback.prev_tls.clone());
        let restored_renewal = start_renewal_with(&rollback.prev_tls, &tpl.on_tls_renew)
            .ok()
            .flatten();
        let (restored_unix, held, legacy_port) = if rollback.prev_listen.is_local_domain() {
            match bind_unix_ingress(&self.ingress_socket_path, &rollback.prev_legacy) {
                Ok((local, listeners, port)) => {
                    let _ = self.register_route_entry(&rollback.prev_legacy);
                    (Some(local), Some(listeners), port)
                }
                Err(_) => (None, None, None),
            }
        } else {
            (None, None, None)
        };
        let restored =
            spawn_web_supervisor(tpl, rollback.prev_listen, rollback.prev_tls, held, None).ok();
        let mut rt = sync::lock(&self.runtime);
        if rt.stopped {
            drop(rt);
            stop_handles_by(restored, restored_renewal, restored_unix, None);
            return;
        }
        rt.web = restored;
        rt.tls_renewal = restored_renewal;
        rt.unix_listener = restored_unix;
        rt.redirect_legacy_port = legacy_port;
    }

    fn stop_active_web_and_unix(&self) {
        let (old_web, old_renewal, old_unix) = {
            let mut rt = sync::lock(&self.runtime);
            (
                rt.web.take(),
                rt.tls_renewal.take(),
                rt.unix_listener.take(),
            )
        };
        stop_handles_by(old_web, old_renewal, old_unix, None);
    }

    fn require_swap_template(&self) -> Result<WebSwapTemplate, ApiError> {
        let rt = sync::lock(&self.runtime);
        if rt.stopped {
            return Err(unavail("host is stopping"));
        }
        rt.template
            .clone()
            .ok_or_else(|| unavail("web supervisor is not configured on this host"))
    }

    fn try_begin_swap(&self) -> Result<SwapGuard, ApiError> {
        self.swap_in_progress
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                ApiError::new(
                    ErrorCode::Conflict,
                    "a local-domain transition is already in progress",
                )
            })?;
        sync::lock(&self.runtime).last_error = None;
        Ok(SwapGuard(Arc::clone(&self.swap_in_progress)))
    }

    fn record_async_outcome(&self, res: Result<LocalDomainView, ApiError>) {
        let mut rt = sync::lock(&self.runtime);
        match res {
            Ok(view) => rt.last_error = view.issues.into_iter().next(),
            Err(err) => rt.last_error = Some(err.message),
        }
    }
}
