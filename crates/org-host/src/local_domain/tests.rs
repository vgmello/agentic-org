//! Unit and integration tests for `LocalDomainController` covering:
//! - P0 #1: `prepare()` -> `enable(skip_os_install: true, expected_ca_fingerprint)` preserves one
//!   Local Root CA, verifies served leaf via `rustls`/`webpki`, and fails closed (`Conflict`) on
//!   mismatch without minting a second CA.
//! - P0 #4: browser async enable/disable returns `pending: true` immediately without blocking and
//!   rejects concurrent swaps with `Conflict`.
//! - P1 #5: off-loopback HTTPS is refused with `Conflict` BEFORE mutating `HostSecrets` or DB.
//! - P1 #6: idempotent re-enable against a single-peer `run_fd_holder` completes without hanging.
//! - P1 #7: failed supervisor spawn rolls back `instance.json` and restores prior listen state.

use std::collections::BTreeMap;
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use org_host_control::listen::ListenConfig;
use org_host_control::WebState;
use org_proto::{ErrorCode, Request};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};

use super::{LocalDomainController, WebSwapTemplate};
use crate::control_listener::{Connection, Handler};
use crate::host_secrets::{Error as SecretError, HostSecrets, Name, Value};
use crate::hostdb::memory::MemoryHostStore;
use crate::hostdb::WebTlsStore;
use crate::instance::registry::{Instance, Registry};
use crate::peer::Received;
use crate::server_check::ServerCheck;
use crate::web_tls::WebTls;

#[derive(Default)]
struct MemorySecrets(Mutex<BTreeMap<String, Vec<u8>>>);

impl HostSecrets for MemorySecrets {
    fn put(&self, name: &Name, value: &Value) -> Result<(), SecretError> {
        let mut items = self.0.lock().unwrap();
        if name.is_add_only() && items.contains_key(name.as_str()) {
            return Ok(());
        }
        items.insert(name.as_str().into(), value.expose().to_vec());
        Ok(())
    }

    fn load(&self, name: &Name) -> Result<Option<Value>, SecretError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .get(name.as_str())
            .map(|v| Value::new(v.clone()).unwrap()))
    }

    fn delete(&self, name: &Name) -> Result<(), SecretError> {
        self.0.lock().unwrap().remove(name.as_str());
        Ok(())
    }

    fn list(&self) -> Result<Vec<Name>, SecretError> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .keys()
            .map(|k| Name::parse(k).unwrap())
            .collect())
    }
}

struct NoopHandler;
impl Handler for NoopHandler {
    fn handle(&self, _request: Request, _connection: &Arc<Connection>, _received: Received) {}
}

struct SwapLog {
    listen: Mutex<Option<ListenConfig>>,
    tls: Mutex<Option<Arc<WebTls>>>,
}

fn make_instance(browser: &ListenConfig) -> (tempfile::TempDir, Arc<Instance>, PathBuf) {
    make_named_instance(None, browser)
}

