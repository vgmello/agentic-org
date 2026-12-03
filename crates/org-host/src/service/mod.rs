//! host.sock's private control boundary: registered-instance hello and count-only status.
//! Registered hosts additionally dispatch live account sign-in, renewal and logout, the
//! administrator link calls (`admin.link.initial`, `admin.reset`; see `crate::admin`) and,
//! for an `https` listener, the administrator's `tls.set` (`crate::web_tls`).

mod administration;
mod browser;
mod browser_sessions;
mod cli_approvals;
mod dispatch;
mod local_access;
mod multi_person;
mod native_org;
mod office_join;
mod office_ops;
pub(crate) mod organizations;
mod reply;
mod session_office;
mod sessions;

// The handler steps the control listener's channel-lifecycle tests drive directly.
#[cfg(test)]
pub(crate) use browser::deliver_channel;
#[cfg(test)]
pub(crate) use reply::secret_response;
#[cfg(test)]
pub(crate) use sessions::acknowledge_descriptors;

use std::sync::{Arc, OnceLock, RwLock};

use org_host_control::listen::ListenConfig;
use org_host_control::WebState;

use crate::authentication::Authentication;
use crate::broadcast::Broadcast;
use crate::local_domain::LocalDomainController;
use crate::offices::Offices;

pub(crate) struct Service {
    offices: Arc<Offices>,
    broadcast: Arc<Broadcast>,
    instance_id: Option<String>,
    pub(crate) authentication: Option<Arc<Authentication>>,
    gateway: Arc<std::sync::Mutex<WebState>>,
    pub(super) provisioning: Option<Arc<crate::provisioning::Provisioning>>,
    recovery: Option<Arc<crate::recovery::Recovery>>,
    /// The `https` listener's pair: `tls.fetch`, `tls.set` and `instance.view`'s `tls`.
    /// `None` for a plain HTTP listener. Swapped live during Tier-1 <-> Tier-2 transitions.
    web_tls: RwLock<Option<Arc<crate::web_tls::WebTls>>>,
    /// Active browser listener snapshot, updated live during Tier-1 <-> Tier-2 swaps.
    active_listen: RwLock<Option<ListenConfig>>,
    pub(super) instance: Option<Arc<crate::instance::registry::Instance>>,
    tls_renewal_retries: std::sync::atomic::AtomicUsize,
    /// Installed once by the registered start after composition; until then the admin calls
    /// answer `unavailable`.
    admin: OnceLock<Arc<crate::admin::Admin>>,
    /// Installed once by `Host::start_with` for live Tier-1 <-> Tier-2 web swaps.
    local_domain: OnceLock<Arc<LocalDomainController>>,
    /// The registered instance's browser origin (`http://...` or `https://...`) used when
    /// minting browser-approved CLI sign-in URLs (`cli.approval.create`).
    browser_origin: RwLock<Option<String>>,
    /// The registered instance's name, installed once by the registered start; until then
    /// `instance.view` answers `unavailable`.
    instance_name: OnceLock<String>,
    /// Serializes journaled `office.restart` / `browser.office_restart` lookup -> restart ->
    /// journal write so concurrent retries cannot race into false `Conflict` or duplicate restarts.
    pub(super) office_restarting: std::sync::Mutex<()>,
    /// Serializes HTTP->HTTPS upgrade writes across `HostDb::web_tls` and `instance.json`.
    pub(super) tls_upgrading: std::sync::Mutex<()>,
    cli_approvals: cli_approvals::CliApprovals,
    /// Browser ops this service accepted on a web connection; real-process tests prove
    /// that an ingress refusal reaches no host op.
    #[cfg(any(test, all(feature = "test-support", debug_assertions)))]
    browser_ops: std::sync::atomic::AtomicUsize,
    /// Organization calls answered on the admitted web connection; real-process tests
    /// prove that a refused request reaches none.
    #[cfg(any(test, all(feature = "test-support", debug_assertions)))]
    organization_ops: std::sync::atomic::AtomicUsize,
}

