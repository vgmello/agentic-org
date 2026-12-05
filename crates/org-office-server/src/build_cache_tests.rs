use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use org_office::{Office, TestOffice};
use org_office_sessions::{RuntimeRegistry, SessionManager, SessionManagerConfig};
use org_platform::fs::FilesystemUsage;
use org_proto::inbox::{InboxKind, InboxState};

use super::{
    parse_build_cache_max_bytes, parse_disk_alert_threshold_percent, spawn_build_cache_loop,
    BuildCacheGuard, DiskCheckOutcome, DEFAULT_BUILD_CACHE_MAX_BYTES,
    DEFAULT_DISK_ALERT_THRESHOLD_PERCENT,
};
use crate::chat_calls::ChatService;
use crate::inbox::{Query, Source};
use crate::live::LiveEvents;
use crate::mailbox_store::MailboxInboxSource;
use crate::office_ports::build_messaging_ports;
use crate::org_feed::FeedWake;
use crate::watcher::ChannelWatcher;

struct BuildCacheFixture {
    _tmp: tempfile::TempDir,
    office: Arc<Office>,
    sessions: Arc<SessionManager>,
    chat_svc: Arc<ChatService>,
    owner_id: String,
}

impl BuildCacheFixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let office = Arc::new(Office::for_test(TestOffice::sqlite(
            org_office_sqlite::sqlite_backend(),
        )));
        let _ = office.ensure_chief_of_staff();
        let owner_id = office.owner_member_id().to_owned();
        let cfg = SessionManagerConfig::with_runtimes(
            tmp.path().join("office.sock"),
            RuntimeRegistry::empty(),
        );
        let sessions = Arc::new(SessionManager::new(Arc::clone(&office), cfg));
        let wake = Arc::new(FeedWake::new());
        let live = Arc::new(LiveEvents::for_owner(Box::new(|| {}), owner_id.clone()));
        let watcher = Arc::new(ChannelWatcher::production(
            Arc::clone(&office),
            Some(Arc::clone(&sessions)),
            RuntimeRegistry::empty(),
        ));
        let messaging =
            build_messaging_ports(&office, &live, &wake, &sessions, &watcher, Arc::new(|| {}));
        Self {
            _tmp: tmp,
            office,
            sessions,
            chat_svc: messaging.chat_svc,
            owner_id,
        }
    }

    fn agent_cargo_target(&self, employee_id: &str) -> std::path::PathBuf {
        let dir = self
            .office
            .durable_root()
            .join("local")
            .join("offices")
            .join(&self.office.info().office_id)
            .join("agents")
            .join(employee_id)
            .join("cache")
            .join("cargo-target");
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}

fn write_blob(path: &Path, size: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, vec![0x5a_u8; size]).unwrap();
}

#[test]
fn task333_86_env_parsers_validate_bounds_and_defaults() {
    assert_eq!(
        parse_build_cache_max_bytes(None),
        DEFAULT_BUILD_CACHE_MAX_BYTES
    );
    assert_eq!(
        parse_build_cache_max_bytes(Some("0")),
        DEFAULT_BUILD_CACHE_MAX_BYTES
    );
    assert_eq!(
        parse_build_cache_max_bytes(Some("nope")),
        DEFAULT_BUILD_CACHE_MAX_BYTES
    );
    assert_eq!(parse_build_cache_max_bytes(Some(" 4096 ")), 4096);

    assert_eq!(
        parse_disk_alert_threshold_percent(None),
        DEFAULT_DISK_ALERT_THRESHOLD_PERCENT
    );
    assert_eq!(
        parse_disk_alert_threshold_percent(Some("0")),
        DEFAULT_DISK_ALERT_THRESHOLD_PERCENT
    );
    assert_eq!(
        parse_disk_alert_threshold_percent(Some("100")),
        DEFAULT_DISK_ALERT_THRESHOLD_PERCENT
    );
    assert_eq!(parse_disk_alert_threshold_percent(Some("80")), 80);
}

