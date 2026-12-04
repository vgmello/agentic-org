//! Unit and integration tests for `LocalDomainController` (`ADR-0047`):
//! - Unprivileged `enable()` registers `<state_dir>/routes/<slug>.json`, binds `0600`
//!   `<run>/web-ingress.sock`, and swaps `instance.json` to `LocalRouterUnix` (`default` ->
//!   `https://app.agentic-org.internal`, `lab` -> `https://lab.agentic-org.internal`).
//! - Fails closed with `Conflict` if the shared machine router is not installed (`state.json` absent).
//! - Unprivileged `disable()` removes `routes/<slug>.json`, unlinks `<run>/web-ingress.sock`, and
//!   restores Tier-1 loopback HTTP without affecting sibling HQ routes.
//! - Off-loopback HTTPS is refused with `Conflict` before any mutation.
//! - Failed supervisor spawn rolls back `instance.json` and unregisters the route cleanly.
//! - Async browser enable/disable returns `pending: true` immediately and rejects concurrent swaps.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use org_host_control::listen::{ListenConfig, ListenMode};
use org_host_control::WebState;
use org_local_ingress::registry::{load_route, save_state, MachineIngressState};
use org_proto::{ErrorCode, Request};

use super::{LocalDomainController, WebSwapTemplate};
use crate::control_listener::{Connection, Handler};
use crate::instance::registry::{Instance, Registry};
use crate::peer::Received;
use crate::server_check::ServerCheck;
use crate::web_tls::WebTls;

struct NoopHandler;
impl Handler for NoopHandler {
    fn handle(&self, _request: Request, _connection: &Arc<Connection>, _received: Received) {}
}

struct SwapLog {
    listen: Mutex<Option<ListenConfig>>,
    tls: Mutex<Option<Arc<WebTls>>>,
}

fn make_named_instance(
    name: Option<&str>,
    browser: &ListenConfig,
) -> (tempfile::TempDir, Arc<Instance>, PathBuf, PathBuf) {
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
    let state_dir = loc.join("local-ingress");
    (reg_tmp, Arc::new(instance), run_dir, state_dir)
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

fn tier1_listen(port: u16) -> ListenConfig {
    serde_json::from_str(&format!(
        r#"{{"address":"127.0.0.1","port":{port},"scheme":"http_loopback","origin":"http://127.0.0.1:{port}","hsts":"off"}}"#
    ))
    .unwrap()
}

fn off_loopback_https() -> ListenConfig {
    serde_json::from_str(
        r#"{"address":"0.0.0.0","port":8443,"scheme":"https","origin":"https://office.example:8443","hsts":"off"}"#,
    )
    .unwrap()
}

fn seed_machine_router_state(state_dir: &Path) {
    let state = MachineIngressState::internal_default("k7m2p9x4q8n3w5v2".to_owned(), 15352);
    save_state(state_dir, &state).unwrap();
}

#[test]
fn enable_requires_installed_machine_router_and_registers_unprivileged_route_and_unix_socket() {
    let uid = org_platform::posix::effective_uid();
    let tier1 = tier1_listen(47420);
    let (_tmp, instance, run_dir, state_dir) = make_named_instance(None, &tier1);
    let log = Arc::new(SwapLog {
        listen: Mutex::new(Some(tier1.clone())),
        tls: Mutex::new(None),
    });
    let tpl = make_template(
        &instance,
        &run_dir,
        ServerCheck::web_for_build(true, None).unwrap(),
        &log,
    );
    let ctrl = LocalDomainController::new(
        &run_dir,
        state_dir.clone(),
        instance.id().to_owned(),
        Some(instance.name().to_owned()),
    );
    ctrl.start_initial(Some(tpl), Some(tier1.clone()), None, None, None)
        .unwrap();

    // Without machine router `state.json`, enable fails closed with Conflict.
    let err = ctrl.enable(&instance).unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);

    // Seed machine router state -> enable registers `routes/app.json` and binds `web-ingress.sock`.
    seed_machine_router_state(&state_dir);
    let view = ctrl.enable(&instance).unwrap();
    assert!(view.enabled);
    assert_eq!(view.domain, "app.agentic-org.internal");
    assert_eq!(view.origin, "https://app.agentic-org.internal");
    assert_eq!(view.switcher_url, "https://agentic-org.internal/__hqs");
    assert!(view.route_registered);

    let active = instance.browser().unwrap().unwrap();
    assert_eq!(active.scheme(), ListenMode::LocalRouterUnix);
    assert_eq!(active.origin().as_str(), "https://app.agentic-org.internal");
    let route = load_route(&state_dir, "app", uid).unwrap().unwrap();
    assert_eq!(route.instance_name, "app");
    assert_eq!(
        route.upstream_socket,
        run_dir.join(org_local_ingress::WEB_INGRESS_SOCKET_NAME)
    );
    assert!(route.upstream_socket.exists());

    // Disable unregisters `routes/app.json`, removes `web-ingress.sock`, and restores Tier-1.
    let disabled = ctrl.disable(&instance).unwrap();
    assert!(!disabled.enabled);
    assert!(!disabled.route_registered);
    assert!(load_route(&state_dir, "app", uid).unwrap().is_none());
    assert!(!route.upstream_socket.exists());
    assert_eq!(instance.browser().unwrap().unwrap(), tier1);

    ctrl.join_by(Instant::now() + Duration::from_secs(5));
}

