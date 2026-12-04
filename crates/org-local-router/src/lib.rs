//! Machine-wide shared local HTTPS ingress router (`ADR-0047`).
//!
//! Pure leaf runtime crate (`#![forbid(unsafe_code)]`, zero `#[cfg(target_os)]`, zero
//! `org-platform-host` dependency):
//! - Adopts already-bound `:443`, `:80`, and optional UDP DNS sockets.
//! - Runs the embedded RFC 1035 DNS responder when `provider.requires_local_dns()` is true.
//! - Serves `:80` `308` permanent redirects to HTTPS.
//! - Terminates TLS on `:443` with a live-reloadable `TlsCertProvider` resolver (including
//!   graceful retry on pre-unlock macOS boot) and reverse-proxies `<slug>.<base_domain>` to each
//!   HQ's confined `0600` Unix socket while serving the apex Machine HQ Switcher on `<base_domain>`.

#![forbid(unsafe_code)]

mod proxy;
mod redirect;
mod switcher;
mod tls;

use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use org_local_ingress::dns::DnsServer;
use org_local_ingress::provider::TlsCertProvider;
use tokio::net::TcpListener as TokioTcpListener;
use tokio::sync::watch;

use crate::proxy::{serve_https_proxy, ProxyContext};
use crate::redirect::serve_http_redirect;
use crate::switcher::ProbeCache;
use crate::tls::RouterTls;

/// Adopted OS listeners passed into [`run_router`] / [`serve_router`].
pub struct RouterListeners {
    pub https: TcpListener,
    pub http: TcpListener,
    pub dns: Option<UdpSocket>,
}

/// Bounded HTTP/TLS connection limits for the machine router.
#[derive(Clone, Copy, Debug)]
pub struct RouterLimits {
    pub connections: usize,
    pub header_bytes: usize,
    pub header_count: usize,
    pub header_timeout: Duration,
    pub handshake_timeout: Duration,
}

impl Default for RouterLimits {
    fn default() -> Self {
        Self {
            connections: 256,
            header_bytes: 16 * 1024,
            header_count: 64,
            header_timeout: Duration::from_secs(10),
            handshake_timeout: Duration::from_secs(10),
        }
    }
}

/// Runtime configuration for the machine-wide local ingress router.
#[derive(Clone, Debug)]
pub struct RouterConfig {
    pub state_dir: PathBuf,
    pub expected_uid: u32,
    pub loopback_ip: Ipv4Addr,
    pub limits: RouterLimits,
    pub renew_interval: Duration,
}

impl RouterConfig {
    pub fn new(state_dir: PathBuf, expected_uid: u32) -> Self {
        Self {
            state_dir,
            expected_uid,
            loopback_ip: org_local_ingress::LOOPBACK_IP,
            limits: RouterLimits::default(),
            renew_interval: Duration::from_secs(6 * 60 * 60),
        }
    }
}