#[test]
fn task333_86_lru_evicts_oldest_idle_caches_prunes_incremental_and_preserves_active_sessions() {
    let fx = BuildCacheFixture::new();

    // 1. Active agent (oldest mtime, but holds an active binding): MUST stay untouched.
    let active_target = fx.agent_cargo_target("emp-active");
    write_blob(&active_target.join("debug/incremental/hot.bin"), 20 * 1024);
    write_blob(&active_target.join("debug/deps/libactive.rlib"), 40 * 1024);
    let _binding = fx
        .sessions
        .bindings()
        .issue("emp-active", "run-1", "sess-1", 1001, None)
        .unwrap();

    // Ensure distinct filesystem mtime ordering (older vs newer idle agents).
    std::thread::sleep(Duration::from_millis(25));

    // 2. Older idle agent: incremental pruned + LRU evicted to meet cap.
    let old_target = fx.agent_cargo_target("emp-old");
    write_blob(&old_target.join("debug/incremental/stale.bin"), 30 * 1024);
    write_blob(&old_target.join("debug/deps/libold.rlib"), 50 * 1024);

    std::thread::sleep(Duration::from_millis(25));

    // 3. Newer idle agent: stays warm once `emp-old` eviction brings total under cap.
    let new_target = fx.agent_cargo_target("emp-new");
    write_blob(&new_target.join("debug/deps/libnew.rlib"), 40 * 1024);

    // Cap = 110 KiB:
    // Before: active (60 KiB) + old (80 KiB) + new (40 KiB) = 180 KiB.
    // Phase 1 prunes old/incremental (30 KiB) -> 150 KiB (still > 110 KiB).
    // Phase 2 skips active (60 KiB), evicts old (50 KiB) -> 100 KiB <= 110 KiB; keeps new (40 KiB).
    let guard = BuildCacheGuard::with_limits(
        Arc::clone(&fx.office),
        Arc::clone(&fx.sessions),
        Arc::clone(&fx.chat_svc),
        110 * 1024,
        85,
        Duration::from_secs(3600),
    );
    let report = guard.enforce_cache_cap(None);
    assert_eq!(report.scanned_agents, 3);
    assert_eq!(report.total_bytes_before, 180 * 1024);
    assert_eq!(report.evicted_incremental, 1);
    assert_eq!(report.evicted_agents, 1);
    assert_eq!(report.skipped_active, 1);
    assert_eq!(report.freed_bytes, 80 * 1024);
    assert_eq!(report.total_bytes_after, 100 * 1024);
    assert!(report.total_bytes_after <= 110 * 1024);

    assert!(active_target.join("debug/incremental/hot.bin").exists());
    assert!(active_target.join("debug/deps/libactive.rlib").exists());
    assert!(
        old_target.is_dir(),
        "cargo-target directory itself must remain so 0700 mount survives"
    );
    assert!(!old_target.join("debug").exists());
    assert!(new_target.join("debug/deps/libnew.rlib").exists());
}

#[test]
fn task333_86_symlink_escape_attempts_are_never_followed() {
    let fx = BuildCacheFixture::new();
    let decoy = tempfile::tempdir().unwrap();
    let decoy_inc = decoy.path().join("incremental");
    fs::create_dir_all(&decoy_inc).unwrap();
    let sentinel = decoy_inc.join("keep.txt");
    fs::write(&sentinel, "precious").unwrap();

    // Case 1: symlinked `cargo-target` directory pointing outside the office.
    let sym_cache_parent = fx
        .office
        .durable_root()
        .join("local")
        .join("offices")
        .join(&fx.office.info().office_id)
        .join("agents")
        .join("emp-sym")
        .join("cache");
    fs::create_dir_all(&sym_cache_parent).unwrap();
    org_platform::fs::create_symlink(decoy.path(), &sym_cache_parent.join("cargo-target")).unwrap();

    // Case 2: real `cargo-target` containing BOTH an intermediate symlink `fake-profile` -> `decoy`
    // (which contains `incremental/`) AND a symlink subdir inside `debug/`, plus a leftover stale
    // `.cargo-target-evict-stale` staging dir from an interrupted previous run.
    let inner_target = fx.agent_cargo_target("emp-inner");
    let stale_stage = inner_target
        .parent()
        .unwrap()
        .join(".cargo-target-evict-stale");
    write_blob(&stale_stage.join("leftover.rlib"), 2048);
    write_blob(&inner_target.join("debug/deps/a.rlib"), 4096);
    org_platform::fs::create_symlink(decoy.path(), &inner_target.join("fake-profile")).unwrap();
    org_platform::fs::create_symlink(decoy.path(), &inner_target.join("debug/escape")).unwrap();

    let guard = BuildCacheGuard::with_limits(
        Arc::clone(&fx.office),
        Arc::clone(&fx.sessions),
        Arc::clone(&fx.chat_svc),
        1,
        85,
        Duration::from_secs(3600),
    );
    let report = guard.enforce_cache_cap(None);
    assert_eq!(report.scanned_agents, 1);
    assert_eq!(report.evicted_agents, 1);
    assert!(!stale_stage.exists(), "stale staging dir must be cleaned");
    assert_eq!(
        fs::read_to_string(&sentinel).unwrap(),
        "precious",
        "external symlink target must never be modified or deleted"
    );
}

