//! `agentic-org domain` host operations (`enable`, `disable`, `status`, `doctor`,
//! `uninstall-router`, and the hidden privileged/PID 1 entry points `_apply-root` and `_router`,
//! `ADR-0047`).

use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::cli_error::HostCliError;
use crate::local_ca_provider::{ensure_machine_pki, LocalCaProvider};
use org_host::human::Wire;
use org_host::local_domain::HostOsPlatform;
use org_host_control::local_domain::{
    LocalDomainDisable, LocalDomainDisableParams, LocalDomainEnable, LocalDomainEnableParams,
    LocalDomainStatus, LocalDomainStatusParams, LocalDomainView,
};
use org_local_ingress::bootstrap::{
    self, DoctorCheck, InstallSpec, LocalIngressTarget, PlatformError, PlatformStatus,
    UninstallSpec,
};
use org_local_ingress::registry::{
    load_route, load_state, save_state, unregister_route, MachineIngressState,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::account::{account_by_id, account_by_name, as_account, as_account_within, Account};
use super::output::fail;
use super::wire::{connect, registered_with_origin};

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
    instance_slug: String,
    instance_id: String,
    host_socket: PathBuf,
    state_dir: PathBuf,
    origin: String,
}

fn machine_state_dir(paths: &org_host::instance::setup::Paths) -> PathBuf {
    paths.locator.join("local-ingress")
}

fn resolve_account(user: Option<&str>) -> Result<Option<Account>, HostCliError> {
    domain_service_account(
        org_host::home::euid(),
        user,
        std::env::var("SUDO_UID").ok().as_deref(),
        account_by_name,
        account_by_id,
    )
    .map_err(HostCliError::usage)
}

fn resolve_machine_state_dir(account: Option<Account>) -> Result<PathBuf, HostCliError> {
    match account {
        Some(acct) => as_account(acct, || {
            let paths = org_host::human::paths(None)?;
            Ok(machine_state_dir(&paths))
        }),
        None => {
            let paths = org_host::human::paths(None)?;
            Ok(machine_state_dir(&paths))
        }
    }
    .map_err(|msg| HostCliError::runtime(org_host::host_log::untrusted(&msg)))
}

fn resolve_target(name: Option<&str>, user: Option<&str>) -> Result<TargetInstance, HostCliError> {
    let account = resolve_account(user)?;
    let slug = org_local_ingress::instance_route_slug(name).map_err(HostCliError::usage)?;

    let found = match account {
        Some(acct) => as_account(acct, || {
            let paths = org_host::human::paths(name)?;
            let state_dir = machine_state_dir(&paths);
            let (_record, id, socket, origin) = registered_with_origin(&paths, name)?;
            Ok((id, socket, origin.as_str().to_owned(), state_dir))
        }),
        None => {
            let paths = org_host::human::paths(name)?;
            let state_dir = machine_state_dir(&paths);
            let (_record, id, socket, origin) = registered_with_origin(&paths, name)?;
            Ok((id, socket, origin.as_str().to_owned(), state_dir))
        }
    }
    .map_err(|msg| HostCliError::runtime(org_host::host_log::untrusted(&msg)))?;

    let (instance_id, host_socket, origin, state_dir) = found;
    Ok(TargetInstance {
        account,
        instance_slug: slug,
        instance_id,
        host_socket,
        state_dir,
        origin,
    })
}

fn target_uid(account: Option<Account>) -> u32 {
    account.map_or_else(org_platform::posix::effective_uid, |a| a.uid)
}

fn target_user_and_group(account: Option<Account>) -> Result<(String, String), HostCliError> {
    let uid = target_uid(account);
    let entry = org_platform::posix::account_by_uid(uid)
        .map_err(|_| HostCliError::runtime("cannot inspect OS user account"))?
        .ok_or_else(|| HostCliError::runtime("OS user account not found"))?;
    let user = entry
        .name
        .and_then(|n| n.into_string().ok())
        .ok_or_else(|| HostCliError::runtime("OS username is not UTF-8"))?;
    let group = std::process::Command::new("/usr/bin/id")
        .args(["-gn", &user])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|g| !g.is_empty())
        .unwrap_or_else(|| entry.gid.to_string());
    Ok((user, group))
}

