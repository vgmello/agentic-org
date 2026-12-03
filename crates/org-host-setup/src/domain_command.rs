//! `agentic-org domain` host operations (`enable`, `disable`, `status`, `doctor`, and the
//! hidden privileged/socket-activation entry points `_apply-root` and `_fd-holder`, ADR-0046).

use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::cli_error::HostCliError;
use org_host::human::Wire;
use org_host::local_domain::HostOsPlatform;
use org_host_control::local_domain::{
    LocalDomainDisable, LocalDomainDisableParams, LocalDomainEnable, LocalDomainEnableParams,
    LocalDomainPrepare, LocalDomainPrepareParams, LocalDomainPrepareResult, LocalDomainStatus,
    LocalDomainStatusParams, LocalDomainView,
};
use org_local_ingress::bootstrap::{
    self, DoctorCheck, InstallSpec, LocalIngressTarget, PlatformError, UninstallSpec,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::account::{account_by_id, account_by_name, as_account, as_account_within, Account};
use super::output::fail;
use super::wire::{connect, registered_with_local_domain};

const HOST_CALL_TIMEOUT: Duration = Duration::from_secs(30);
const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Structured diagnostic report produced by `agentic-org domain doctor`.
#[derive(Debug, Clone, Serialize)]
pub struct DomainDoctorReport {
    pub instance: String,
    pub domain: String,
    pub origin: String,
    pub ok: bool,
    pub checks: Vec<DoctorCheck>,
}

/// Resolves which service account `domain` commands act on.
///
/// Unlike `admin reset` (SIGN-30), `sudo agentic-org domain enable|disable` is supported on
/// both Linux and macOS (e.g. headless SSH), so root always resolves `--user` or `SUDO_UID`.
pub(crate) fn domain_service_account(
    me: u32,
    named: Option<&str>,
    sudo_uid: Option<&str>,
    by_name: impl Fn(&str) -> Option<Account>,
    by_id: impl Fn(u32) -> Option<Account>,
) -> Result<Option<Account>, String> {
    let unknown = |account: &str| format!("this machine has no account {account:?}");
    if me != 0 {
        return match named {
            None => Ok(None),
            Some(account) => match by_name(account) {
                Some(found) if found.uid == me => Ok(None),
                Some(_) => Err(format!(
                    "--user {account} names another account: only root acts for another user"
                )),
                None => Err(unknown(account)),
            },
        };
    }
    let account = match (named, sudo_uid) {
        (Some(account), _) => by_name(account).ok_or_else(|| unknown(account))?,
        (None, Some(uid)) => uid
            .parse()
            .ok()
            .and_then(by_id)
            .ok_or_else(|| unknown(uid))?,
        (None, None) => {
            return Err(
                "as root, name the user the service runs as: agentic-org domain <command> \
                 --user <service user>"
                    .into(),
            )
        }
    };
    if account.uid == 0 {
        return Err("the service does not run as root; name the user it runs as".into());
    }
    Ok(Some(account))
}

struct TargetInstance {
    account: Option<Account>,
    instance_name: Option<String>,
    instance_id: String,
    host_socket: PathBuf,
    bridge_socket: PathBuf,
    origin: String,
    /// Verified `(loopback_ip, slot, dns_port)` persisted in `instance.json` when this instance
    /// is currently configured on a local `.internal` domain.
    persisted_local_slot: Option<(Ipv4Addr, u8, u16)>,
}

fn fallback_ingress_target(
    name: Option<&str>,
    persisted: Option<(Ipv4Addr, u8, u16)>,
) -> LocalIngressTarget {
    let named = name.filter(|n| *n != "default").map(str::to_owned);
    let parsed_domain = org_local_ingress::instance_domain(named.as_deref()).ok();
    let domain = parsed_domain
        .clone()
        .unwrap_or_else(|| org_local_ingress::LOCAL_DOMAIN.to_owned());
    if let Some((ip, slot, dns_port)) = persisted {
        return LocalIngressTarget {
            instance_name: named,
            domain,
            loopback_ip: ip,
            dns_port,
            slot,
        };
    }
    if let Some(valid_domain) = parsed_domain.as_deref() {
        if let Some((ip, port)) = org_platform_host::local_ingress::installed_loopback_ip_and_port(
            valid_domain,
            named.as_deref(),
        ) {
            if let Some(slot) = org_local_ingress::slot_from_loopback_ip(ip) {
                return LocalIngressTarget {
                    instance_name: named,
                    domain,
                    loopback_ip: ip,
                    dns_port: port
                        .unwrap_or_else(|| org_local_ingress::slot_preferred_dns_port(slot)),
                    slot,
                };
            }
        }
    }
    let slot = if named.is_some() {
        org_local_ingress::FIRST_NAMED_SLOT
    } else {
        org_local_ingress::DEFAULT_SLOT
    };
    LocalIngressTarget {
        instance_name: named,
        domain,
        loopback_ip: org_local_ingress::slot_loopback_ip(slot),
        dns_port: org_local_ingress::slot_preferred_dns_port(slot),
        slot,
    }
}

fn ingress_target_from_view(
    name: Option<&str>,
    view: &LocalDomainView,
    persisted: Option<(Ipv4Addr, u8, u16)>,
) -> LocalIngressTarget {
    let fallback = fallback_ingress_target(name, persisted);
    let loopback_ip = view
        .loopback_ip
        .as_deref()
        .and_then(|s| s.parse::<Ipv4Addr>().ok())
        .unwrap_or(fallback.loopback_ip);
    let slot = org_local_ingress::slot_from_loopback_ip(loopback_ip).unwrap_or(fallback.slot);
    let dns_port = view
        .dns_port
        .filter(|p| *p > 0)
        .unwrap_or_else(|| org_local_ingress::slot_preferred_dns_port(slot));
    let domain = if view.domain.is_empty() {
        fallback.domain
    } else {
        view.domain.clone()
    };
    LocalIngressTarget {
        instance_name: fallback.instance_name,
        domain,
        loopback_ip,
        dns_port,
        slot,
    }
}

/// Resolves the verified `(loopback_ip, slot)` owned by this instance for uninstall teardown.
/// Never guesses a slot for a named instance so offline teardown cannot remove a sibling's
/// loopback alias or Linux dummy link.
fn verified_uninstall_slot(
    domain: &str,
    instance_name: Option<&str>,
    live_view: Option<&LocalDomainView>,
    persisted: Option<(Ipv4Addr, u8, u16)>,
) -> Option<(Ipv4Addr, u8)> {
    if let Some(view) = live_view.filter(|v| v.enabled) {
        if let Some(ip) = view
            .loopback_ip
            .as_deref()
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
        {
            if let Some(slot) = org_local_ingress::slot_from_loopback_ip(ip) {
                return Some((ip, slot));
            }
        }
    }
    if let Some((ip, slot, _)) = persisted {
        return Some((ip, slot));
    }
    if let Some((ip, _)) =
        org_platform_host::local_ingress::installed_loopback_ip_and_port(domain, instance_name)
    {
        if let Some(slot) = org_local_ingress::slot_from_loopback_ip(ip) {
            return Some((ip, slot));
        }
    }
    if instance_name.is_none() {
        return Some((
            org_local_ingress::LOOPBACK_IP,
            org_local_ingress::DEFAULT_SLOT,
        ));
    }
    None
}

fn to_platform_target(
    t: &LocalIngressTarget,
) -> org_platform_host::local_ingress::LocalIngressTarget {
    org_platform_host::local_ingress::LocalIngressTarget {
        instance_name: t.instance_name.clone(),
        domain: t.domain.clone(),
        loopback_ip: t.loopback_ip,
        dns_port: t.dns_port,
        slot: t.slot,
    }
}

fn resolve_target(name: Option<&str>, user: Option<&str>) -> Result<TargetInstance, HostCliError> {
    let account = domain_service_account(
        org_host::home::euid(),
        user,
        std::env::var("SUDO_UID").ok().as_deref(),
        account_by_name,
        account_by_id,
    )
    .map_err(HostCliError::usage)?;

    let found = match account {
        Some(acct) => as_account(acct, || {
            let paths = org_host::human::paths(name)?;
            registered_with_local_domain(&paths, name)
        }),
        None => {
            let paths = org_host::human::paths(name)?;
            registered_with_local_domain(&paths, name)
        }
    }
    .map_err(|msg| HostCliError::runtime(org_host::host_log::untrusted(&msg)))?;

    let (_record, instance_id, host_socket, origin, browser, saved_dns_port) = found;
    let persisted_local_slot = browser.filter(|l| l.is_local_domain()).and_then(|l| {
        let IpAddr::V4(ip) = l.address() else {
            return None;
        };
        let slot = org_local_ingress::slot_from_loopback_ip(ip)?;
        let dns_port =
            saved_dns_port.unwrap_or_else(|| org_local_ingress::slot_preferred_dns_port(slot));
        Some((ip, slot, dns_port))
    });
    let runtime_dir = host_socket
        .parent()
        .unwrap_or_else(|| Path::new("/"))
        .to_path_buf();
    let bridge_socket = runtime_dir.join(org_local_ingress::FD_BRIDGE_SOCKET_NAME);
    Ok(TargetInstance {
        account,
        instance_name: name.filter(|n| *n != "default").map(str::to_owned),
        instance_id,
        host_socket,
        bridge_socket,
        origin: origin.as_str().to_owned(),
        persisted_local_slot,
    })
}

enum HostCallOutcome<T> {
    Answered(Result<T, HostCliError>),
    Offline(String),
}

fn call_host_if_reachable<T, F>(
    target: &TargetInstance,
    name: Option<&str>,
    call: F,
) -> HostCallOutcome<T>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
    F: FnOnce(&mut Wire) -> Result<T, HostCliError>,
{
    #[derive(serde::Serialize, serde::Deserialize)]
    enum ChildOutcome<U> {
        Offline(String),
        RpcOk(U),
        RpcErr(String),
    }

    let socket = target.host_socket.clone();
    let instance_id = target.instance_id.clone();
    match target.account {
        // When running as root (`sudo agentic-org domain ...`), execute the `host.sock` RPC leg
        // inside a privilege-dropped child (`as_account_within`) so the client connects as the
        // service user, matching `expected_uid` and macOS audit-token checks on both OSes.
        Some(acct) => match as_account_within(acct, HOST_CALL_TIMEOUT, move || {
            let mut wire = match connect(&socket, &instance_id) {
                Ok(w) => w,
                Err(why) => return Ok(ChildOutcome::Offline(not_running(name, why))),
            };
            Ok(match call(&mut wire) {
                Ok(val) => ChildOutcome::RpcOk(val),
                Err(err) => ChildOutcome::RpcErr(err.message),
            })
        }) {
            Ok(ChildOutcome::Offline(why)) => HostCallOutcome::Offline(why),
            Ok(ChildOutcome::RpcOk(val)) => HostCallOutcome::Answered(Ok(val)),
            Ok(ChildOutcome::RpcErr(msg)) => HostCallOutcome::Answered(Err(HostCliError::runtime(
                org_host::host_log::untrusted(&msg),
            ))),
            Err(why) => HostCallOutcome::Answered(Err(HostCliError::runtime(
                org_host::host_log::untrusted(&why),
            ))),
        },
        None => match connect(&socket, &instance_id) {
            Ok(mut wire) => HostCallOutcome::Answered(call(&mut wire)),
            Err(why) => HostCallOutcome::Offline(not_running(name, why)),
        },
    }
}

fn call_host<T, F>(target: &TargetInstance, name: Option<&str>, call: F) -> Result<T, HostCliError>
where
    T: serde::Serialize + serde::de::DeserializeOwned,
    F: FnOnce(&mut Wire) -> Result<T, HostCliError>,
{
    match call_host_if_reachable(target, name, call) {
        HostCallOutcome::Answered(res) => res,
        HostCallOutcome::Offline(why) => Err(HostCliError::runtime(why)),
    }
}

fn not_running(name: Option<&str>, why: String) -> String {
    format!(
        "{why}; ensure the service is running with agentic-org service start{}",
        name.map(|n| format!(" --name {n}")).unwrap_or_default()
    )
}

fn map_platform_error(err: PlatformError) -> HostCliError {
    match err {
        PlatformError::ElevationCancelled => HostCliError::cancelled(),
        PlatformError::PreflightFailed(_) => HostCliError::refused(None, err.to_string()),
        PlatformError::Unsupported(_)
        | PlatformError::HeadlessFallbackRequired { .. }
        | PlatformError::Failed(_) => HostCliError::runtime(err.to_string()),
    }
}

/// Queries `https://agentic-org.internal` ingress status from the running host, falling back to
/// OS-only status when the host service is offline.
pub fn domain_status(
    name: Option<&str>,
    user: Option<&str>,
) -> Result<LocalDomainView, HostCliError> {
    let target = resolve_target(name, user)?;
    match call_host(&target, name, |wire| {
        wire.call::<LocalDomainStatus>(&LocalDomainStatusParams {}, None)
            .map_err(|err| HostCliError::runtime(fail("reading local-domain status", err)))
    }) {
        Ok(view) => Ok(view),
        Err(offline_err) => Ok(offline_status_view(&target, offline_err.message)),
    }
}

fn offline_status_view(target: &TargetInstance, offline_reason: String) -> LocalDomainView {
    let ingress =
        fallback_ingress_target(target.instance_name.as_deref(), target.persisted_local_slot);
    let mut issues = vec![format!("host service unreachable: {offline_reason}")];
    let os = match bootstrap::status(&HostOsPlatform, &ingress, &target.bridge_socket) {
        Ok(st) => st,
        Err(err) => {
            issues.push(err.to_string());
            bootstrap::PlatformStatus {
                dns_configured: false,
                socket_activation_installed: false,
                socket_activation_active: false,
                ca_trusted: false,
                bridge_socket_present: target.bridge_socket.exists(),
                detail: Vec::new(),
            }
        }
    };
    LocalDomainView {
        enabled: false,
        domain: ingress.domain.clone(),
        origin: org_local_ingress::origin_for_domain(&ingress.domain),
        active_origin: target.origin.clone(),
        loopback_ip: Some(ingress.loopback_ip.to_string()),
        dns_port: Some(ingress.dns_port),
        dns_running: false,
        redirect_http_active: false,
        redirect_legacy_port: None,
        ca_fingerprint: None,
        leaf_fingerprint: None,
        os_dns_configured: os.dns_configured,
        os_socket_activation_installed: os.socket_activation_installed,
        os_socket_activation_active: os.socket_activation_active,
        os_ca_trusted: os.ca_trusted,
        bridge_socket_present: os.bridge_socket_present,
        headless_fallback_command: None,
        pending: false,
        last_error: None,
        issues,
    }
}

/// Enables `https://agentic-org.internal` local domain ingress.
///
/// Prepares the public Local Root CA over `host.sock`, applies OS artifacts in the CLI process
/// (so interactive Touch ID / polkit runs directly in the caller's session with no RPC timeout
/// and preserves exact `Cancelled` / `PreflightFailed` / `HeadlessFallbackRequired` errors), and
/// then instructs the host to live-swap its web supervisor (`skip_os_install: true`) without
/// restarting `agentic-org-office`.
pub fn domain_enable(
    name: Option<&str>,
    user: Option<&str>,
) -> Result<LocalDomainView, HostCliError> {
    let target = resolve_target(name, user)?;
    let prepared: LocalDomainPrepareResult = call_host(&target, name, |wire| {
        wire.call::<LocalDomainPrepare>(&LocalDomainPrepareParams {}, None)
            .map_err(|err| HostCliError::runtime(fail("preparing local-domain CA", err)))
    })?;
    let agentic_org_bin = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|err| HostCliError::runtime(format!("locating agentic-org: {err}")))?;
    let loopback_ip = prepared
        .loopback_ip
        .parse::<Ipv4Addr>()
        .map_err(|err| HostCliError::runtime(format!("invalid loopback IP from host: {err}")))?;
    let spec = InstallSpec {
        ca_cert_pem: prepared.ca_cert_pem,
        target_user: prepared.target_user,
        target_group: prepared.target_group,
        agentic_org_bin,
        bridge_socket_path: PathBuf::from(&prepared.bridge_socket_path),
        instance_name: name.filter(|n| *n != "default").map(str::to_owned),
        domain: prepared.domain,
        loopback_ip,
        dns_port: prepared.dns_port,
        slot: prepared.slot,
    };
    match bootstrap::enable(&HostOsPlatform, &spec) {
        Ok(_) => {}
        Err(PlatformError::HeadlessFallbackRequired { command, reason }) => {
            let mut view = match call_host(&target, name, |wire| {
                wire.call::<LocalDomainStatus>(&LocalDomainStatusParams {}, None)
                    .map_err(|err| HostCliError::runtime(fail("reading local-domain status", err)))
            }) {
                Ok(v) => v,
                Err(_) => offline_status_view(&target, reason.clone()),
            };
            view.headless_fallback_command = Some(command);
            if !view.issues.iter().any(|item| item == &reason) {
                view.issues.push(reason);
            }
            return Ok(view);
        }
        Err(err) => return Err(map_platform_error(err)),
    }
    let expected_ca_fingerprint = Some(prepared.ca_fingerprint);
    call_host(&target, name, move |wire| {
        wire.call::<LocalDomainEnable>(
            &LocalDomainEnableParams {
                skip_os_install: true,
                expected_ca_fingerprint,
            },
            None,
        )
        .map_err(|err| HostCliError::runtime(fail("enabling local domain", err)))
    })
}

