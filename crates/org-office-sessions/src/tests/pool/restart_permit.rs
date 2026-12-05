//! A host restart during an agent turn never leaks the turn permit (`TASK-333.21`): the next
//! office start releases a permit the previous incarnation held once startup recovery proves
//! its holder's processes exited, and keeps it counting otherwise (`doc-88` §6).

use super::queued_turns::{gated_script, single_slot_pair};
use super::start_races::start_params;
use super::*;
use crate::recovery::ProcessExitOracle;
use crate::tests::FixedOracle;
use org_office::testkit_support::office_harness;

#[test]
fn a_host_restart_mid_turn_releases_the_turn_permit_on_the_next_start() {
    let after = restart_mid_turn(&FixedOracle(Ok(true)));
    assert!(
        wait_until(Duration::from_secs(8), || {
            after
                .recorded
                .turns
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.contains("after restart"))
        }),
        "the restarted office must free the dead holder's permit"
    );
    after.mgr.stop_all("test-end");
}

#[test]
fn a_host_restart_keeps_the_permit_while_the_prior_turn_may_still_run() {
    let after = restart_mid_turn(&FixedOracle(Ok(false)));
    let err = after.start.unwrap_err();
    assert!(err.message.contains("POOL_EXHAUSTED"), "{err:?}");
    after.mgr.stop_all("test-end");
}

struct AfterRestart {
    _tmp: tempfile::TempDir,
    mgr: Arc<SessionManager>,
    recorded: Arc<PoolRecorded>,
    start: Result<org_proto::sessions::SessionView, org_proto::ApiError>,
}

/// Kills the host while the holder's turn has the connection's only permit, restarts the
/// office on the same data with `oracle`, and starts the waiter on the same connection.
fn restart_mid_turn(oracle: &dyn ProcessExitOracle) -> AfterRestart {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let engine = || TestOffice::sqlite(org_office_sqlite::sqlite_backend()).engine;
    let (office, roots, custody, key) = Office::for_test_in(&root, TestOffice { engine: engine() });
    let office = Arc::new(office);
    let owner = office.owner_member_id().to_owned();
    let folder = office.folder().to_path_buf();
    let instance = custody.identity.instance_id.as_str().to_owned();
    let script = gated_script(&root.join("never-opened-gate"));
    let (mgr, recorded) = manager_for(&office, &root, &script);
    let (holder, waiter) = single_slot_pair(&office, &owner);

    // The holder's turn takes the connection's only permit and is still running at shutdown.
    mgr.start_session(&owner, &start_params(&holder, "HOLD_UNTIL_GATE"))
        .unwrap();
    assert!(wait_until(Duration::from_secs(8), || {
        !recorded.turns.lock().unwrap().is_empty()
            && mgr
                .registry
                .lock()
                .unwrap()
                .live
                .get(&holder)
                .is_some_and(|h| {
                    h.active_permit.lock().unwrap().is_some()
                        && h.state.lock().unwrap().state == SessionState::Running
                })
    }));
    // The host dies mid-turn: nothing in this process releases the permit, and the turn's
    // durable record still needs recovery, as when the process is killed.
    {
        let reg = mgr.registry.lock().unwrap();
        let handle = &reg.live[&holder];
        assert!(handle.active_permit.lock().unwrap().take().is_some());
        handle.state.lock().unwrap().recovery_required = true;
    }
    mgr.shutdown("host restart");
    drop(mgr);
    Arc::try_unwrap(office).ok().unwrap().close().unwrap();

    let office = Arc::new(
        Office::open_with(
            folder,
            Some(key),
            &instance,
            roots,
            custody,
            office_harness::options(engine()),
        )
        .unwrap(),
    );
    let (mgr, recorded) = manager_for(&office, &root, &script);
    mgr.recover_on_startup_with(oracle).unwrap();
    let start = mgr.start_session(&owner, &start_params(&waiter, "after restart"));
    AfterRestart {
        _tmp: tmp,
        mgr,
        recorded,
        start,
    }
}

struct CrashWindowRestart {
    _tmp: tempfile::TempDir,
    office: Arc<Office>,
    mgr: Arc<SessionManager>,
    recorded: Arc<PoolRecorded>,
    holder: String,
    report: crate::recovery::RecoveryReport,
    start: Result<org_proto::sessions::SessionView, org_proto::ApiError>,
}