fn make_named_instance(
    name: Option<&str>,
    browser: &ListenConfig,
) -> (tempfile::TempDir, Arc<Instance>, PathBuf) {
    let base_parent = org_platform::dirs::testing::disk_backed_temp().unwrap();
    std::fs::create_dir_all(&base_parent).unwrap();
    let reg_tmp = tempfile::tempdir_in(&base_parent).unwrap();
    let base = reg_tmp.path().canonicalize().unwrap();
    let loc = base.join("loc");
    let user_tmp = base.join("tmp");
    let inst_root = base.join("inst");
    let run_dir = base.join("run");
    for dir in [&loc, &user_tmp, &inst_root, &run_dir] {
        std::fs::create_dir(dir).unwrap();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let locator = Registry::open(&loc, &user_tmp).unwrap();
    let instance = locator.reserve(name, &inst_root).unwrap();
    instance.set_browser(browser).unwrap();
    (reg_tmp, Arc::new(instance), run_dir)
}

fn make_template(
    instance: &Instance,
    run_dir: &Path,
    check: ServerCheck,
    log: &Arc<SwapLog>,
) -> WebSwapTemplate {
    let on_swap = Arc::clone(log);
    let read_tls = Arc::clone(log);
    WebSwapTemplate {
        program: std::env::current_exe().unwrap(),
        instance: instance.id().to_owned(),
        runtime: run_dir.to_path_buf(),
        check,
        critical_paths: Vec::new(),
        release: None,
        gateway_state: Arc::new(Mutex::new(WebState::NotConfigured)),
        handler: Arc::new(NoopHandler),
        // Keep supervisor thread idle so tests verify supervisor lifecycle without spawning children.
        eligible: Arc::new(|| false),
        on_tls_renew: Arc::new(|| {}),
        on_renewal_kept: Arc::new(|_| {}),
        on_listen_swapped: Arc::new(move |listen, tls| {
            *on_swap.listen.lock().unwrap() = Some(listen);
            *on_swap.tls.lock().unwrap() = tls;
        }),
        current_tls: Arc::new(move || read_tls.tls.lock().unwrap().clone()),
    }
}

fn tier1_http_listen() -> ListenConfig {
    serde_json::from_str(
        r#"{"address":"127.0.0.1","port":17420,"scheme":"http_loopback","origin":"http://127.0.0.1:17420","hsts":"off"}"#,
    )
    .unwrap()
}

fn off_loopback_https_listen() -> ListenConfig {
    serde_json::from_str(
        r#"{"address":"192.168.1.5","port":8443,"scheme":"https","origin":"https://office.example:8443","hsts":"off"}"#,
    )
    .unwrap()
}

fn start_fake_fd_holder(socket_path: PathBuf) -> (Arc<AtomicBool>, thread::JoinHandle<()>) {
    let https = TcpListener::bind("127.0.0.1:0").unwrap();
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&stop);
    let sock = socket_path.clone();
    let handle = thread::spawn(move || {
        org_local_ingress::fd_bridge::run_fd_holder(&sock, https, http, || {
            flag.load(Ordering::Acquire)
        })
        .unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    while !socket_path.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(socket_path.exists(), "fake FD holder socket did not bind");
    (stop, handle)
}

fn verify_tls_chain_with_rustls(
    chain_pem: &str,
    key_pem: &str,
    trusted_ca_pem: &str,
    sni: &str,
) -> Result<(), String> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(chain_pem.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| format!("parse server chain: {e}"))?;
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|e| format!("parse server key: {e}"))?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server_cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::clone(&provider))
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| e.to_string())?,
    );

    let mut roots = rustls::RootCertStore::empty();
    for ca in CertificateDer::pem_slice_iter(trusted_ca_pem.as_bytes()) {
        roots
            .add(ca.map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    }
    let client_cfg = Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut conn = rustls::ServerConnection::new(server_cfg).unwrap();
        let _ = conn.complete_io(&mut stream);
    });

    let mut tcp = TcpStream::connect(addr).unwrap();
    tcp.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    tcp.set_write_timeout(Some(Duration::from_secs(3))).unwrap();
    let mut client =
        rustls::ClientConnection::new(client_cfg, ServerName::try_from(sni.to_owned()).unwrap())
            .unwrap();
    let result = client
        .complete_io(&mut tcp)
        .map(drop)
        .map_err(|e| format!("{e}"));
    let _ = server.join();
    result
}