fn machine_target_from_state(state: Option<&MachineIngressState>) -> LocalIngressTarget {
    match state {
        Some(st) => LocalIngressTarget {
            domain: st.base_domain.clone(),
            loopback_ip: org_local_ingress::LOOPBACK_IP,
            dns_port: st.dns_port,
        },
        None => LocalIngressTarget::machine_default(),
    }
}

fn to_platform_target(
    t: &LocalIngressTarget,
) -> org_platform_host::local_ingress::LocalIngressTarget {
    org_platform_host::local_ingress::LocalIngressTarget {
        domain: t.domain.clone(),
        loopback_ip: t.loopback_ip,
        dns_port: t.dns_port,
    }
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

/// Queries local-domain status from the running HQ, falling back to shared router + OS status
/// when the HQ service is offline.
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
    let uid = target_uid(target.account);
    let state = load_state(&target.state_dir, uid).ok().flatten();
    let machine_target = machine_target_from_state(state.as_ref());
    let base_domain = machine_target.domain.clone();
    let domain = org_local_ingress::hostname_for_slug(&target.instance_slug, &base_domain);
    let route_registered = load_route(&target.state_dir, &target.instance_slug, uid)
        .ok()
        .flatten()
        .is_some();

    let mut issues = vec![format!("host service unreachable: {offline_reason}")];
    let os = bootstrap::status(&HostOsPlatform, &machine_target, &target.state_dir).unwrap_or_else(
        |err| {
            issues.push(err.to_string());
            PlatformStatus::default()
        },
    );

    LocalDomainView {
        enabled: false,
        domain: domain.clone(),
        origin: org_local_ingress::origin_for_domain(&domain),
        active_origin: target.origin.clone(),
        switcher_url: format!("https://{base_domain}/__hqs"),
        loopback_ip: Some(machine_target.loopback_ip.to_string()),
        dns_port: Some(machine_target.dns_port),
        redirect_legacy_port: None,
        ca_fingerprint: state.as_ref().and_then(|s| s.ca_fingerprint.clone()),
        leaf_fingerprint: state.as_ref().and_then(|s| s.leaf_spki_sha256.clone()),
        os_dns_configured: os.dns_configured,
        os_socket_activation_installed: os.socket_activation_installed,
        os_socket_activation_active: os.socket_activation_active,
        os_ca_trusted: os.ca_trusted,
        router_running: os.router_running,
        route_registered,
        headless_fallback_command: None,
        pending: false,
        last_error: None,
        issues,
    }
}