/// Disables `https://agentic-org.internal` ingress, live-swapping back to Tier-1 loopback HTTP
/// without restarting `agentic-org-office` and removing OS local-ingress artifacts in the CLI
/// process (also allowing OS artifact cleanup when the host service is offline).
pub fn domain_disable(
    name: Option<&str>,
    user: Option<&str>,
) -> Result<LocalDomainView, HostCliError> {
    let target = resolve_target(name, user)?;
    let live_view = match call_host_if_reachable(&target, name, |wire| {
        wire.call::<LocalDomainStatus>(&LocalDomainStatusParams {}, None)
            .map_err(|err| HostCliError::runtime(fail("reading local-domain status", err)))
    }) {
        HostCallOutcome::Answered(Ok(view)) => Some(view),
        _ => None,
    };
    let domain = org_local_ingress::instance_domain(target.instance_name.as_deref())
        .map_err(HostCliError::usage)?;
    let verified_slot = verified_uninstall_slot(
        &domain,
        target.instance_name.as_deref(),
        live_view.as_ref(),
        target.persisted_local_slot,
    );
    let host_was_live =
        classify_disable_host_outcome(call_host_if_reachable(&target, name, |wire| {
            wire.call::<LocalDomainDisable>(
                &LocalDomainDisableParams {
                    skip_os_uninstall: true,
                },
                None,
            )
            .map_err(|err| HostCliError::runtime(fail("disabling local domain", err)))
        }))?;
    let spec = UninstallSpec {
        bridge_socket_path: target.bridge_socket.clone(),
        instance_name: target.instance_name.clone(),
        domain,
        loopback_ip: verified_slot.map(|(ip, _)| ip),
        slot: verified_slot.map(|(_, slot)| slot),
    };
    match bootstrap::disable(&HostOsPlatform, &spec) {
        Ok(()) => {}
        Err(PlatformError::HeadlessFallbackRequired { command, reason }) => {
            let mut view = if host_was_live {
                domain_status(name, user)?
            } else {
                offline_status_view(&target, "host was not running".to_owned())
            };
            view.headless_fallback_command = Some(command);
            if !view.issues.iter().any(|item| item == &reason) {
                view.issues.push(reason);
            }
            return Ok(view);
        }
        Err(err) => return Err(map_platform_error(err)),
    }
    if host_was_live {
        return domain_status(name, user);
    }
    Ok(offline_status_view(
        &target,
        "host was not running; OS artifacts removed".to_owned(),
    ))
}