/// Acquires the single-slot connection's only permit for `holder`, populates `holder`'s on-disk
/// session files via `write_crash_state`, reopens the office on the same SQLite store (putting the
/// prior-generation permit in `release_pending`), runs startup recovery with `oracle`, and tries
/// to start `waiter` on the same single-slot connection.
fn restart_from_crash_window(
    write_crash_state: impl FnOnce(&crate::recovery::SessionStore, &str),
    oracle: &dyn ProcessExitOracle,
) -> CrashWindowRestart {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let engine = || TestOffice::sqlite(org_office_sqlite::sqlite_backend()).engine;
    let (office, roots, custody, key) = Office::for_test_in(&root, TestOffice { engine: engine() });
    let office = Arc::new(office);
    let owner = office.owner_member_id().to_owned();
    let folder = office.folder().to_path_buf();
    let instance = custody.identity.instance_id.as_str().to_owned();
    let script = gated_script(&root.join("never-opened-gate"));
    let (holder, waiter) = single_slot_pair(&office, &owner);
    let conn_id = office
        .load_provider_connections()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "conn-single")
        .expect("single-slot connection")
        .id;
    let outcome = office
        .acquire_turn_permit(
            conn_id.as_str(),
            &holder,
            None,
            "claude-sonnet-4",
            org_proto::providers::PermitAuthority::OfficeLocal,
            false,
        )
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            outcome,
            org_office::providers::PermitAcquireOutcome::Granted(_)
        ),
        "prior incarnation must hold the single permit: {outcome:?}"
    );
    let store = crate::recovery::SessionStore::new(office.durable_root(), &office.info().office_id);
    write_crash_state(&store, &holder);
    Arc::try_unwrap(office).ok().unwrap().close().unwrap();

    let office = Arc::new(
        Office::open_with(
            folder,
            Some(key),
            &instance,
            roots,
            custody,
            office_harness::options(engine()),
        )
        .unwrap(),
    );
    let (mgr, recorded) = manager_for(&office, &root, &script);
    let report = mgr.recover_on_startup_with(oracle).unwrap();
    let start = mgr.start_session(&owner, &start_params(&waiter, "after restart"));
    CrashWindowRestart {
        _tmp: tmp,
        office,
        mgr,
        recorded,
        holder,
        report,
        start,
    }
}

fn idle_turn_record(employee_id: &str, mark: &str) -> crate::recovery::ActiveTurnRecord {
    crate::recovery::ActiveTurnRecord {
        version: 1,
        employee_id: employee_id.to_owned(),
        run_id: "run-prev".into(),
        session_id: "sess-prev".into(),
        runtime_session_id: Some("rs-prev".into()),
        mark: mark.to_owned(),
        pid: Some(42424),
        pgid: Some(42424),
        started_identity: Some("100:1".into()),
        boot_identity: Some("boot-1".into()),
        objective: "completed turn 1".into(),
        attachment_ids: Vec::new(),
        accepted_commands: Vec::new(),
        resume_attempts: 0,
        consecutive_stalls: 0,
        stall_locked: false,
        recovery_required: false,
        recovery_reason: None,
        wakes: Vec::new(),
        active: false,
        updated_at: "2026-12-05T00:00:00Z".into(),
    }
}

fn pending_record(employee_id: &str, mark: &str) -> crate::recovery::PendingStartRecord {
    crate::recovery::PendingStartRecord {
        version: 1,
        employee_id: employee_id.to_owned(),
        run_id: "run-pending".into(),
        session_id: "sess-pending".into(),
        mark: mark.to_owned(),
        started_at: "2026-12-05T00:00:00Z".into(),
    }
}