#[test]
fn named_hq_registers_under_its_own_subdomain_and_off_loopback_https_is_refused() {
    let uid = org_platform::posix::effective_uid();
    let tier1 = tier1_listen(47421);
    let (_tmp, lab, run_dir, state_dir) = make_named_instance(Some("lab"), &tier1);
    seed_machine_router_state(&state_dir);
    let log = Arc::new(SwapLog {
        listen: Mutex::new(Some(tier1.clone())),
        tls: Mutex::new(None),
    });
    let tpl = make_template(
        &lab,
        &run_dir,
        ServerCheck::web_for_build(true, None).unwrap(),
        &log,
    );
    let ctrl = LocalDomainController::new(
        &run_dir,
        state_dir.clone(),
        lab.id().to_owned(),
        Some(lab.name().to_owned()),
    );
    ctrl.start_initial(Some(tpl), Some(tier1), None, None, None)
        .unwrap();

    let view = ctrl.enable(&lab).unwrap();
    assert!(view.enabled);
    assert_eq!(view.domain, "lab.agentic-org.internal");
    assert_eq!(view.origin, "https://lab.agentic-org.internal");
    assert!(load_route(&state_dir, "lab", uid).unwrap().is_some());
    ctrl.join_by(Instant::now() + Duration::from_secs(5));

    // Off-loopback HTTPS is refused before any route or config mutation.
    let https = off_loopback_https();
    let (_tmp2, remote, run_dir2, state_dir2) = make_named_instance(None, &https);
    seed_machine_router_state(&state_dir2);
    let ctrl2 = LocalDomainController::new(
        &run_dir2,
        state_dir2.clone(),
        remote.id().to_owned(),
        Some(remote.name().to_owned()),
    );
    let err = ctrl2.enable(&remote).unwrap_err();
    assert_eq!(err.code, ErrorCode::Conflict);
    assert!(load_route(&state_dir2, "app", uid).unwrap().is_none());
}

