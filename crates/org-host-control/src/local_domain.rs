//! Control-plane ops for ADR-0047 Machine-Wide Shared Local Ingress Router
//! (`https://<name>.agentic-org.internal` + `https://agentic-org.internal/__hqs`), served over
//! both `host.sock` (CLI) and the admitted `agentic-org-web` control connection.

use org_proto::Call;
use serde::{Deserialize, Serialize};

use crate::browser_auth::BrowserAuth;

/// Current local-domain ingress state returned by status, enable, and disable calls.
/// Never carries private keys, session handles, or secrets.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainView {
    pub enabled: bool,
    pub domain: String,
    pub origin: String,
    pub active_origin: String,
    pub switcher_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loopback_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_legacy_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf_fingerprint: Option<String>,
    pub os_dns_configured: bool,
    pub os_socket_activation_installed: bool,
    pub os_socket_activation_active: bool,
    pub os_ca_trusted: bool,
    pub router_running: bool,
    pub route_registered: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headless_fallback_command: Option<String>,
    /// `true` while an asynchronous browser-triggered local-domain swap is running.
    #[serde(default)]
    pub pending: bool,
    /// Last asynchronous enable/disable transition error, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub issues: Vec<String>,
}

/// `local_domain.status` (`host.sock` only): inspect live HQ and shared machine-router state.
pub struct LocalDomainStatus;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainStatusParams {}

impl Call for LocalDomainStatus {
    const METHOD: &'static str = "local_domain.status";
    type Params = LocalDomainStatusParams;
    type Result = LocalDomainView;
}

/// `local_domain.enable` (`host.sock` only): unprivileged HQ route registration + live
/// `web::Supervisor` swap onto `LocalRouterUnix` (`<run>/web-ingress.sock`) without restarting
/// `agentic-org-office`.
pub struct LocalDomainEnable;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainEnableParams {}

impl Call for LocalDomainEnable {
    const METHOD: &'static str = "local_domain.enable";
    type Params = LocalDomainEnableParams;
    type Result = LocalDomainView;
}

/// `local_domain.disable` (`host.sock` only): unprivileged HQ route unregistration + live swap
/// back to Tier-1 loopback HTTP without restarting `agentic-org-office` or tearing down the
/// shared machine router.
pub struct LocalDomainDisable;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainDisableParams {}

impl Call for LocalDomainDisable {
    const METHOD: &'static str = "local_domain.disable";
    type Params = LocalDomainDisableParams;
    type Result = LocalDomainView;
}

/// `browser.local_domain.status` (admitted web control connection only).
pub struct BrowserLocalDomainStatus;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserLocalDomainStatusParams {
    pub auth: BrowserAuth,
}

impl Call for BrowserLocalDomainStatus {
    const METHOD: &'static str = "browser.local_domain.status";
    type Params = BrowserLocalDomainStatusParams;
    type Result = LocalDomainView;
}

/// `browser.local_domain.enable` (admitted web control connection only; administrator required).
pub struct BrowserLocalDomainEnable;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserLocalDomainEnableParams {
    pub auth: BrowserAuth,
}

impl Call for BrowserLocalDomainEnable {
    const METHOD: &'static str = "browser.local_domain.enable";
    type Params = BrowserLocalDomainEnableParams;
    type Result = LocalDomainView;
}

/// `browser.local_domain.disable` (admitted web control connection only; administrator required).
pub struct BrowserLocalDomainDisable;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BrowserLocalDomainDisableParams {
    pub auth: BrowserAuth,
}

impl Call for BrowserLocalDomainDisable {
    const METHOD: &'static str = "browser.local_domain.disable";
    type Params = BrowserLocalDomainDisableParams;
    type Result = LocalDomainView;
}