fn classify_disable_host_outcome(
    outcome: HostCallOutcome<LocalDomainView>,
) -> Result<bool, HostCliError> {
    match outcome {
        HostCallOutcome::Answered(Ok(_)) => Ok(true),
        HostCallOutcome::Answered(Err(err)) => Err(err),
        HostCallOutcome::Offline(_) => Ok(false),
    }
}

/// Runs read-only diagnostics verifying wildcard `:443`/`:80` conflicts, OS prerequisites,
/// split-DNS routing, socket activation, CA trust, live DNS resolution, and live TLS handshake.
pub fn domain_doctor(
    name: Option<&str>,
    user: Option<&str>,
) -> Result<DomainDoctorReport, HostCliError> {
    let instance_label = name.unwrap_or("default").to_owned();
    let resolved = resolve_target(name, user).ok();
    let bridge_socket = resolved
        .as_ref()
        .map(|t| t.bridge_socket.clone())
        .unwrap_or_else(|| PathBuf::from(org_local_ingress::FD_BRIDGE_SOCKET_NAME));
    let persisted_slot = resolved.as_ref().and_then(|t| t.persisted_local_slot);
    let ingress_target = resolved
        .as_ref()
        .and_then(|t| {
            match call_host_if_reachable(t, name, |wire| {
                wire.call::<LocalDomainStatus>(&LocalDomainStatusParams {}, None)
                    .map_err(|err| HostCliError::runtime(fail("reading local-domain status", err)))
            }) {
                HostCallOutcome::Answered(Ok(view)) => {
                    Some(ingress_target_from_view(name, &view, persisted_slot))
                }
                _ => None,
            }
        })
        .unwrap_or_else(|| fallback_ingress_target(name, persisted_slot));

    let mut report = bootstrap::doctor(&HostOsPlatform, &ingress_target, &bridge_socket);
    report.checks.push(check_dns_responder(&ingress_target));
    report
        .checks
        .push(check_system_dns_resolution(&ingress_target));
    report
        .checks
        .push(check_live_tls_handshake(&ingress_target));

    let ok = report.checks.iter().all(|c| c.ok);
    Ok(DomainDoctorReport {
        instance: instance_label,
        origin: org_local_ingress::origin_for_domain(&ingress_target.domain),
        domain: ingress_target.domain,
        ok,
        checks: report.checks,
    })
}