/// Enables `https://<name>.agentic-org.internal` for an HQ (`ADR-0047`).
///
/// - If the shared machine router on `127.0.0.2` is NOT yet installed/trusted, mints the machine
///   PKI in the service user's OS credential store and installs the single machine router once
///   (requiring one-time OS administrator approval).
/// - If the shared machine router IS already installed, skips OS elevation completely (ZERO
///   admin prompts!) and registers the HQ unprivileged via `local_domain.enable`.
pub fn domain_enable(
    name: Option<&str>,
    user: Option<&str>,
) -> Result<LocalDomainView, HostCliError> {
    let target = resolve_target(name, user)?;
    let uid = target_uid(target.account);
    let existing_state = load_state(&target.state_dir, uid).ok().flatten();
    let machine_target = machine_target_from_state(existing_state.as_ref());
    let os_status = bootstrap::status(&HostOsPlatform, &machine_target, &target.state_dir).ok();
    let router_ready = existing_state.as_ref().is_some_and(|s| s.enabled)
        && os_status.as_ref().is_some_and(|st| {
            st.dns_configured
                && st.socket_activation_installed
                && st.socket_activation_active
                && st.ca_trusted
        });

    if !router_ready {
        let state_dir = target.state_dir.clone();
        let base_domain = machine_target.domain.clone();
        let dns_port = match existing_state.as_ref() {
            Some(st) => st.dns_port,
            None => org_local_ingress::pick_free_dns_port(org_local_ingress::DNS_PORT, &[])
                .unwrap_or(org_local_ingress::DNS_PORT),
        };
        let (ca_cert_pem, mut state) = match target.account {
            Some(acct) => as_account(acct, move || {
                ensure_machine_pki(&state_dir, &base_domain, dns_port)
            })
            .map_err(HostCliError::runtime)?,
            None => ensure_machine_pki(&state_dir, &base_domain, dns_port)
                .map_err(HostCliError::runtime)?,
        };

        let (target_user, target_group) = target_user_and_group(target.account)?;
        let agentic_org_bin = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .map_err(|err| HostCliError::runtime(format!("locating agentic-org: {err}")))?;
        let spec = InstallSpec {
            ca_cert_pem,
            target_user,
            target_group,
            agentic_org_bin,
            state_dir: target.state_dir.clone(),
            domain: state.base_domain.clone(),
            loopback_ip: org_local_ingress::LOOPBACK_IP,
            dns_port: state.dns_port,
        };
        match bootstrap::enable(&HostOsPlatform, &spec) {
            Ok(_) => {}
            Err(PlatformError::HeadlessFallbackRequired { command, reason }) => {
                let mut view = match call_host(&target, name, |wire| {
                    wire.call::<LocalDomainStatus>(&LocalDomainStatusParams {}, None)
                        .map_err(|err| {
                            HostCliError::runtime(fail("reading local-domain status", err))
                        })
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

        state.enabled = true;
        let state_dir = target.state_dir.clone();
        match target.account {
            Some(acct) => as_account(acct, move || {
                save_state(&state_dir, &state).map_err(|e| format!("save state.json: {e}"))
            })
            .map_err(HostCliError::runtime)?,
            None => save_state(&state_dir, &state)
                .map_err(|e| HostCliError::runtime(format!("save state.json: {e}")))?,
        }
    }

    call_host(&target, name, move |wire| {
        wire.call::<LocalDomainEnable>(&LocalDomainEnableParams {}, None)
            .map_err(|err| HostCliError::runtime(fail("enabling local domain", err)))
    })
}

/// Disables local domain ingress for this HQ only (`ADR-0047`), with ZERO OS admin prompts.
///
/// Unregisters `<state_dir>/routes/<slug>.json` and live-swaps this HQ back to Tier-1 loopback
/// HTTP without restarting `agentic-org-office` and without affecting the shared machine router
/// or sibling HQs.
pub fn domain_disable(
    name: Option<&str>,
    user: Option<&str>,
) -> Result<LocalDomainView, HostCliError> {
    let target = resolve_target(name, user)?;
    match call_host_if_reachable(&target, name, |wire| {
        wire.call::<LocalDomainDisable>(&LocalDomainDisableParams {}, None)
            .map_err(|err| HostCliError::runtime(fail("disabling local domain", err)))
    }) {
        HostCallOutcome::Answered(res) => res,
        HostCallOutcome::Offline(_) => {
            let state_dir = target.state_dir.clone();
            let slug = target.instance_slug.clone();
            let _ = match target.account {
                Some(acct) => as_account(acct, move || {
                    unregister_route(&state_dir, &slug).map_err(|e| e.to_string())
                }),
                None => unregister_route(&state_dir, &slug).map_err(|e| e.to_string()),
            };
            Ok(offline_status_view(
                &target,
                "host was not running; HQ route unregistered".to_owned(),
            ))
        }
    }
}

/// Uninstalls the shared machine-wide local ingress router (`127.0.0.2`, OS split-DNS, launchd /
/// systemd units, and Machine Local Root CA trust). Requires one administrator approval.
pub fn domain_uninstall_router(user: Option<&str>) -> Result<(), HostCliError> {
    let account = resolve_account(user)?;
    let state_dir = resolve_machine_state_dir(account)?;
    let uid = target_uid(account);
    let existing = load_state(&state_dir, uid).ok().flatten();
    let domain = existing
        .as_ref()
        .map(|s| s.base_domain.clone())
        .unwrap_or_else(|| org_local_ingress::LOCAL_DOMAIN.to_owned());

    let spec = UninstallSpec {
        state_dir: state_dir.clone(),
        domain,
        loopback_ip: org_local_ingress::LOOPBACK_IP,
    };
    bootstrap::disable(&HostOsPlatform, &spec).map_err(map_platform_error)?;

    if let Some(mut state) = existing {
        state.enabled = false;
        match account {
            Some(acct) => as_account(acct, move || {
                save_state(&state_dir, &state).map_err(|e| e.to_string())
            })
            .map_err(HostCliError::runtime)?,
            None => save_state(&state_dir, &state)
                .map_err(|e| HostCliError::runtime(format!("update state.json: {e}")))?,
        }
    }
    Ok(())
}

/// Runs read-only diagnostics verifying the shared machine router on `127.0.0.2`, OS split-DNS,
/// CA trust, live DNS responder, OS DNS resolution, live TLS handshake, and this HQ's route.
pub fn domain_doctor(
    name: Option<&str>,
    user: Option<&str>,
) -> Result<DomainDoctorReport, HostCliError> {
    let instance_label = name.unwrap_or("default").to_owned();
    let slug = org_local_ingress::instance_route_slug(name).map_err(HostCliError::usage)?;
    let resolved = resolve_target(name, user).ok();
    let account = resolved.as_ref().and_then(|t| t.account);
    let uid = target_uid(account);
    let state_dir = resolved
        .as_ref()
        .map(|t| t.state_dir.clone())
        .or_else(|| resolve_machine_state_dir(account).ok())
        .unwrap_or_else(|| PathBuf::from("local-ingress"));

    let state = load_state(&state_dir, uid).ok().flatten();
    let machine_target = machine_target_from_state(state.as_ref());
    let hq_domain = org_local_ingress::hostname_for_slug(&slug, &machine_target.domain);

    let mut report = bootstrap::doctor(&HostOsPlatform, &machine_target, &state_dir);
    let route = load_route(&state_dir, &slug, uid).ok().flatten();
    report.checks.push(DoctorCheck {
        name: "hq_route".to_owned(),
        ok: route.is_some(),
        detail: match route {
            Some(r) => format!("{hq_domain} registered -> {}", r.upstream_socket.display()),
            None => format!(
                "no route file registered for {slug} in {}",
                state_dir.display()
            ),
        },
    });
    report
        .checks
        .push(check_dns_responder(&machine_target, &hq_domain));
    report
        .checks
        .push(check_system_dns_resolution(&machine_target, &hq_domain));
    report
        .checks
        .push(check_live_tls_handshake(&machine_target, &hq_domain));

    let ok = report.checks.iter().all(|c| c.ok);
    Ok(DomainDoctorReport {
        instance: instance_label,
        origin: org_local_ingress::origin_for_domain(&hq_domain),
        domain: hq_domain,
        ok,
        checks: report.checks,
    })
}

fn check_dns_responder(target: &LocalIngressTarget, query_domain: &str) -> DoctorCheck {
    let addr = SocketAddr::new(IpAddr::V4(target.loopback_ip), target.dns_port);
    match org_local_ingress::dns::probe_a_record(addr, query_domain, PROBE_TIMEOUT) {
        Ok(ip) if ip == target.loopback_ip => DoctorCheck {
            name: "dns_responder".to_owned(),
            ok: true,
            detail: format!("{addr} resolved {query_domain} -> {ip}"),
        },
        Ok(ip) => DoctorCheck {
            name: "dns_responder".to_owned(),
            ok: false,
            detail: format!(
                "{addr} resolved {query_domain} to unexpected IP {ip} (expected {})",
                target.loopback_ip
            ),
        },
        Err(err) => DoctorCheck {
            name: "dns_responder".to_owned(),
            ok: false,
            detail: format!("embedded DNS responder at {addr} failed: {err}"),
        },
    }
}

fn check_system_dns_resolution(target: &LocalIngressTarget, query_domain: &str) -> DoctorCheck {
    let expected = IpAddr::V4(target.loopback_ip);
    let lookup = (query_domain, org_local_ingress::HTTPS_PORT);
    match lookup.to_socket_addrs() {
        Ok(addrs) => {
            let ips: Vec<IpAddr> = addrs.map(|a| a.ip()).collect();
            if ips.contains(&expected) {
                DoctorCheck {
                    name: "dns_resolution".to_owned(),
                    ok: true,
                    detail: format!("OS resolver resolved {query_domain} -> {expected}"),
                }
            } else {
                DoctorCheck {
                    name: "dns_resolution".to_owned(),
                    ok: false,
                    detail: format!(
                        "OS resolver returned {ips:?} for {query_domain} (expected {expected})"
                    ),
                }
            }
        }
        Err(err) => DoctorCheck {
            name: "dns_resolution".to_owned(),
            ok: false,
            detail: format!("OS resolver could not resolve {query_domain}: {err}"),
        },
    }
}

fn check_live_tls_handshake(target: &LocalIngressTarget, sni_domain: &str) -> DoctorCheck {
    let platform_target = to_platform_target(target);
    let Some(ca_pem) = org_platform_host::local_ingress::installed_ca_cert_pem(&platform_target)
    else {
        return DoctorCheck {
            name: "tls_handshake".to_owned(),
            ok: false,
            detail:
                "cannot verify live TLS handshake: Machine Local Root CA is not installed in OS trust store"
                    .to_owned(),
        };
    };
    let addr = SocketAddr::new(
        IpAddr::V4(target.loopback_ip),
        org_local_ingress::HTTPS_PORT,
    );
    match probe_tls_handshake(addr, sni_domain, &ca_pem, PROBE_TIMEOUT) {
        Ok(fp) => DoctorCheck {
            name: "tls_handshake".to_owned(),
            ok: true,
            detail: format!(
                "verified TLS handshake to {addr} (SNI={sni_domain}, leaf sha256={fp})"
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
/// certificate chain against `ca_pem`, returning the leaf SHA-256 fingerprint.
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

/// Hidden long-lived PID 1-activated shared machine router
/// (`agentic-org domain _router --state-dir <path>`, `ADR-0047`).
///
/// Adopts PID 1-activated `:443`, `:80`, and UDP DNS sockets, loads the OS-credential-backed
/// `LocalCaProvider`, and runs `org_local_router::run_router_until` until `SIGTERM` or `SIGINT`.
pub fn domain_router(state_dir: &Path) -> Result<(), HostCliError> {
    let signals = org_host::signals::ShutdownSignals::block()
        .map_err(|err| HostCliError::runtime(format!("blocking stop signals: {err}")))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);
    std::thread::Builder::new()
        .name("local-router-signals".to_owned())
        .spawn(move || {
            let _ = signals.wait();
            stop_flag.store(true, Ordering::Release);
        })
        .map_err(|err| HostCliError::runtime(format!("spawning signal waiter: {err}")))?;

    let activated = org_platform_host::local_ingress::adopt_activated_listeners()
        .map_err(|err| HostCliError::runtime(err.to_string()))?;

    let uid = org_platform::posix::effective_uid();
    let base_domain = match load_state(state_dir, uid) {
        Ok(Some(state)) => state.base_domain,
        Ok(None) => org_local_ingress::LOCAL_DOMAIN.to_owned(),
        Err(err) => {
            return Err(HostCliError::runtime(format!(
                "refusing to start shared local router: unsafe or corrupt state.json: {err}"
            )));
        }
    };

    let provider = Arc::new(LocalCaProvider::new(state_dir.to_path_buf(), base_domain));
    let config = org_local_router::RouterConfig::new(state_dir.to_path_buf(), uid);
    let listeners = org_local_router::RouterListeners {
        https: activated.https,
        http: activated.http,
        dns: activated.dns,
    };

    org_local_router::run_router_until(listeners, config, provider, stop)
        .map_err(|err| HostCliError::runtime(format!("shared local router failed: {err}")))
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
    fn probe_tls_handshake_verifies_real_local_ca_leaf_and_rejects_untrusted_ca() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let ca = org_local_ingress::pki::mint_local_ca(now).unwrap();
        let leaf = org_local_ingress::pki::mint_leaf(&ca.cert_pem, &ca.key_pem, now).unwrap();
        let other_ca = org_local_ingress::pki::mint_local_ca(now + 1).unwrap();

        let certs: Vec<CertificateDer<'static>> =
            CertificateDer::pem_slice_iter(leaf.checked.chain().as_bytes())
                .map(|r| r.unwrap())
                .collect();
        let key = rustls::pki_types::PrivateKeyDer::from_pem_slice(leaf.checked.key().as_bytes())
            .unwrap();
        let server_cfg = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .unwrap(),
        );
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut conn = rustls::ServerConnection::new(Arc::clone(&server_cfg)).unwrap();
                    let _ = conn.complete_io(&mut stream);
                }
            }
        });

        let fp = probe_tls_handshake(
            addr,
            "app.agentic-org.internal",
            &ca.cert_pem,
            Duration::from_secs(3),
        )
        .unwrap();
        assert_eq!(fp.len(), 64);

        assert!(probe_tls_handshake(
            addr,
            "app.agentic-org.internal",
            &other_ca.cert_pem,
            Duration::from_secs(3),
        )
        .is_err());

        let _ = server.join();
    }
}