#[test]
fn prepare_then_enable_preserves_ca_verifies_via_rustls_and_supports_idempotent_reenable() {
    let tier1 = tier1_http_listen();
    let (_tmp, instance, run_dir) = make_instance(&tier1);
    let db = Arc::new(MemoryHostStore::new(instance.id(), 1));
    let secrets = Arc::new(MemorySecrets::default());
    let log = Arc::new(SwapLog {
        listen: Mutex::new(Some(tier1.clone())),
        tls: Mutex::new(None),
    });

    let controller = Arc::new(
        LocalDomainController::new(&run_dir, None)
            .with_dns_addr("127.0.0.1:0".parse().unwrap())
            .with_skip_os_in_async(),
    );
    let tpl = make_template(
        &instance,
        &run_dir,
        ServerCheck::for_build(true, None).unwrap(),
        &log,
    );
    controller
        .start_initial(Some(tpl), Some(tier1), None, None, None, None)
        .unwrap();

    let (holder_stop, holder_thread) =
        start_fake_fd_holder(run_dir.join(org_local_ingress::FD_BRIDGE_SOCKET_NAME));

    // Step 1: prepare() mints and persists Local CA + leaf idempotently without swapping listener.
    let prepared1 = controller.prepare(&instance, &*db, &*secrets).unwrap();
    let prepared2 = controller.prepare(&instance, &*db, &*secrets).unwrap();
    assert_eq!(prepared1.ca_fingerprint, prepared2.ca_fingerprint);
    assert_eq!(prepared1.ca_cert_pem, prepared2.ca_cert_pem);
    assert!(!instance.browser().unwrap().unwrap().is_local_domain());

    // Mismatched expected_ca_fingerprint fails closed with Conflict and NEVER mints a second CA.
    let mismatch = controller
        .enable(
            &instance,
            Arc::clone(&db) as Arc<dyn WebTlsStore>,
            Arc::clone(&secrets) as Arc<dyn HostSecrets>,
            true,
            Some("0".repeat(64)),
        )
        .unwrap_err();
    assert_eq!(mismatch.code, ErrorCode::Conflict);
    let ca_count = secrets
        .list()
        .unwrap()
        .iter()
        .filter(|n| n.as_str().starts_with("local-ca."))
        .count();
    assert_eq!(ca_count, 1);

    // Step 2: enable(skip_os_install: true, expected_ca_fingerprint) preserves the exact CA.
    let view = controller
        .enable(
            &instance,
            Arc::clone(&db) as Arc<dyn WebTlsStore>,
            Arc::clone(&secrets) as Arc<dyn HostSecrets>,
            true,
            Some(prepared1.ca_fingerprint.clone()),
        )
        .unwrap();
    assert!(view.enabled);
    assert!(!view.pending);
    assert_eq!(
        view.ca_fingerprint.as_deref(),
        Some(prepared1.ca_fingerprint.as_str())
    );

    // Verify served leaf verifies against the prepared CA PEM via real rustls/webpki handshake!
    let active_tls = log
        .tls
        .lock()
        .unwrap()
        .clone()
        .expect("live swap installed WebTls");
    let (served_chain, served_key) = active_tls.fetch().unwrap();
    verify_tls_chain_with_rustls(
        &served_chain,
        served_key.expose(),
        &prepared1.ca_cert_pem,
        org_local_ingress::LOCAL_DOMAIN,
    )
    .expect("served leaf must verify under prepared CA PEM with rustls/webpki");
    verify_tls_chain_with_rustls(
        &served_chain,
        served_key.expose(),
        &prepared1.ca_cert_pem,
        "demo.apps.agentic-org.internal",
    )
    .expect("*.apps wildcard SAN must verify under prepared CA PEM");

    // Step 3 (P1 #6): Idempotent re-enable against the SAME single-peer FD holder must complete
    // promptly without hanging for the 3s bridge timeout.
    let reenable_start = Instant::now();
    let reenable_view = controller
        .enable(
            &instance,
            Arc::clone(&db) as Arc<dyn WebTlsStore>,
            Arc::clone(&secrets) as Arc<dyn HostSecrets>,
            true,
            Some(prepared1.ca_fingerprint.clone()),
        )
        .unwrap();
    assert!(reenable_view.enabled);
    assert!(
        reenable_start.elapsed() < Duration::from_secs(2),
        "idempotent re-enable should release old lease and reconnect immediately"
    );

    // Step 4: Clean disable back to Tier-1.
    let disabled = controller
        .disable(&instance, Some(&*db as &dyn WebTlsStore), true)
        .unwrap();
    assert!(!disabled.enabled);
    assert!(!disabled.pending);
    assert!(!instance.browser().unwrap().unwrap().is_local_domain());

    controller.join_by(Instant::now() + Duration::from_secs(2));
    holder_stop.store(true, Ordering::Release);
    holder_thread.join().unwrap();
}