impl Service {
    pub(crate) fn new(
        offices: Arc<Offices>,
        broadcast: Arc<Broadcast>,
        instance_id: Option<String>,
    ) -> Self {
        Self {
            offices,
            broadcast,
            instance_id,
            authentication: None,
            provisioning: None,
            recovery: None,
            web_tls: RwLock::new(None),
            active_listen: RwLock::new(None),
            instance: None,
            tls_renewal_retries: std::sync::atomic::AtomicUsize::new(0),
            admin: OnceLock::new(),
            local_domain: OnceLock::new(),
            browser_origin: RwLock::new(None),
            instance_name: OnceLock::new(),
            office_restarting: std::sync::Mutex::new(()),
            tls_upgrading: std::sync::Mutex::new(()),
            cli_approvals: cli_approvals::CliApprovals::new(),
            #[cfg(any(test, all(feature = "test-support", debug_assertions)))]
            browser_ops: std::sync::atomic::AtomicUsize::new(0),
            #[cfg(any(test, all(feature = "test-support", debug_assertions)))]
            organization_ops: std::sync::atomic::AtomicUsize::new(0),
            gateway: Arc::new(std::sync::Mutex::new(WebState::NotConfigured)),
        }
    }
    pub(crate) fn with_authentication(
        mut self,
        authentication: Option<Arc<Authentication>>,
    ) -> Self {
        self.authentication = authentication;
        self
    }
    pub(crate) fn with_provisioning(
        mut self,
        provisioning: Option<Arc<crate::provisioning::Provisioning>>,
    ) -> Self {
        self.provisioning = provisioning;
        self
    }
    pub(crate) fn with_recovery(
        mut self,
        recovery: Option<Arc<crate::recovery::Recovery>>,
    ) -> Self {
        self.recovery = recovery;
        self
    }
    pub(crate) fn with_web_tls(self, web_tls: Option<Arc<crate::web_tls::WebTls>>) -> Self {
        *self.web_tls.write().unwrap_or_else(|e| e.into_inner()) = web_tls;
        self
    }
    pub(crate) fn with_active_listen(self, listen: Option<ListenConfig>) -> Self {
        *self
            .active_listen
            .write()
            .unwrap_or_else(|e| e.into_inner()) = listen;
        self
    }
    pub(crate) fn with_instance(
        mut self,
        instance: Option<Arc<crate::instance::registry::Instance>>,
    ) -> Self {
        self.instance = instance;
        self
    }
    pub(crate) fn with_browser_origin(self, origin: Option<String>) -> Self {
        *self
            .browser_origin
            .write()
            .unwrap_or_else(|e| e.into_inner()) = origin;
        self
    }
    pub(crate) fn install_local_domain(&self, controller: Arc<LocalDomainController>) {
        let _ = self.local_domain.set(controller);
    }
    pub(super) fn local_domain(&self) -> Option<&Arc<LocalDomainController>> {
        self.local_domain.get()
    }
    pub(crate) fn web_tls(&self) -> Option<Arc<crate::web_tls::WebTls>> {
        self.web_tls
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub(super) fn active_listen(&self) -> Option<ListenConfig> {
        self.active_listen
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub(super) fn browser_origin(&self) -> Option<String> {
        self.browser_origin
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    /// Single choke-point check for whether the host's active browser listener permits local
    /// authless access (`ListenConfig::allows_local_authless`).
    pub(super) fn allows_local_authless_listen(&self) -> bool {
        if let Some(listen) = self.active_listen() {
            return listen.allows_local_authless();
        }
        if let Some(instance) = &self.instance {
            return instance
                .browser()
                .ok()
                .flatten()
                .is_some_and(|l| l.allows_local_authless());
        }
        match self.web_tls() {
            Some(tls) => tls.origin().as_str() == org_local_ingress::LOCAL_ORIGIN,
            None => true,
        }
    }
    /// Atomically updates `active_listen`, `web_tls`, `browser_origin`, and `Admin::origin`
    /// during a live Tier-1 <-> Tier-2 swap.
    pub(crate) fn apply_live_listen_swap(
        &self,
        listen: ListenConfig,
        web_tls: Option<Arc<crate::web_tls::WebTls>>,
    ) {
        let origin = listen.origin().clone();
        *self.web_tls.write().unwrap_or_else(|e| e.into_inner()) = web_tls;
        *self
            .active_listen
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(listen);
        *self
            .browser_origin
            .write()
            .unwrap_or_else(|e| e.into_inner()) = Some(origin.as_str().to_owned());
        if let Some(admin) = self.admin.get() {
            admin.set_origin(origin);
        }
    }
    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) fn instance_id_for_test(&self) -> Option<&str> {
        self.instance_id.as_deref()
    }

    #[cfg(any(test, all(feature = "test-support", debug_assertions)))]
    pub(crate) fn web_tls_for_test(&self) -> Option<Arc<crate::web_tls::WebTls>> {
        self.web_tls()
    }
    /// The registered host's administrator link calls. Installed at most once.
    #[cfg(any(test, all(feature = "test-support", debug_assertions)))]
    pub(crate) fn admin(&self) -> Option<&Arc<crate::admin::Admin>> {
        self.admin.get()
    }
    pub(crate) fn install_admin(&self, admin: Arc<crate::admin::Admin>) -> bool {
        self.admin.set(admin).is_ok()
    }
    #[cfg(any(test, all(feature = "test-support", debug_assertions)))]
    pub(crate) fn browser_ops(&self) -> usize {
        self.browser_ops.load(std::sync::atomic::Ordering::Acquire)
    }
    /// The creation state a create thread keeps alive until it ends.
    #[cfg(test)]
    pub(crate) fn provisioning_for_test(&self) -> Option<&Arc<crate::provisioning::Provisioning>> {
        self.provisioning.as_ref()
    }
    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) fn organization_ops(&self) -> usize {
        self.organization_ops
            .load(std::sync::atomic::Ordering::Acquire)
    }
    /// The registered name `instance.view` reports. Installed at most once.
    pub(crate) fn install_instance_name(&self, name: &str) -> bool {
        self.instance_name.set(name.to_owned()).is_ok()
    }
    pub(crate) fn with_web_state(mut self, state: Arc<std::sync::Mutex<WebState>>) -> Self {
        self.gateway = state;
        self
    }
    /// Whether the host may start its web process: the instance is registered and its
    /// host authentication is present. No organization or office is required: the person
    /// registers from setup's link and creates the organization in the browser, so routes
    /// that need one answer their own "not yet" state. Persisted listener configuration
    /// alone never qualifies.
    pub(crate) fn web_eligible(&self) -> bool {
        web_start_eligible(self.authentication.is_some(), self.registered())
    }
    /// The start-eligibility predicate the host wires into its web process supervisor:
    /// [`Service::web_eligible`], evaluated live on each supervisor poll.
    pub(crate) fn web_eligibility(self: &Arc<Self>) -> Arc<dyn Fn() -> bool + Send + Sync> {
        let service = Arc::clone(self);
        Arc::new(move || service.web_eligible())
    }
    /// Whether browsers can be served: eligible, and an admitted web process is serving
    /// (the supervisor publishes `Running` only between admission and exit/EOF).
    pub(crate) fn web_ready(&self) -> bool {
        web_serving(
            self.authentication.is_some(),
            self.registered(),
            *crate::sync::lock(&self.gateway),
        )
    }
    fn registered(&self) -> bool {
        self.instance_id.is_some()
    }
    #[cfg(all(feature = "test-support", debug_assertions))]
    pub(crate) fn recovery_for_test(&self) -> Arc<crate::recovery::Recovery> {
        Arc::clone(self.recovery.as_ref().expect("selected test host"))
    }
}

/// The start-eligibility rule: the instance is registered and host authentication is
/// present. HQ being Active is not required. Persisted listener configuration alone never
/// qualifies.
pub(crate) fn web_start_eligible(authenticated: bool, registered: bool) -> bool {
    authenticated && registered
}

/// The readiness rule: all three conditions, never persisted state alone.
pub(crate) fn web_serving(authenticated: bool, registered: bool, state: WebState) -> bool {
    web_start_eligible(authenticated, registered) && state == WebState::Running
}

#[cfg(test)]
pub(crate) mod tests;