fn check_dns_responder(target: &LocalIngressTarget) -> DoctorCheck {
    let addr = SocketAddr::new(IpAddr::V4(target.loopback_ip), target.dns_port);
    match org_local_ingress::dns::probe_a_record(addr, &target.domain, PROBE_TIMEOUT) {
        Ok(ip) if ip == target.loopback_ip => DoctorCheck {
            name: "dns_responder".to_owned(),
            ok: true,
            detail: format!("{addr} resolved {} -> {ip}", target.domain),
        },
        Ok(ip) => DoctorCheck {
            name: "dns_responder".to_owned(),
            ok: false,
            detail: format!(
                "{addr} resolved {} to unexpected IP {ip} (expected {})",
                target.domain, target.loopback_ip
            ),
        },
        Err(err) => DoctorCheck {
            name: "dns_responder".to_owned(),
            ok: false,
            detail: format!("embedded DNS responder at {addr} failed: {err}"),
        },
    }
}

fn check_system_dns_resolution(target: &LocalIngressTarget) -> DoctorCheck {
    let expected = IpAddr::V4(target.loopback_ip);
    let lookup = (target.domain.as_str(), org_local_ingress::HTTPS_PORT);
    match lookup.to_socket_addrs() {
        Ok(addrs) => {
            let ips: Vec<IpAddr> = addrs.map(|a| a.ip()).collect();
            if ips.contains(&expected) {
                DoctorCheck {
                    name: "dns_resolution".to_owned(),
                    ok: true,
                    detail: format!("OS resolver resolved {} -> {expected}", target.domain),
                }
            } else {
                DoctorCheck {
                    name: "dns_resolution".to_owned(),
                    ok: false,
                    detail: format!(
                        "OS resolver returned {ips:?} for {} (expected {expected})",
                        target.domain
                    ),
                }
            }
        }
        Err(err) => DoctorCheck {
            name: "dns_resolution".to_owned(),
            ok: false,
            detail: format!("OS resolver could not resolve {}: {err}", target.domain),
        },
    }
}