#[test]
fn off_loopback_https_rejected_before_mutating_secrets_or_tls_store() {
    let https = off_loopback_https_listen();
    let (_tmp, instance, run_dir) = make_instance(&https);
    let db = Arc::new(MemoryHostStore::new(instance.id(), 1));
    let secrets = Arc::new(MemorySecrets::default());
    let log = Arc::new(SwapLog {
        listen: Mutex::new(Some(https)),
        tls: Mutex::new(None),
    });

    let controller = Arc::new(
        LocalDomainController::new(&run_dir, None)
            .with_dns_addr("127.0.0.1:0".parse().unwrap())
            .with_skip_os_in_async(),
    );
    let tpl = make_template(
        &instance,
        &run_dir,
        ServerCheck::for_build(true, None).unwrap(),
        &log,
    );
    controller
        .start_initial(Some(tpl), None, None, None, None, None)
        .unwrap();

    let prep_err = controller.prepare(&instance, &*db, &*secrets).unwrap_err();
    assert_eq!(prep_err.code, ErrorCode::Conflict);
    assert!(secrets.list().unwrap().is_empty());
    assert!(db.web_tls_pair().unwrap().is_none());

    let enable_err = controller
        .enable(
            &instance,
            Arc::clone(&db) as Arc<dyn WebTlsStore>,
            Arc::clone(&secrets) as Arc<dyn HostSecrets>,
            false,
            None,
        )
        .unwrap_err();
    assert_eq!(enable_err.code, ErrorCode::Conflict);
    // Neither disable nor start_disable_async may disrupt an off-loopback HTTPS instance.
    let disable_err = controller
        .disable(&instance, Some(&*db as &dyn WebTlsStore), true)
        .unwrap_err();
    assert_eq!(disable_err.code, ErrorCode::Conflict);
    let async_disable_err = controller
        .start_disable_async(
            Arc::clone(&instance),
            Some(Arc::clone(&db) as Arc<dyn WebTlsStore>),
            Some(off_loopback_https_listen()),
        )
        .unwrap_err();
    assert_eq!(async_disable_err.code, ErrorCode::Conflict);
    assert!(secrets.list().unwrap().is_empty());
    assert!(db.web_tls_pair().unwrap().is_none());

    controller.join_by(Instant::now() + Duration::from_secs(2));
}

#[test]
fn failed_supervisor_spawn_rolls_back_instance_config_and_async_swap_guards_concurrency() {
    let tier1 = tier1_http_listen();
    let (_tmp, instance, run_dir) = make_instance(&tier1);
    let db = Arc::new(MemoryHostStore::new(instance.id(), 1));
    let secrets = Arc::new(MemorySecrets::default());
    let log = Arc::new(SwapLog {
        listen: Mutex::new(Some(tier1.clone())),
        tls: Mutex::new(None),
    });

    // ServerCheck::WebRefused fails `may_spawn()` synchronously on every OS, forcing
    // `spawn_web_supervisor` to return `Err` after `instance.enable_local_domain` persisted.
    let failing_check = ServerCheck::WebRefused("test supervisor spawn failure");
    let controller = Arc::new(
        LocalDomainController::new(&run_dir, None)
            .with_dns_addr("127.0.0.1:0".parse().unwrap())
            .with_skip_os_in_async(),
    );
    let tpl = make_template(&instance, &run_dir, failing_check, &log);
    controller
        .start_initial(Some(tpl), None, None, None, None, None)
        .unwrap();

    let (holder_stop, holder_thread) =
        start_fake_fd_holder(run_dir.join(org_local_ingress::FD_BRIDGE_SOCKET_NAME));

    let err = controller
        .enable(
            &instance,
            Arc::clone(&db) as Arc<dyn WebTlsStore>,
            Arc::clone(&secrets) as Arc<dyn HostSecrets>,
            true,
            None,
        )
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    // Atomic rollback restored `instance.json` back to Tier-1 HTTP with no leftover legacy_browser.
    assert_eq!(instance.browser().unwrap(), Some(tier1.clone()));
    assert_eq!(instance.legacy_browser().unwrap(), None);
    assert_eq!(*log.listen.lock().unwrap(), Some(tier1.clone()));
    assert!(log.tls.lock().unwrap().is_none());

    // Async browser-triggered enable returns `pending: true` immediately without blocking, and a
    // second concurrent call is refused with `Conflict`.
    let started = Instant::now();
    let pending_view = controller
        .start_enable_async(
            Arc::clone(&instance),
            Arc::clone(&db) as Arc<dyn WebTlsStore>,
            Arc::clone(&secrets) as Arc<dyn HostSecrets>,
            Some(tier1.clone()),
        )
        .unwrap();
    assert!(pending_view.pending);
    assert!(started.elapsed() < Duration::from_millis(120));

    let concurrent = controller
        .start_enable_async(
            Arc::clone(&instance),
            Arc::clone(&db) as Arc<dyn WebTlsStore>,
            Arc::clone(&secrets) as Arc<dyn HostSecrets>,
            Some(tier1.clone()),
        )
        .unwrap_err();
    assert_eq!(concurrent.code, ErrorCode::Conflict);

    // Wait for background worker to finish and verify `pending` clears and `last_error` is exposed.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let st = controller.status(
            Some(&tier1),
            Some(&*db as &dyn WebTlsStore),
            None,
            Vec::new(),
        );
        if !st.pending {
            assert!(
                st.last_error.is_some(),
                "failed async swap must surface last_error on status polling"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "async swap worker did not finish"
        );
        thread::sleep(Duration::from_millis(25));
    }

    controller.join_by(Instant::now() + Duration::from_secs(2));
    holder_stop.store(true, Ordering::Release);
    holder_thread.join().unwrap();
}