#[test]
fn task333_86_disk_above_85_alerts_lead_in_inbox_with_cooldown_hysteresis_and_critical_escalation()
{
    let fx = BuildCacheFixture::new();
    let guard = BuildCacheGuard::with_limits(
        Arc::clone(&fx.office),
        Arc::clone(&fx.sessions),
        Arc::clone(&fx.chat_svc),
        10 * 1024 * 1024 * 1024,
        85,
        Duration::from_secs(3600),
    );
    let t0 = Instant::now();

    // Exactly 85.0% -> healthy (threshold is strictly > 85%).
    let at_85 = FilesystemUsage {
        total_bytes: 1_000_000,
        available_bytes: 150_000,
    };
    assert_eq!(
        guard.check_disk_and_alert_at(at_85, 512, t0),
        DiskCheckOutcome::Healthy { used_percent: 85 }
    );

    // 85.1% -> used_percent == 86 -> alerts lead immediately and surfaces in Inbox as Problem.
    let over_85 = FilesystemUsage {
        total_bytes: 1_000_000,
        available_bytes: 149_000,
    };
    assert_eq!(
        guard.check_disk_and_alert_at(over_85, 2 * 1024 * 1024, t0 + Duration::from_secs(10)),
        DiskCheckOutcome::AlertSent {
            used_percent: 86,
            critical: false
        }
    );

    let inbox_source = MailboxInboxSource::new(Arc::clone(&fx.office));
    let read = inbox_source
        .read(&Query {
            state: InboxState::Open,
            kinds: Some(&[InboxKind::Problem]),
            project: None,
            team: None,
            after: None,
            has: Default::default(),
            limit: 50,
        })
        .expect("read owner inbox");
    assert_eq!(read.counts.problems, 1);
    assert_eq!(read.items.len(), 1);
    assert_eq!(read.items[0].kind, InboxKind::Problem);
    assert!(read.items[0].summary.contains("86%"));

    // Repeat at 88% within cooldown -> suppressed.
    let at_88 = FilesystemUsage {
        total_bytes: 1_000_000,
        available_bytes: 120_000,
    };
    assert_eq!(
        guard.check_disk_and_alert_at(at_88, 0, t0 + Duration::from_secs(60)),
        DiskCheckOutcome::AlertSuppressed { used_percent: 88 }
    );

    // Escalation to 95% within cooldown -> sends critical alert once.
    let at_95 = FilesystemUsage {
        total_bytes: 1_000_000,
        available_bytes: 50_000,
    };
    assert_eq!(
        guard.check_disk_and_alert_at(at_95, 0, t0 + Duration::from_secs(120)),
        DiskCheckOutcome::AlertSent {
            used_percent: 95,
            critical: true
        }
    );
    assert_eq!(
        guard.check_disk_and_alert_at(at_95, 0, t0 + Duration::from_secs(180)),
        DiskCheckOutcome::AlertSuppressed { used_percent: 95 }
    );

    // Drop to 80% (clears hysteresis) -> next spike above 85% sends fresh alert.
    let at_80 = FilesystemUsage {
        total_bytes: 1_000_000,
        available_bytes: 200_000,
    };
    assert_eq!(
        guard.check_disk_and_alert_at(at_80, 0, t0 + Duration::from_secs(240)),
        DiskCheckOutcome::Healthy { used_percent: 80 }
    );
    assert_eq!(
        guard.check_disk_and_alert_at(over_85, 0, t0 + Duration::from_secs(300)),
        DiskCheckOutcome::AlertSent {
            used_percent: 86,
            critical: false
        }
    );
    // Owner received 3 alert messages (initial 86%, critical 95%, post-recovery 86%).
    let after_read = inbox_source
        .read(&Query {
            state: InboxState::Open,
            kinds: Some(&[InboxKind::Problem]),
            project: None,
            team: None,
            after: None,
            has: Default::default(),
            limit: 50,
        })
        .expect("read owner inbox");
    assert_eq!(after_read.counts.problems, 3);
    assert!(!fx.owner_id.is_empty());
}

#[test]
fn task333_86_background_loop_stops_promptly_on_notify() {
    let fx = BuildCacheFixture::new();
    let guard = Arc::new(BuildCacheGuard::with_limits(
        Arc::clone(&fx.office),
        Arc::clone(&fx.sessions),
        Arc::clone(&fx.chat_svc),
        1024 * 1024,
        99,
        Duration::from_secs(3600),
    ));
    let stop = Arc::new(AtomicBool::new(false));
    let handle = spawn_build_cache_loop(
        Arc::clone(&guard),
        Arc::clone(&stop),
        Duration::from_secs(3600),
    )
    .expect("spawn build cache loop");

    std::thread::sleep(Duration::from_millis(50));
    stop.store(true, Ordering::SeqCst);
    guard.notify_stop();
    handle.join().expect("build cache loop joins promptly");
}

