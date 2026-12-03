//! Live Main HQ local-domain ingress controller (`https://agentic-org.internal`, ADR-0046).

mod platform;
mod swap;
#[cfg(test)]
mod tests;

pub use platform::HostOsPlatform;
pub(crate) use swap::WebSwapTemplate;

use std::net::{IpAddr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_host_control::listen::{Hsts, ListenConfig};
use org_host_control::local_domain::{LocalDomainPrepareResult, LocalDomainView};
use org_host_control::WebState;
use org_local_ingress::bootstrap::{self, LocalIngressTarget, PlatformStatus};
use org_local_ingress::dns::DnsServer;
use org_local_ingress::fd_bridge::BridgeLease;
use org_proto::{ApiError, ErrorCode};

use crate::host_secrets::HostSecrets;
use crate::hostdb::WebTlsStore;
use crate::instance::registry::Instance;
use crate::{host_log, sync, web, web_tls};

use platform::{current_account_user_group, install_os_artifacts, uninstall_os_artifacts};
use swap::{
    allocate_instance_target, bind_legacy_redirect, check_disable_eligibility,
    check_enable_eligibility, clone_bridge_listeners, fallback_target_for_name,
    non_default_instance_name, request_bridge_with_retry, resolve_local_ca, spawn_web_supervisor,
    start_renewal_with, stop_handles_by, stored_fingerprints, target_from_listen,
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
    dns: Option<DnsServer>,
    bridge_lease: Option<BridgeLease>,
    active_target: Option<LocalIngressTarget>,
    prepared_target: Option<LocalIngressTarget>,
    redirect_http_active: bool,
    redirect_legacy_port: Option<u16>,
    last_error: Option<String>,
    last_headless_fallback: Option<String>,
    stopped: bool,
}

struct SwapGuard(Arc<AtomicBool>);
impl Drop for SwapGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct Tier2Init {
    dns: Option<DnsServer>,
    lease: Option<BridgeLease>,
    listeners: Option<web::WebListeners>,
    legacy_port: Option<u16>,
}

struct RollbackState {
    prev_listen: ListenConfig,
    prev_legacy: Option<ListenConfig>,
    prev_dns_port: Option<u16>,
    prev_tls: Option<Arc<web_tls::WebTls>>,
}

/// Owns the running `web::Supervisor`, `web_tls::Renewal`, split-DNS responder, and FD-bridge
/// lease for live Tier-1 <-> Tier-2 swaps without restarting office workers.
pub(crate) struct LocalDomainController {
    instance_name: Option<String>,
    bridge_socket_path: PathBuf,
    dns_addr_override: Option<SocketAddr>,
    #[cfg(test)]
    skip_os_in_async: bool,
    swap_in_progress: Arc<AtomicBool>,
    runtime: Mutex<LiveWebRuntime>,
}

impl LocalDomainController {
    pub(crate) fn new(runtime_dir: &Path, instance_name: Option<String>) -> Self {
        Self {
            instance_name: instance_name.filter(|n| n != "default"),
            bridge_socket_path: runtime_dir.join(org_local_ingress::FD_BRIDGE_SOCKET_NAME),
            dns_addr_override: None,
            #[cfg(test)]
            skip_os_in_async: false,
            swap_in_progress: Arc::new(AtomicBool::new(false)),
            runtime: Mutex::new(LiveWebRuntime::default()),
        }
    }

    #[cfg(test)]
    pub(super) fn with_dns_addr(mut self, addr: SocketAddr) -> Self {
        self.dns_addr_override = Some(addr);
        self
    }

    #[cfg(test)]
    pub(super) fn with_skip_os_in_async(mut self) -> Self {
        self.skip_os_in_async = true;
        self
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
        saved_dns_port: Option<u16>,
        web_tls: Option<Arc<web_tls::WebTls>>,
        held_first: Option<TcpListener>,
    ) -> std::io::Result<()> {
        let Some(tpl) = template else {
            return Ok(());
        };
        let tls_renewal = start_renewal_with(&web_tls, &tpl.on_tls_renew)?;
        let (tier2, active_target) = match listen.as_ref().filter(|l| l.is_local_domain()) {
            Some(local) => {
                let target = target_from_listen(self.instance_name.clone(), local, saved_dns_port);
                let init = self.start_initial_tier2(&target, &legacy_listen)?;
                (init, Some(target))
            }
            None => (Tier2Init::default(), None),
        };
        let redirect_http_active = tier2.listeners.is_some();
        let web = listen.and_then(|cfg| {
            if cfg.is_local_domain() && tier2.listeners.is_none() {
                *sync::lock(&tpl.gateway_state) = WebState::Failed;
                return None;
            }
            spawn_web_supervisor(&tpl, cfg, web_tls, tier2.listeners, held_first).ok()
        });
        let mut rt = sync::lock(&self.runtime);
        (rt.template, rt.web, rt.tls_renewal, rt.dns, rt.bridge_lease) =
            (Some(tpl), web, tls_renewal, tier2.dns, tier2.lease);
        rt.active_target = active_target;
        (rt.redirect_http_active, rt.redirect_legacy_port) =
            (redirect_http_active, tier2.legacy_port);
        Ok(())
    }

    fn start_initial_tier2(
        &self,
        target: &LocalIngressTarget,
        legacy_listen: &Option<ListenConfig>,
    ) -> std::io::Result<Tier2Init> {
        let dns_addr = self.dns_bind_addr(target);
        let dns = DnsServer::start_for_zone(dns_addr, target.domain.clone(), target.loopback_ip)
            .map_err(|e| host_log::log(&format!("local-domain DNS failed to bind {dns_addr}: {e}")))
            .ok();
        let Ok(lease) = request_bridge_with_retry(&self.bridge_socket_path).map_err(|e| {
            host_log::log(&format!(
                "local-domain FD bridge unavailable at startup: {e}"
            ))
        }) else {
            return Ok(Tier2Init {
                dns,
                ..Tier2Init::default()
            });
        };
        let (legacy_redirect, legacy_port) = bind_legacy_redirect(legacy_listen);
        let listeners = web::WebListeners {
            primary: lease.https.try_clone()?,
            http_redirect: Some(lease.http.try_clone()?),
            legacy_redirect,
        };
        Ok(Tier2Init {
            dns,
            lease: Some(lease),
            listeners: Some(listeners),
            legacy_port,
        })
    }

    fn dns_bind_addr(&self, target: &LocalIngressTarget) -> SocketAddr {
        self.dns_addr_override
            .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(target.loopback_ip), target.dns_port))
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
    /// Never blocks on an active OS elevation dialog (`swap_in_progress`).
    pub(crate) fn join_by(&self, until: Instant) {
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
        stop_handles_by(web, renewal, dns, lease, Some(until));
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
        let pending = self.swap_in_progress.load(Ordering::Acquire);
        let (
            dns_running,
            redirect_http_active,
            redirect_legacy_port,
            last_error,
            last_headless,
            saved_target,
        ) = {
            let rt = sync::lock(&self.runtime);
            (
                rt.dns.is_some(),
                rt.redirect_http_active,
                rt.redirect_legacy_port,
                rt.last_error.clone(),
                rt.last_headless_fallback.clone(),
                rt.active_target
                    .clone()
                    .or_else(|| rt.prepared_target.clone()),
            )
        };
        let enabled = active_listen.is_some_and(ListenConfig::is_local_domain);
        let target = if let Some(local) = active_listen.filter(|l| l.is_local_domain()) {
            target_from_listen(
                self.instance_name.clone(),
                local,
                saved_target.map(|t| t.dns_port),
            )
        } else {
            saved_target.unwrap_or_else(|| fallback_target_for_name(self.instance_name.as_deref()))
        };
        let active_origin = active_listen
            .map(|l| l.origin().as_str().to_owned())
            .unwrap_or_default();
        let (ca_fingerprint, leaf_fingerprint) = stored_fingerprints(tls_store);
        let mut issues = extra_issues;
        let os_status = bootstrap::status(&HostOsPlatform, &target, &self.bridge_socket_path)
            .unwrap_or_else(|err| {
                issues.push(err.to_string());
                PlatformStatus {
                    bridge_socket_present: self.bridge_socket_path.exists(),
                    ..PlatformStatus::default()
                }
            });

        LocalDomainView {
            enabled,
            domain: target.domain.clone(),
            origin: org_local_ingress::origin_for_domain(&target.domain),
            active_origin,
            loopback_ip: Some(target.loopback_ip.to_string()),
            dns_port: Some(target.dns_port),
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
            headless_fallback_command: headless_fallback_command.or(last_headless),
            pending,
            last_error,
            issues,
        }
    }

    /// Checks Tier-1/Tier-2 eligibility, allocates this instance's slot-symmetry target,
    /// idempotently persists the Local Root CA + 3-SAN leaf chain without swapping the live
    /// listener, and returns ONLY public PEM + bridge + target metadata.
    pub(crate) fn prepare(
        &self,
        instance: &Instance,
        tls_store: &dyn WebTlsStore,
        secrets: &dyn HostSecrets,
    ) -> Result<LocalDomainPrepareResult, ApiError> {
        let current = check_enable_eligibility(instance)?;
        let cached = sync::lock(&self.runtime).prepared_target.clone();
        let target = allocate_instance_target(instance, &current, cached.as_ref())?;
        let now = web_tls::now()
            .ok_or_else(|| ApiError::new(ErrorCode::Unavailable, "clock unavailable"))?;
        let (ca_cert_pem, ca_fp) =
            web_tls::ensure_local_ca(tls_store, secrets, &target.domain, now)
                .map_err(|msg| ApiError::new(ErrorCode::StorageError, msg))?;
        let (target_user, target_group) = current_account_user_group()?;
        sync::lock(&self.runtime).prepared_target = Some(target.clone());
        Ok(LocalDomainPrepareResult {
            ca_cert_pem,
            ca_fingerprint: web_tls::Fingerprint(ca_fp).to_string(),
            bridge_socket_path: self.bridge_socket_path.to_string_lossy().into_owned(),
            target_user,
            target_group,
            domain: target.domain,
            loopback_ip: target.loopback_ip.to_string(),
            dns_port: target.dns_port,
            slot: target.slot,
        })
    }

    /// Synchronously enables `https://agentic-org.internal` (used by `host.sock` CLI calls).
    pub(crate) fn enable(
        &self,
        instance: &Instance,
        tls_store: Arc<dyn WebTlsStore>,
        secrets: Arc<dyn HostSecrets>,
        skip_os_install: bool,
        expected_ca_fingerprint: Option<String>,
    ) -> Result<LocalDomainView, ApiError> {
        self.run_sync_swap(|| {
            self.enable_with_guard(
                instance,
                tls_store,
                secrets,
                skip_os_install,
                expected_ca_fingerprint,
            )
        })
    }

    /// Validates eligibility synchronously, claims `swap_in_progress`, and runs OS elevation + live
    /// swap on a dedicated background thread outside `WebConnection`'s `in_flight` worker.
    pub(crate) fn start_enable_async(
        self: &Arc<Self>,
        instance: Arc<Instance>,
        tls_store: Arc<dyn WebTlsStore>,
        secrets: Arc<dyn HostSecrets>,
        active_listen: Option<ListenConfig>,
    ) -> Result<LocalDomainView, ApiError> {
        check_enable_eligibility(&instance)?;
        let tls_view = Arc::clone(&tls_store);
        #[cfg(test)]
        let skip_os = self.skip_os_in_async;
        #[cfg(not(test))]
        let skip_os = false;
        self.spawn_async_swap(
            "local-domain-enable",
            active_listen.as_ref(),
            Some(&*tls_view),
            move |ctrl| ctrl.enable_with_guard(&instance, tls_store, secrets, skip_os, None),
        )
    }

    /// Synchronously disables `https://agentic-org.internal` (used by `host.sock` CLI calls).
    pub(crate) fn disable(
        &self,
        instance: &Instance,
        tls_store: Option<&dyn WebTlsStore>,
        skip_os_uninstall: bool,
    ) -> Result<LocalDomainView, ApiError> {
        self.run_sync_swap(|| self.disable_with_guard(instance, tls_store, skip_os_uninstall))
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

    /// Validates disable eligibility synchronously, claims `swap_in_progress`, and runs live
    /// swap + OS teardown on a dedicated background thread outside `WebConnection`'s `in_flight`.
    pub(crate) fn start_disable_async(
        self: &Arc<Self>,
        instance: Arc<Instance>,
        tls_store: Option<Arc<dyn WebTlsStore>>,
        active_listen: Option<ListenConfig>,
    ) -> Result<LocalDomainView, ApiError> {
        check_disable_eligibility(&instance)?;
        let tls_view = tls_store.clone();
        self.spawn_async_swap(
            "local-domain-disable",
            active_listen.as_ref(),
            tls_view.as_deref(),
            move |ctrl| ctrl.disable_with_guard(&instance, tls_store.as_deref(), false),
        )
    }

    fn spawn_async_swap(
        self: &Arc<Self>,
        name: &str,
        active_listen: Option<&ListenConfig>,
        tls_store: Option<&dyn WebTlsStore>,
        work: impl FnOnce(&Self) -> Result<LocalDomainView, ApiError> + Send + 'static,
    ) -> Result<LocalDomainView, ApiError> {
        self.require_swap_template()?;
        let guard = self.try_begin_swap()?;
        let view = self.status(active_listen, tls_store, None, Vec::new());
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

    fn enable_with_guard(
        &self,
        instance: &Instance,
        tls_store: Arc<dyn WebTlsStore>,
        secrets: Arc<dyn HostSecrets>,
        skip_os_install: bool,
        expected_ca_fingerprint: Option<String>,
    ) -> Result<LocalDomainView, ApiError> {
        let prev_listen = check_enable_eligibility(instance)?;
        let tpl = self.require_swap_template()?;
        let cached = sync::lock(&self.runtime).prepared_target.clone();
        let target = allocate_instance_target(instance, &prev_listen, cached.as_ref())?;
        if skip_os_install {
            if let Some(prep) = &cached {
                if &target != prep {
                    return Err(ApiError::new(
                        ErrorCode::Conflict,
                        "prepared local-domain slot was claimed concurrently; re-run local domain enable",
                    ));
                }
            }
        }
        let now = web_tls::now().ok_or_else(|| unavail("clock unavailable"))?;
        let (ca_cert_pem, ca_fp) = resolve_local_ca(
            &*tls_store,
            &*secrets,
            &target.domain,
            expected_ca_fingerprint.as_deref(),
            now,
        )?;
        if !skip_os_install {
            if let Some((cmd, reason)) =
                install_os_artifacts(ca_cert_pem.clone(), &self.bridge_socket_path, &target)?
            {
                return Ok(self.status(
                    Some(&prev_listen),
                    Some(&*tls_store),
                    Some(cmd),
                    vec![reason],
                ));
            }
        }
        let local_listen =
            ListenConfig::local_domain_for(&target.domain, target.loopback_ip, Hsts::Off)
                .map_err(|err| ApiError::new(ErrorCode::Conflict, err.to_string()))?;
        web_tls::ensure_local_ca_leaf_valid(
            &*tls_store,
            &*secrets,
            &ca_cert_pem,
            &ca_fp,
            &target.domain,
            now,
        )
        .map_err(|msg| ApiError::new(ErrorCode::StorageError, msg))?;
        let new_tls = web_tls::WebTls::start(
            Arc::clone(&tls_store),
            Arc::clone(&secrets),
            local_listen.origin().clone(),
            None,
            now,
        )
        .map_err(|why| ApiError::new(ErrorCode::StorageError, why.0))?;
        let new_dns = self.ensure_dns_started(&target)?;
        // Release any held FD-bridge lease before reconnecting so single-peer FD holder wakes immediately.
        drop(sync::lock(&self.runtime).bridge_lease.take());
        let lease = request_bridge_with_retry(&self.bridge_socket_path).map_err(|err| {
            unavail(format!(
                "failed to obtain :443/:80 listeners from FD holder: {err}"
            ))
        })?;
        let rollback = RollbackState {
            prev_listen,
            prev_legacy: instance.legacy_browser().ok().flatten(),
            prev_dns_port: instance.local_domain_dns_port().ok().flatten(),
            prev_tls: (tpl.current_tls)(),
        };
        let legacy = instance
            .enable_local_domain(&local_listen, target.dns_port)
            .map_err(|err| ApiError::new(ErrorCode::Conflict, err.to_string()))?;
        self.stop_active_web_and_renewal();
        let (new_web, new_renewal, legacy_port) = match Self::start_tier2_supervisor(
            &tpl,
            local_listen.clone(),
            new_tls,
            &lease,
            &legacy,
        ) {
            Ok(handles) => handles,
            Err(err) => {
                self.restore_previous_runtime(instance, &tpl, rollback, new_dns, Some(lease));
                return Err(err);
            }
        };
        self.install_enabled_runtime(new_web, new_renewal, new_dns, lease, legacy_port, target)?;
        Ok(self.status(Some(&local_listen), Some(&*tls_store), None, Vec::new()))
    }

    fn start_tier2_supervisor(
        tpl: &WebSwapTemplate,
        local_listen: ListenConfig,
        new_tls: Arc<web_tls::WebTls>,
        lease: &BridgeLease,
        legacy: &Option<ListenConfig>,
    ) -> Result<(web::Supervisor, Option<web_tls::Renewal>, Option<u16>), ApiError> {
        let (listeners, legacy_port) = clone_bridge_listeners(lease, legacy)?;
        let renewal = start_renewal_with(&Some(Arc::clone(&new_tls)), &tpl.on_tls_renew)
            .map_err(|err| unavail(format!("failed to start TLS renewal thread: {err}")))?;
        (tpl.on_listen_swapped)(local_listen.clone(), Some(Arc::clone(&new_tls)));
        match spawn_web_supervisor(tpl, local_listen, Some(new_tls), Some(listeners), None) {
            Ok(web) => Ok((web, renewal, legacy_port)),
            Err(err) => {
                stop_handles_by(None, renewal, None, None, None);
                Err(unavail(format!(
                    "failed to start local-domain web supervisor: {err}"
                )))
            }
        }
    }

    fn install_enabled_runtime(
        &self,
        new_web: web::Supervisor,
        new_renewal: Option<web_tls::Renewal>,
        new_dns: Option<DnsServer>,
        lease: BridgeLease,
        legacy_port: Option<u16>,
        target: LocalIngressTarget,
    ) -> Result<(), ApiError> {
        let mut rt = sync::lock(&self.runtime);
        if rt.stopped {
            drop(rt);
            stop_handles_by(Some(new_web), new_renewal, new_dns, Some(lease), None);
            return Err(unavail("host is stopping"));
        }
        rt.web = Some(new_web);
        rt.tls_renewal = new_renewal;
        if let Some(dns) = new_dns {
            rt.dns = Some(dns);
        }
        rt.bridge_lease = Some(lease);
        rt.active_target = Some(target);
        rt.prepared_target = None;
        rt.redirect_http_active = true;
        rt.redirect_legacy_port = legacy_port;
        Ok(())
    }

    fn disable_with_guard(
        &self,
        instance: &Instance,
        tls_store: Option<&dyn WebTlsStore>,
        skip_os_uninstall: bool,
    ) -> Result<LocalDomainView, ApiError> {
        let prev_listen = check_disable_eligibility(instance)?;
        let prev_dns_port = instance.local_domain_dns_port().ok().flatten();
        let instance_name = non_default_instance_name(instance);
        let uninstall_domain = org_local_ingress::instance_domain(instance_name.as_deref())
            .unwrap_or_else(|_| org_local_ingress::LOCAL_DOMAIN.to_owned());
        let verified_slot = if prev_listen.is_local_domain() {
            let t = target_from_listen(instance_name.clone(), &prev_listen, prev_dns_port);
            Some((t.loopback_ip, t.slot))
        } else {
            sync::lock(&self.runtime)
                .active_target
                .as_ref()
                .map(|t| (t.loopback_ip, t.slot))
                .or_else(|| {
                    org_platform_host::local_ingress::installed_loopback_ip_and_port(
                        &uninstall_domain,
                        instance_name.as_deref(),
                    )
                    .and_then(|(ip, _)| {
                        org_local_ingress::slot_from_loopback_ip(ip).map(|slot| (ip, slot))
                    })
                })
        };
        let tier1 = if prev_listen.is_local_domain() {
            let tpl = self.require_swap_template()?;
            let rollback = RollbackState {
                prev_listen,
                prev_legacy: instance.legacy_browser().ok().flatten(),
                prev_dns_port,
                prev_tls: (tpl.current_tls)(),
            };
            let tier1 = instance
                .disable_local_domain()
                .map_err(|err| ApiError::new(ErrorCode::Conflict, err.to_string()))?;

            // Keep DNS + FD-bridge lease alive until Tier-1 supervisor starts so rollback works.
            self.stop_active_web_and_renewal();
            (tpl.on_listen_swapped)(tier1.clone(), None);
            let new_web = match spawn_web_supervisor(&tpl, tier1.clone(), None, None, None) {
                Ok(sup) => sup,
                Err(err) => {
                    self.restore_previous_runtime(instance, &tpl, rollback, None, None);
                    return Err(unavail(format!(
                        "failed to start Tier-1 web supervisor: {err}"
                    )));
                }
            };
            self.install_disabled_runtime(new_web)?;
            tier1
        } else {
            // Already on Tier-1 HTTP: clean up any stray local-domain handles without disrupting
            // the live Tier-1 web supervisor.
            let (old_dns, old_lease) = {
                let mut rt = sync::lock(&self.runtime);
                rt.redirect_http_active = false;
                rt.redirect_legacy_port = None;
                rt.active_target = None;
                rt.prepared_target = None;
                (rt.dns.take(), rt.bridge_lease.take())
            };
            stop_handles_by(None, None, old_dns, old_lease, None);
            prev_listen
        };
        let (headless, issues) = if skip_os_uninstall {
            (None, Vec::new())
        } else {
            uninstall_os_artifacts(
                &self.bridge_socket_path,
                uninstall_domain,
                instance_name,
                verified_slot,
            )
        };
        Ok(self.status(Some(&tier1), tls_store, headless, issues))
    }

    fn install_disabled_runtime(&self, new_web: web::Supervisor) -> Result<(), ApiError> {
        let (old_dns, old_lease, aborted_web) = {
            let mut rt = sync::lock(&self.runtime);
            rt.redirect_http_active = false;
            rt.redirect_legacy_port = None;
            rt.active_target = None;
            rt.prepared_target = None;
            let (dns, lease) = (rt.dns.take(), rt.bridge_lease.take());
            if rt.stopped {
                (dns, lease, Some(new_web))
            } else {
                rt.web = Some(new_web);
                (dns, lease, None)
            }
        };
        let aborted = aborted_web.is_some();
        stop_handles_by(aborted_web, None, old_dns, old_lease, None);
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
        mut new_dns: Option<DnsServer>,
        mut new_lease: Option<BridgeLease>,
    ) {
        let _ = instance.restore_browser_config(
            Some(rollback.prev_listen.clone()),
            rollback.prev_legacy.clone(),
            rollback.prev_dns_port,
        );
        (tpl.on_listen_swapped)(rollback.prev_listen.clone(), rollback.prev_tls.clone());
        let restored_renewal = start_renewal_with(&rollback.prev_tls, &tpl.on_tls_renew)
            .ok()
            .flatten();
        let is_tier2 = rollback.prev_listen.is_local_domain();
        let (held, legacy_port) = if is_tier2 {
            let rt = sync::lock(&self.runtime);
            new_lease
                .as_ref()
                .or(rt.bridge_lease.as_ref())
                .and_then(|l| clone_bridge_listeners(l, &rollback.prev_legacy).ok())
                .map_or((None, None), |(l, p)| (Some(l), p))
        } else {
            stop_handles_by(None, None, new_dns.take(), new_lease.take(), None);
            (None, None)
        };
        let restored =
            spawn_web_supervisor(tpl, rollback.prev_listen, rollback.prev_tls, held, None).ok();
        let mut rt = sync::lock(&self.runtime);
        if rt.stopped {
            return;
        }
        rt.web = restored;
        rt.tls_renewal = restored_renewal;
        rt.redirect_http_active = is_tier2;
        rt.redirect_legacy_port = legacy_port;
        if is_tier2 {
            if let Some(dns) = new_dns.take() {
                rt.dns = Some(dns);
            }
            if let Some(lease) = new_lease.take() {
                rt.bridge_lease = Some(lease);
            }
        }
    }

    fn stop_active_web_and_renewal(&self) {
        let (old_web, old_renewal) = {
            let mut rt = sync::lock(&self.runtime);
            (rt.web.take(), rt.tls_renewal.take())
        };
        stop_handles_by(old_web, old_renewal, None, None, None);
    }

    fn ensure_dns_started(
        &self,
        target: &LocalIngressTarget,
    ) -> Result<Option<DnsServer>, ApiError> {
        if sync::lock(&self.runtime).dns.is_some() {
            return Ok(None);
        }
        let addr = self.dns_bind_addr(target);
        DnsServer::start_for_zone(addr, target.domain.clone(), target.loopback_ip)
            .map(Some)
            .map_err(|e| unavail(format!("failed to bind split-DNS responder on {addr}: {e}")))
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
        let mut rt = sync::lock(&self.runtime);
        rt.last_error = None;
        rt.last_headless_fallback = None;
        Ok(SwapGuard(Arc::clone(&self.swap_in_progress)))
    }

    fn record_async_outcome(&self, res: Result<LocalDomainView, ApiError>) {
        let mut rt = sync::lock(&self.runtime);
        match res {
            Ok(view) => {
                rt.last_headless_fallback = view.headless_fallback_command;
                rt.last_error = view.issues.into_iter().next();
            }
            Err(err) => rt.last_error = Some(err.message),
        }
    }
}