#[test]
fn named_instance_allocates_slot_three_mints_named_domain_and_apps_sans() {
    let tier1 = tier1_http_listen();
    let (_tmp, instance, run_dir) = make_named_instance(Some("lab"), &tier1);
    let db = Arc::new(MemoryHostStore::new(instance.id(), 1));
    let secrets = Arc::new(MemorySecrets::default());
    let log = Arc::new(SwapLog {
        listen: Mutex::new(Some(tier1.clone())),
        tls: Mutex::new(None),
    });

    let controller = Arc::new(
        LocalDomainController::new(&run_dir, Some("lab".to_owned()))
            .with_dns_addr("127.0.0.1:0".parse().unwrap()),
    );
    let tpl = make_template(
        &instance,
        &run_dir,
        ServerCheck::for_build(true, None).unwrap(),
        &log,
    );
    controller
        .start_initial(Some(tpl), Some(tier1), None, None, None, None)
        .unwrap();

    let (holder_stop, holder_thread) =
        start_fake_fd_holder(run_dir.join(org_local_ingress::FD_BRIDGE_SOCKET_NAME));

    let prepared = controller.prepare(&instance, &*db, &*secrets).unwrap();
    assert_eq!(prepared.domain, "lab.agentic-org.internal");
    assert_eq!(prepared.slot, 3);
    assert_eq!(prepared.loopback_ip, "127.0.0.3");
    assert!(prepared.dns_port >= 15353);

    let view = controller
        .enable(
            &instance,
            Arc::clone(&db) as Arc<dyn WebTlsStore>,
            Arc::clone(&secrets) as Arc<dyn HostSecrets>,
            true,
            Some(prepared.ca_fingerprint.clone()),
        )
        .unwrap();
    assert!(view.enabled);
    assert_eq!(view.domain, "lab.agentic-org.internal");
    assert_eq!(view.origin, "https://lab.agentic-org.internal");
    assert_eq!(view.loopback_ip.as_deref(), Some("127.0.0.3"));
    assert_eq!(view.dns_port, Some(prepared.dns_port));
    assert_eq!(
        instance.local_domain_dns_port().unwrap(),
        Some(prepared.dns_port)
    );

    let active_tls = log
        .tls
        .lock()
        .unwrap()
        .clone()
        .expect("live swap installed WebTls");
    let (served_chain, served_key) = active_tls.fetch().unwrap();
    verify_tls_chain_with_rustls(
        &served_chain,
        served_key.expose(),
        &prepared.ca_cert_pem,
        "lab.agentic-org.internal",
    )
    .expect("named leaf must verify for lab.agentic-org.internal");
    verify_tls_chain_with_rustls(
        &served_chain,
        served_key.expose(),
        &prepared.ca_cert_pem,
        "demo.apps.lab.agentic-org.internal",
    )
    .expect("named leaf must pre-cover *.apps.lab.agentic-org.internal");
    assert!(
        verify_tls_chain_with_rustls(
            &served_chain,
            served_key.expose(),
            &prepared.ca_cert_pem,
            "agentic-org.internal",
        )
        .is_err(),
        "named leaf must not match default domain"
    );

    let disabled = controller
        .disable(&instance, Some(&*db as &dyn WebTlsStore), true)
        .unwrap();
    assert!(!disabled.enabled);
    assert_eq!(instance.local_domain_dns_port().unwrap(), None);

    controller.join_by(Instant::now() + Duration::from_secs(2));
    holder_stop.store(true, Ordering::Release);
    holder_thread.join().unwrap();
}