#[test]
fn task333_86_client_cannot_spoof_disk_alert_kind() {
    let fx = BuildCacheFixture::new();
    let err = fx
        .office
        .chat_send(
            &fx.owner_id,
            org_proto::chat::ChatSendParams {
                id: fx.office.mint_id().to_string(),
                to: fx.owner_id.clone(),
                kind: org_proto::msg::KIND_DISK_ALERT.to_owned(),
                priority: Some(org_proto::msg::MessagePriority::Urgent),
                subject: Some("Spoofed disk alert".into()),
                body: "fake".into(),
                meta: Default::default(),
                reply_to: None,
                also_in_channel: false,
                reason: None,
                attachment_ids: Vec::new(),
            },
        )
        .expect("office call")
        .expect_err("client send of disk_alert must be refused");
    assert_eq!(err.code, org_proto::ErrorCode::InvalidRequest);
}

#[test]
fn task333_86_satellite_disk_alert_relays_to_hq_owner_inbox_as_problem_without_wedging_outbox() {
    use crate::federation::{HqFederationServer, SatelliteSyncSession};
    use crate::tests::a2a_messaging::enroll_satellite;

    let hq = Arc::new(Office::for_test_with_real_ca(TestOffice::sqlite(
        org_office_sqlite::sqlite_backend(),
    )));
    let owner = hq.owner_member_id().to_owned();
    let server = HqFederationServer::start(
        Arc::clone(&hq),
        "127.0.0.1:0".parse().unwrap(),
        &["127.0.0.1".into()],
        None,
    )
    .expect("start HQ federation server");
    let addr = server.local_addr().to_string();
    let (_sat_tmp, sat) = enroll_satellite(&hq, &owner, &addr, "worker-eu", 86);

    let mut sync_session =
        SatelliteSyncSession::connect(Arc::clone(&sat)).expect("satellite connects to HQ");

    let sat_sock = tempfile::tempdir().unwrap();
    let sat_sessions = Arc::new(SessionManager::new(
        Arc::clone(&sat),
        SessionManagerConfig::with_runtimes(
            sat_sock.path().join("sat.sock"),
            RuntimeRegistry::empty(),
        ),
    ));
    let sat_wake = Arc::new(FeedWake::new());
    let sat_live = Arc::new(LiveEvents::for_owner(Box::new(|| {}), owner.clone()));
    let sat_watcher = Arc::new(ChannelWatcher::production(
        Arc::clone(&sat),
        Some(Arc::clone(&sat_sessions)),
        RuntimeRegistry::empty(),
    ));
    let sat_messaging = build_messaging_ports(
        &sat,
        &sat_live,
        &sat_wake,
        &sat_sessions,
        &sat_watcher,
        Arc::new(|| {}),
    );
    let sat_guard = BuildCacheGuard::with_limits(
        Arc::clone(&sat),
        Arc::clone(&sat_sessions),
        Arc::clone(&sat_messaging.chat_svc),
        10 * 1024 * 1024 * 1024,
        85,
        Duration::from_secs(3600),
    );

    let over_85 = FilesystemUsage {
        total_bytes: 1_000_000,
        available_bytes: 140_000,
    };
    assert_eq!(
        sat_guard.check_disk_and_alert_at(over_85, 512 * 1024, Instant::now()),
        DiskCheckOutcome::AlertSent {
            used_percent: 86,
            critical: false,
        }
    );

    // Flush the satellite message outbox over real mTLS to HQ: must deliver cleanly (not wedge!).
    let shipped = sync_session
        .flush_message_outbox()
        .expect("satellite disk alert flushes to HQ without rejecting or wedging outbox");
    assert!(shipped >= 1, "expected at least one relayed alert message");

    let hq_inbox = MailboxInboxSource::new(Arc::clone(&hq));
    let read = hq_inbox
        .read(&Query {
            state: InboxState::Open,
            kinds: Some(&[InboxKind::Problem]),
            project: None,
            team: None,
            after: None,
            has: Default::default(),
            limit: 50,
        })
        .expect("read HQ owner inbox");
    assert_eq!(read.counts.problems, 1);
    assert_eq!(read.items.len(), 1);
    assert_eq!(read.items[0].kind, InboxKind::Problem);
    assert_eq!(
        read.items[0].member.as_deref(),
        Some(org_proto::msg::OFFICE_SENDER)
    );
    assert!(read.items[0].summary.contains(&sat.info().office_id));
    assert!(read.items[0].summary.contains("86%"));
    assert!(
        read.items[0]
            .actions
            .iter()
            .all(|a| matches!(a, org_proto::inbox::Action::Open { .. })),
        "office disk alert must be non-replyable"
    );

    drop(sync_session);
    server.stop();
}
