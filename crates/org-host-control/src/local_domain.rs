//! Control-plane ops for ADR-0046 Main HQ Local Domain & HTTPS Ingress
//! (`https://agentic-org.internal`), served over both `host.sock` (CLI) and the admitted
//! `agentic-org-web` control connection (browser settings API).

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loopback_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_port: Option<u16>,
    pub dns_running: bool,
    pub redirect_http_active: bool,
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
    pub bridge_socket_present: bool,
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

/// Public installation metadata minted/prepared by `org-host` for privileged root setup
/// (`sudo agentic-org domain enable`). Contains ONLY the public CA certificate PEM — never keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainPrepareResult {
    pub ca_cert_pem: String,
    pub ca_fingerprint: String,
    pub bridge_socket_path: String,
    pub target_user: String,
    pub target_group: String,
    pub domain: String,
    pub loopback_ip: String,
    pub dns_port: u16,
    pub slot: u8,
}

/// `local_domain.status` (`host.sock` only): inspect live host and OS local-domain state.
pub struct LocalDomainStatus;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainStatusParams {}

impl Call for LocalDomainStatus {
    const METHOD: &'static str = "local_domain.status";
    type Params = LocalDomainStatusParams;
    type Result = LocalDomainView;
}

/// `local_domain.prepare` (`host.sock` only): ensures the Local Root CA exists in `HostSecrets`
/// and returns its public certificate PEM and bridge socket metadata for privileged OS setup.
pub struct LocalDomainPrepare;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainPrepareParams {}

impl Call for LocalDomainPrepare {
    const METHOD: &'static str = "local_domain.prepare";
    type Params = LocalDomainPrepareParams;
    type Result = LocalDomainPrepareResult;
}

/// `local_domain.enable` (`host.sock` only): enables `https://agentic-org.internal` and performs
/// a live `web::Supervisor` swap without restarting `agentic-org-office`.
pub struct LocalDomainEnable;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainEnableParams {
    /// When `true`, skips OS elevation/install because the caller already applied OS artifacts
    /// (e.g. `sudo agentic-org domain enable` on headless SSH).
    #[serde(default)]
    pub skip_os_install: bool,
    /// Lowercase 64-hex SHA-256 fingerprint of the prepared Local Root CA installed into OS trust
    /// stores. When present, `enable` fails closed (`Conflict`) if the stored Local CA differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_ca_fingerprint: Option<String>,
}

impl Call for LocalDomainEnable {
    const METHOD: &'static str = "local_domain.enable";
    type Params = LocalDomainEnableParams;
    type Result = LocalDomainView;
}

/// `local_domain.disable` (`host.sock` only): swaps back to Tier-1 loopback HTTP without
/// restarting `agentic-org-office` and tears down OS local-domain artifacts.
pub struct LocalDomainDisable;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalDomainDisableParams {
    /// When `true`, skips OS teardown because the privileged CLI runs teardown directly after
    /// the host releases the FD bridge lease.
    #[serde(default)]
    pub skip_os_uninstall: bool,
}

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