#[test]
fn pending_start_crash_window_releases_permit_or_records_reason() {
    // Window 1a: pending start with no turn record, proven exited -> releases prior-gen permit.
    let gone = restart_from_crash_window(
        |store, emp| {
            store
                .write_pending_start(&pending_record(emp, "mark-pending"))
                .unwrap();
        },
        &FixedOracle(Ok(true)),
    );
    assert!(gone.report.actions.is_empty(), "{:?}", gone.report);
    assert!(
        gone.office
            .previous_incarnation_turn_permits()
            .unwrap()
            .is_empty(),
        "proven-exited pending start must release prior-generation permit"
    );
    assert!(gone.store_pending_is_none());
    assert!(
        wait_until(Duration::from_secs(8), || {
            gone.recorded
                .turns
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.contains("after restart"))
        }),
        "waiter must run once pending-start permit is released"
    );
    gone.mgr.stop_all("test-end");

    // Window 1b: pending start with no turn record, unproven -> keeps permit with recorded reason.
    let alive = restart_from_crash_window(
        |store, emp| {
            store
                .write_pending_start(&pending_record(emp, "mark-pending"))
                .unwrap();
        },
        &FixedOracle(Ok(false)),
    );
    assert!(alive.start.unwrap_err().message.contains("POOL_EXHAUSTED"));
    assert_eq!(
        alive
            .office
            .previous_incarnation_turn_permits()
            .unwrap()
            .len(),
        1
    );
    let rec = alive
        .mgr
        .store()
        .read_active_turn(&alive.holder)
        .unwrap()
        .expect("unproven pending start must record recovery reason");
    assert!(rec.recovery_required);
    assert!(rec.recovery_reason.is_some(), "{rec:?}");
    alive.mgr.stop_all("test-end");

    // Window 1c: pending start proven exited alongside an unproven inactive prior turn must NOT
    // release the permit early; it must probe the prior turn and record recovery_reason.
    struct PendingGoneActiveAlive;
    impl ProcessExitOracle for PendingGoneActiveAlive {
        fn prove_exited(
            &self,
            mark: &str,
            _pid: Option<u32>,
            _started: Option<&str>,
            _boot: Option<&str>,
        ) -> std::io::Result<bool> {
            Ok(mark == "mark-pending")
        }
    }
    let mixed = restart_from_crash_window(
        |store, emp| {
            store
                .write_pending_start(&pending_record(emp, "mark-pending"))
                .unwrap();
            store
                .write_active_turn(&idle_turn_record(emp, "mark-prior-active"))
                .unwrap();
        },
        &PendingGoneActiveAlive,
    );
    assert!(
        mixed.start.unwrap_err().message.contains("POOL_EXHAUSTED"),
        "unproven prior active turn must keep the permit release_pending"
    );
    let rec = mixed
        .mgr
        .store()
        .read_active_turn(&mixed.holder)
        .unwrap()
        .unwrap();
    assert!(rec.recovery_required);
    assert!(rec.recovery_reason.is_some(), "{rec:?}");
    mixed.mgr.stop_all("test-end");
}

#[test]
fn inactive_record_crash_window_probes_and_releases_permit_or_records_reason() {
    // Window 2a: inactive record (`active = false`) proven exited -> Clean + releases permit.
    let gone = restart_from_crash_window(
        |store, emp| {
            store
                .write_active_turn(&idle_turn_record(emp, "mark-idle"))
                .unwrap();
        },
        &FixedOracle(Ok(true)),
    );
    assert!(
        gone.report.actions.is_empty(),
        "proven-exited idle record must stay Clean without spurious Resume: {:?}",
        gone.report
    );
    assert!(
        gone.office
            .previous_incarnation_turn_permits()
            .unwrap()
            .is_empty(),
        "proven-exited inactive record must release prior-generation permit"
    );
    assert!(
        wait_until(Duration::from_secs(8), || {
            gone.recorded
                .turns
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.contains("after restart"))
        }),
        "waiter must run once inactive-record permit is released"
    );
    gone.mgr.stop_all("test-end");

    // Window 2b: inactive record unproven -> keeps permit release_pending WITH recorded reason.
    let alive = restart_from_crash_window(
        |store, emp| {
            store
                .write_active_turn(&idle_turn_record(emp, "mark-idle"))
                .unwrap();
        },
        &FixedOracle(Ok(false)),
    );
    assert!(alive.start.unwrap_err().message.contains("POOL_EXHAUSTED"));
    assert_eq!(
        alive
            .office
            .previous_incarnation_turn_permits()
            .unwrap()
            .len(),
        1
    );
    let rec = alive
        .mgr
        .store()
        .read_active_turn(&alive.holder)
        .unwrap()
        .unwrap();
    assert!(rec.recovery_required);
    assert!(
        rec.recovery_reason
            .as_deref()
            .is_some_and(|r| r.contains("could not be verified exited")),
        "unproven inactive record must leave a recorded reason: {rec:?}"
    );
    alive.mgr.stop_all("test-end");
}

impl CrashWindowRestart {
    fn store_pending_is_none(&self) -> bool {
        self.mgr
            .store()
            .read_pending_start(&self.holder)
            .unwrap()
            .is_none()
    }
}
