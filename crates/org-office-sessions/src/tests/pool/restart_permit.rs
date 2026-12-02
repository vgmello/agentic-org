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