fn check_live_tls_handshake(target: &LocalIngressTarget) -> DoctorCheck {
    let platform_target = to_platform_target(target);
    let Some(ca_pem) = org_platform_host::local_ingress::installed_ca_cert_pem(&platform_target)
    else {
        return DoctorCheck {
            name: "tls_handshake".to_owned(),
            ok: false,
            detail:
                "cannot verify live TLS handshake: Local Root CA is not installed in OS trust store"
                    .to_owned(),
        };
    };
    let addr = SocketAddr::new(
        IpAddr::V4(target.loopback_ip),
        org_local_ingress::HTTPS_PORT,
    );
    match probe_tls_handshake(addr, &target.domain, &ca_pem, PROBE_TIMEOUT) {
        Ok(fp) => DoctorCheck {
            name: "tls_handshake".to_owned(),
            ok: true,
            detail: format!(
                "verified TLS handshake to {addr} (SNI={}, leaf sha256={fp})",
                target.domain
            ),
        },
        Err(err) => DoctorCheck {
            name: "tls_handshake".to_owned(),
            ok: false,
            detail: format!("live TLS handshake to {addr} failed: {err}"),
        },
    }
}

/// Performs a bounded live TLS handshake against `addr` using SNI `domain` and verifies the peer
/// certificate chain against the PEM-encoded `ca_pem`, returning the leaf SHA-256 fingerprint.
pub(crate) fn probe_tls_handshake(
    addr: SocketAddr,
    domain: &str,
    ca_pem: &str,
    timeout: Duration,
) -> Result<String, String> {
    let mut roots = rustls::RootCertStore::empty();
    let mut added = 0usize;
    for cert in CertificateDer::pem_slice_iter(ca_pem.as_bytes()) {
        let cert = cert.map_err(|err| format!("invalid CA certificate PEM: {err}"))?;
        roots
            .add(cert)
            .map_err(|err| format!("failed to load CA into trust store: {err}"))?;
        added += 1;
    }
    if added == 0 {
        return Err("CA PEM contained no certificates".to_owned());
    }

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| format!("TLS protocol config error: {err}"))?
        .with_root_certificates(roots)
        .with_no_client_auth();

    let server_name = ServerName::try_from(domain.to_owned())
        .map_err(|err| format!("invalid SNI `{domain}`: {err}"))?;
    let mut conn = rustls::ClientConnection::new(Arc::new(config), server_name)
        .map_err(|err| format!("TLS client init failed: {err}"))?;

    let mut tcp = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|err| format!("TCP connect to {addr}: {err}"))?;
    tcp.set_read_timeout(Some(timeout))
        .map_err(|err| format!("set TCP read timeout: {err}"))?;
    tcp.set_write_timeout(Some(timeout))
        .map_err(|err| format!("set TCP write timeout: {err}"))?;

    conn.complete_io(&mut tcp)
        .map_err(|err| format!("TLS handshake failed: {err}"))?;

    let peer_leaf = conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .ok_or_else(|| "server presented no certificate".to_owned())?;
    let digest = Sha256::digest(peer_leaf.as_ref());
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Hidden privileged helper (`agentic-org domain _apply-root --spec <path>`).
pub fn domain_apply_root(spec: &Path) -> Result<(), HostCliError> {
    org_platform_host::local_ingress::apply_root_spec_file(spec)
        .map_err(|err| HostCliError::runtime(err.to_string()))
}