/// Runs the machine-wide router synchronously until `stop` becomes `true`.
pub fn run_router_until(
    listeners: RouterListeners,
    config: RouterConfig,
    provider: Arc<dyn TlsCertProvider>,
    stop: Arc<AtomicBool>,
) -> io::Result<()> {
    run_router(listeners, config, provider, async move {
        while !stop.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
}

/// Runs the machine-wide router synchronously on a dedicated Tokio multi-threaded runtime until
/// `shutdown` resolves.
pub fn run_router<S>(
    listeners: RouterListeners,
    config: RouterConfig,
    provider: Arc<dyn TlsCertProvider>,
    shutdown: S,
) -> io::Result<()>
where
    S: Future<Output = ()> + Send + 'static,
{
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("local-router")
        .enable_all()
        .build()?;
    rt.block_on(serve_router(listeners, config, provider, shutdown))
}

/// Async entry point for running the machine-wide router inside an existing Tokio runtime.
pub async fn serve_router<S>(
    listeners: RouterListeners,
    config: RouterConfig,
    provider: Arc<dyn TlsCertProvider>,
    shutdown: S,
) -> io::Result<()>
where
    S: Future<Output = ()> + Send + 'static,
{
    let base_domain = provider.base_domain().to_ascii_lowercase();

    // Start the embedded RFC 1035 DNS responder if required by the provider (v1 `Internal`).
    let _dns_guard = if provider.requires_local_dns() {
        let Some(udp) = listeners.dns else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "local DNS provider requires an activated UDP DNS socket",
            ));
        };
        Some(DnsServer::start_with_socket(
            udp,
            base_domain.clone(),
            config.loopback_ip,
        )?)
    } else {
        None
    };

    // Load cached TLS identity; tolerate transient pre-unlock failures (e.g. macOS Keychain before
    // login) so DNS and `:80` stay live while the background thread retries until unlocked.
    let initial_bundle = match provider.load_cached() {
        Ok(bundle) => Some(bundle),
        Err(err) => {
            tracing::warn!(
                error = %err,
                "initial TLS certificate load deferred (will retry in background)"
            );
            None
        }
    };
    let tls = Arc::new(
        RouterTls::new(initial_bundle.as_ref())
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?,
    );

    listeners.https.set_nonblocking(true)?;
    listeners.http.set_nonblocking(true)?;
    let https_listener = TokioTcpListener::from_std(listeners.https)?;
    let http_listener = TokioTcpListener::from_std(listeners.http)?;

    // Off-Tokio background thread for pre-unlock certificate retry and periodic renewal.
    let stop_bg = Arc::new(AtomicBool::new(false));
    let bg_handle = spawn_cert_maintenance_thread(
        Arc::clone(&provider),
        Arc::clone(&tls),
        config.renew_interval,
        Arc::clone(&stop_bg),
    );

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let ctx = Arc::new(ProxyContext {
        state_dir: config.state_dir,
        expected_uid: config.expected_uid,
        base_domain: base_domain.clone(),
        probes: Arc::new(ProbeCache::default()),
    });

    let https_task = tokio::spawn(serve_https_proxy(
        https_listener,
        Arc::clone(&tls),
        ctx,
        config.limits,
        shutdown_rx.clone(),
    ));
    let http_task = tokio::spawn(serve_http_redirect(
        http_listener,
        Arc::new(base_domain),
        config.limits,
        shutdown_rx,
    ));

    shutdown.await;
    let _ = shutdown_tx.send(true);
    stop_bg.store(true, Ordering::Release);

    let _ = https_task.await;
    let _ = http_task.await;
    if let Some(handle) = bg_handle {
        let _ = handle.join();
    }
    Ok(())
}

fn spawn_cert_maintenance_thread(
    provider: Arc<dyn TlsCertProvider>,
    tls: Arc<RouterTls>,
    renew_interval: Duration,
    stop: Arc<AtomicBool>,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("local-router-cert".to_owned())
        .spawn(move || {
            let mut retry_secs: u64 = 1;
            let mut next_renew_check = std::time::Instant::now() + renew_interval;

            while !stop.load(Ordering::Acquire) {
                if !tls.has_certificate() {
                    match provider.load_cached() {
                        Ok(bundle) => match tls.replace(&bundle) {
                            Ok(()) => {
                                tracing::info!("loaded deferred local-router TLS certificate");
                                retry_secs = 1;
                                next_renew_check = std::time::Instant::now() + renew_interval;
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "deferred TLS certificate invalid");
                            }
                        },
                        Err(err) => {
                            tracing::debug!(error = %err, retry_secs, "TLS certificate still unavailable");
                        }
                    }
                    sleep_interruptible(Duration::from_secs(retry_secs), &stop);
                    retry_secs = (retry_secs * 2).min(30);
                    continue;
                }

                if std::time::Instant::now() >= next_renew_check {
                    match provider.renew_if_due() {
                        Ok(Some(bundle)) => {
                            if let Err(err) = tls.replace(&bundle) {
                                tracing::warn!(error = %err, "failed to apply renewed TLS cert");
                            } else {
                                tracing::info!("hot-reloaded renewed local-router TLS certificate");
                            }
                        }
                        Ok(None) => {}
                        Err(err) => {
                            tracing::warn!(error = %err, "local-router TLS renewal check failed");
                        }
                    }
                    next_renew_check = std::time::Instant::now() + renew_interval;
                }

                sleep_interruptible(Duration::from_secs(1), &stop);
            }
        })
        .ok()
}

fn sleep_interruptible(total: Duration, stop: &AtomicBool) {
    let step = Duration::from_millis(100);
    let deadline = std::time::Instant::now() + total;
    while !stop.load(Ordering::Acquire) {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep(step.min(deadline - now));
    }
}

#[cfg(test)]
mod tests;