#[test]
fn failed_supervisor_spawn_rolls_back_instance_config_and_route_file() {
    let uid = org_platform::posix::effective_uid();
    let tier1 = tier1_listen(47422);
    let (_tmp, instance, run_dir, state_dir) = make_named_instance(None, &tier1);
    seed_machine_router_state(&state_dir);
    let log = Arc::new(SwapLog {
        listen: Mutex::new(Some(tier1.clone())),
        tls: Mutex::new(None),
    });
    // ServerCheck::WebRefused forces Supervisor::start to fail on enable.
    let tpl = make_template(
        &instance,
        &run_dir,
        ServerCheck::WebRefused("test fail"),
        &log,
    );
    let ctrl = LocalDomainController::new(
        &run_dir,
        state_dir.clone(),
        instance.id().to_owned(),
        Some(instance.name().to_owned()),
    );
    ctrl.start_initial(Some(tpl), Some(tier1.clone()), None, None, None)
        .unwrap();

    let err = ctrl.enable(&instance).unwrap_err();
    assert_eq!(err.code, ErrorCode::Unavailable);
    assert_eq!(instance.browser().unwrap().unwrap(), tier1);
    assert!(load_route(&state_dir, "app", uid).unwrap().is_none());
    ctrl.join_by(Instant::now() + Duration::from_secs(5));
}

#[test]
fn browser_async_enable_returns_pending_immediately_and_rejects_concurrent_swap() {
    let tier1 = tier1_listen(47423);
    let (_tmp, instance, run_dir, state_dir) = make_named_instance(None, &tier1);
    seed_machine_router_state(&state_dir);
    let log = Arc::new(SwapLog {
        listen: Mutex::new(Some(tier1.clone())),
        tls: Mutex::new(None),
    });
    let tpl = make_template(
        &instance,
        &run_dir,
        ServerCheck::web_for_build(true, None).unwrap(),
        &log,
    );
    let ctrl = Arc::new(LocalDomainController::new(
        &run_dir,
        state_dir,
        instance.id().to_owned(),
        Some(instance.name().to_owned()),
    ));
    ctrl.start_initial(Some(tpl), Some(tier1.clone()), None, None, None)
        .unwrap();

    let pending_view = ctrl
        .start_enable_async(Arc::clone(&instance), Some(tier1.clone()))
        .unwrap();
    assert!(pending_view.pending);

    let conflict = ctrl
        .start_enable_async(Arc::clone(&instance), Some(tier1))
        .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::Conflict);

    // Wait for async worker to finish.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let active = instance.browser().unwrap();
        let st = ctrl.status(active.as_ref(), None, Vec::new());
        if !st.pending && st.enabled {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let active = instance.browser().unwrap();
    assert!(active.as_ref().is_some_and(ListenConfig::is_local_domain));
    ctrl.join_by(Instant::now() + Duration::from_secs(5));
}

#[test]
fn reserved_hq_names_fail_closed_and_never_hijack_default_app_route() {
    let uid = org_platform::posix::effective_uid();
    let tier1 = tier1_listen(47424);
    for reserved in ["app", "apps"] {
        let (_tmp, inst, run_dir, state_dir) = make_named_instance(Some(reserved), &tier1);
        seed_machine_router_state(&state_dir);
        let log = Arc::new(SwapLog {
            listen: Mutex::new(Some(tier1.clone())),
            tls: Mutex::new(None),
        });
        let tpl = make_template(
            &inst,
            &run_dir,
            ServerCheck::web_for_build(true, None).unwrap(),
            &log,
        );
        let ctrl = Arc::new(LocalDomainController::new(
            &run_dir,
            state_dir.clone(),
            inst.id().to_owned(),
            Some(inst.name().to_owned()),
        ));
        ctrl.start_initial(Some(tpl), Some(tier1.clone()), None, None, None)
            .unwrap();

        let err = ctrl.enable(&inst).unwrap_err();
        assert_eq!(err.code, ErrorCode::Conflict, "reserved name {reserved}");
        let async_err = ctrl
            .start_enable_async(Arc::clone(&inst), Some(tier1.clone()))
            .unwrap_err();
        assert_eq!(
            async_err.code,
            ErrorCode::Conflict,
            "async reserved name {reserved}"
        );
        assert!(
            load_route(&state_dir, "app", uid).unwrap().is_none(),
            "reserved name {reserved} must never create routes/app.json"
        );
        ctrl.join_by(Instant::now() + Duration::from_secs(5));
    }
}