/// Hidden long-lived PID 1-activated FD holder (`agentic-org domain _fd-holder --socket <path>`).
///
/// Adopts the PID 1-activated `:443` and `:80` listeners and serves them over the owner-only
/// Unix socket in a loop until `SIGTERM` or `SIGINT`, never exiting after sending FDs (avoiding
/// PID 1 spawn storms).
pub fn domain_fd_holder(socket: &Path) -> Result<(), HostCliError> {
    let signals = org_host::signals::ShutdownSignals::block()
        .map_err(|err| HostCliError::runtime(format!("blocking stop signals: {err}")))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    std::thread::Builder::new()
        .name("fd-holder-signals".to_owned())
        .spawn(move || {
            let _ = signals.wait();
            stop_flag.store(true, Ordering::Relaxed);
        })
        .map_err(|err| HostCliError::runtime(format!("spawning signal waiter: {err}")))?;

    let listeners = org_platform_host::local_ingress::adopt_activated_listeners()
        .map_err(|err| HostCliError::runtime(err.to_string()))?;

    org_local_ingress::fd_bridge::run_fd_holder(socket, listeners.https, listeners.http, || {
        stop.load(Ordering::Relaxed)
    })
    .map_err(|err| HostCliError::runtime(format!("FD holder failed: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn domain_service_account_handles_user_and_root_modes() {
        let alice = Account {
            uid: 1000,
            gid: 1000,
        };
        let bob = Account {
            uid: 1001,
            gid: 1001,
        };
        let root = Account { uid: 0, gid: 0 };
        let by_name = |n: &str| match n {
            "alice" => Some(alice),
            "bob" => Some(bob),
            "root" => Some(root),
            _ => None,
        };
        let by_id = |id: u32| match id {
            1000 => Some(alice),
            1001 => Some(bob),
            0 => Some(root),
            _ => None,
        };

        assert_eq!(
            domain_service_account(1000, None, None, by_name, by_id).unwrap(),
            None
        );
        assert_eq!(
            domain_service_account(1000, Some("alice"), None, by_name, by_id).unwrap(),
            None
        );
        assert!(domain_service_account(1000, Some("bob"), None, by_name, by_id).is_err());
        assert_eq!(
            domain_service_account(0, None, Some("1000"), by_name, by_id).unwrap(),
            Some(alice)
        );
        assert_eq!(
            domain_service_account(0, Some("bob"), Some("1000"), by_name, by_id).unwrap(),
            Some(bob)
        );
        assert!(domain_service_account(0, None, None, by_name, by_id).is_err());
        assert!(domain_service_account(0, Some("root"), None, by_name, by_id).is_err());
    }

    #[test]
    fn probe_tls_handshake_verifies_local_ca_signed_leaf_and_rejects_wrong_sni() {
        let now = org_host::web_tls::now().unwrap();
        let ca = org_local_ingress::pki::mint_local_ca(now).unwrap();
        let leaf = org_local_ingress::pki::mint_leaf(&ca.cert_pem, &ca.key_pem, now).unwrap();

        let certs: Vec<CertificateDer<'static>> =
            CertificateDer::pem_slice_iter(leaf.checked.chain().as_bytes())
                .map(|r| r.unwrap())
                .collect();
        let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(leaf.checked.key().as_bytes())
            .unwrap();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let server_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(certs, key)
                .unwrap(),
        );

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server_handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut conn = rustls::ServerConnection::new(Arc::clone(&server_cfg)).unwrap();
                let _ = conn.complete_io(&mut stream);
            }
        });

        let fp = probe_tls_handshake(
            addr,
            org_local_ingress::LOCAL_DOMAIN,
            &ca.cert_pem,
            Duration::from_secs(3),
        )
        .expect("valid local-CA handshake must succeed");
        assert_eq!(fp.len(), 64);

        let wrong_sni =
            probe_tls_handshake(addr, "evil.example", &ca.cert_pem, Duration::from_secs(3));
        assert!(wrong_sni.is_err(), "wrong SNI must fail verification");

        server_handle.join().unwrap();
    }

    #[test]
    fn disable_host_outcome_propagates_live_refusals_and_only_treats_offline_as_not_running() {
        let live_refusal = HostCallOutcome::Answered(Err(HostCliError::runtime(
            "disabling local domain: refused",
        )));
        let err = classify_disable_host_outcome(live_refusal).unwrap_err();
        assert!(err.message.contains("refused"), "{err:?}");

        assert!(!classify_disable_host_outcome(HostCallOutcome::Offline(
            "host.sock not found".to_owned()
        ))
        .unwrap());
    }
}
