//! A host restart during an agent turn never leaks the turn permit (`TASK-333.21`): the next
//! office start releases every permit the previous incarnation held, so another agent on the
//! same single-slot connection can start a turn.

use super::queued_turns::{gated_script, single_slot_pair};
use super::start_races::start_params;
use super::*;
use org_office::testkit_support::office_harness;

#[test]
fn a_host_restart_mid_turn_releases_the_turn_permit_on_the_next_start() {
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
    // The host dies mid-turn: nothing in this process releases the permit, so it outlives
    // the office as it does when the process is killed.
    let held = mgr.registry.lock().unwrap().live[&holder]
        .active_permit
        .lock()
        .unwrap()
        .take();
    assert!(held.is_some());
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
    mgr.recover_on_startup().unwrap();
    mgr.start_session(&owner, &start_params(&waiter, "after restart"))
        .unwrap();
    assert!(
        wait_until(Duration::from_secs(8), || {
            recorded
                .turns
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.contains("after restart"))
        }),
        "the restarted office must free the previous incarnation's permit"
    );
    mgr.stop_all("test-end");
}
