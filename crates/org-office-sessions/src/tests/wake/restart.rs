//! A host restart mid-turn leaves the agent startable and retries the wake it was handling once,
//! when startup recovery proves the turn's processes exited (`ADR-0030` d8..9, `TASK-333.23`).

use super::*;
use crate::tests::FixedOracle;

const HANG_SCRIPT: &str = r#"#!/bin/sh
echo '{"kind":"ready"}'
while IFS= read -r line; do
  sleep 30
done
"#;

#[test]
fn a_restart_mid_turn_recovers_the_agent_and_retries_its_wake_once() {
    let fx = WakeFixture::new(HANG_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    assert_eq!(
        mgr.enqueue_wake(&fx.agent_a, interrupted_dm(&fx.agent_b)),
        WakeOutcome::Started
    );
    kill_mid_turn(&mgr, &fx.owner_id, &fx.agent_a);
    drop(mgr);

    let after = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    after
        .recover_on_startup_with(&FixedOracle(Ok(true)))
        .unwrap();
    let rec = after
        .store()
        .read_active_turn(&fx.agent_a)
        .unwrap()
        .unwrap();
    assert!(!rec.recovery_required, "proven exit needs no operator");
    assert_eq!(
        after.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Started
    );
    assert!(wait_until(
        || fx.recorded.turns.lock().unwrap().len() >= 2,
        Duration::from_secs(8)
    ));
    let turns = fx.recorded.turns.lock().unwrap().clone();
    assert_eq!(turns.len(), 2, "{turns:?}");
    assert!(turns[1].contains("Interrupted DM"), "{turns:?}");
    assert!(
        turns[1].contains("could not confirm which actions completed")
            && turns[1].contains("Accepted so far: none confirmed"),
        "{turns:?}"
    );
    kill_mid_turn(&after, &fx.owner_id, &fx.agent_a);

    // The same wake interrupted again fails closed instead of looping.
    let third = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    third
        .recover_on_startup_with(&FixedOracle(Ok(true)))
        .unwrap();
    let rec = third
        .store()
        .read_active_turn(&fx.agent_a)
        .unwrap()
        .unwrap();
    assert!(rec.recovery_required);
    assert!(rec.recovery_reason.unwrap().contains("dm-1"));
    assert_ne!(
        third.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Started
    );
    third.stop_all("test-end");
}

/// Two independent restarts minutes apart are not a crash loop: the recovered turn's wake is
/// retried again instead of holding the agent (`TASK-333.76`).
#[test]
fn a_second_restart_after_the_crash_loop_window_retries_the_wake_again() {
    let fx = WakeFixture::new(HANG_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    assert_eq!(
        mgr.enqueue_wake(&fx.agent_a, interrupted_dm(&fx.agent_b)),
        WakeOutcome::Started
    );
    kill_mid_turn(&mgr, &fx.owner_id, &fx.agent_a);
    drop(mgr);

    let after = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    after
        .recover_on_startup_with(&FixedOracle(Ok(true)))
        .unwrap();
    assert_eq!(
        after.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Started
    );
    kill_mid_turn(&after, &fx.owner_id, &fx.agent_a);
    // The recovered turn ran past the window before the next restart.
    let mut queue = after
        .store()
        .read_pending_wakes(&fx.agent_a)
        .unwrap()
        .unwrap();
    queue.interrupted_at_ms = queue
        .interrupted_at_ms
        .map(|at| at - crate::wake::CRASH_LOOP_WINDOW_MS);
    after.store().write_pending_wakes(&queue).unwrap();
    drop(after);

    let third = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    third
        .recover_on_startup_with(&FixedOracle(Ok(true)))
        .unwrap();
    let rec = third
        .store()
        .read_active_turn(&fx.agent_a)
        .unwrap()
        .unwrap();
    assert!(!rec.recovery_required, "{:?}", rec.recovery_reason);
    assert_eq!(
        third.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Started
    );
    third.stop_all("test-end");
}

#[test]
fn a_planned_restart_mid_turn_retries_its_wake_and_an_unproven_exit_shows_why() {
    let fx = WakeFixture::new(HANG_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    assert_eq!(
        mgr.enqueue_wake(&fx.agent_a, interrupted_dm(&fx.agent_b)),
        WakeOutcome::Started
    );
    assert!(wait_until(
        || mgr
            .inspect_session(&fx.owner_id, Some(&fx.agent_a))
            .ok()
            .is_some_and(|r| r.session.state == SessionState::Running),
        Duration::from_secs(4)
    ));
    // A clean drain: the child is stopped and reaped, but its turn never finished.
    mgr.shutdown("planned restart");
    drop(mgr);

    let blocked = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    blocked
        .recover_on_startup_with(&FixedOracle(Ok(false)))
        .unwrap();
    let view = blocked
        .inspect_session(&fx.owner_id, Some(&fx.agent_a))
        .unwrap()
        .session;
    assert!(view.recovery_required);
    assert!(
        view.last_error
            .is_some_and(|e| e.contains("could not be verified exited")),
        "the session read shows why"
    );
    drop(blocked);

    let after = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    after
        .recover_on_startup_with(&FixedOracle(Ok(true)))
        .unwrap();
    assert_eq!(
        after.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Started
    );
    assert!(wait_until(
        || fx.recorded.turns.lock().unwrap().len() >= 2,
        Duration::from_secs(8)
    ));
    let turns = fx.recorded.turns.lock().unwrap().clone();
    assert!(turns[1].contains("Interrupted DM"), "{turns:?}");
    after.stop_all("test-end");
}

#[test]
fn clearing_a_recovery_required_agent_requeues_its_interrupted_wake() {
    let fx = WakeFixture::new(HANG_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    assert_eq!(
        mgr.enqueue_wake(&fx.agent_a, interrupted_dm(&fx.agent_b)),
        WakeOutcome::Started
    );
    kill_mid_turn(&mgr, &fx.owner_id, &fx.agent_a);
    drop(mgr);

    let after = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    after
        .recover_on_startup_with(&FixedOracle(Ok(false)))
        .unwrap();
    assert!(
        after
            .store()
            .read_active_turn(&fx.agent_a)
            .unwrap()
            .unwrap()
            .recovery_required
    );
    // The owner's clear wins over an unproven exit (`ADR-0030` d9) and keeps the wake.
    after.clear_stall_lock(&fx.owner_id, &fx.agent_a).unwrap();
    assert!(wait_until(
        || fx.recorded.turns.lock().unwrap().len() >= 2,
        Duration::from_secs(8)
    ));
    let turns = fx.recorded.turns.lock().unwrap().clone();
    assert!(turns[1].contains("Interrupted DM"), "{turns:?}");
    after.stop_all("test-end");
}

#[test]
fn an_explicit_mid_turn_stop_is_not_rerun_after_a_restart() {
    let fx = WakeFixture::new(HANG_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    assert_eq!(
        mgr.enqueue_wake(&fx.agent_a, interrupted_dm(&fx.agent_b)),
        WakeOutcome::Started
    );
    assert!(wait_until(
        || mgr
            .inspect_session(&fx.owner_id, Some(&fx.agent_a))
            .ok()
            .is_some_and(|r| r.session.state == SessionState::Running),
        Duration::from_secs(4)
    ));
    mgr.stop_session(&fx.agent_a, "owner stop").unwrap();
    mgr.shutdown("host restart");
    drop(mgr);

    let after = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    after
        .recover_on_startup_with(&FixedOracle(Ok(true)))
        .unwrap();
    assert_ne!(
        after.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Started
    );
    let view = after
        .inspect_session(&fx.owner_id, Some(&fx.agent_a))
        .unwrap()
        .session;
    assert!(
        !view.recovery_required && view.pending_wake_count == 0,
        "{view:?}"
    );
    assert_eq!(fx.recorded.turns.lock().unwrap().len(), 1);
    after.stop_all("test-end");
}

fn interrupted_dm(sender: &str) -> PendingWakeItem {
    PendingWakeItem {
        item_id: "dm-1".into(),
        kind: WakeKind::Handoff,
        sender_id: sender.to_owned(),
        sender_name: "Grace".into(),
        sender_handle: None,
        sender_relation: None,
        sender_is_person: false,
        conversation_id: Some("c1".into()),
        audience: None,
        source_id: "msg-1".into(),
        summary: "Interrupted DM".into(),
        attachment_ids: Vec::new(),
        enqueued_at_ms: now_ms(),
        session_affinity: None,
        model_override: None,
        effort_override: None,
    }
}

/// The host dies mid-turn: the turn's durable record needs recovery, as when killed.
fn kill_mid_turn(mgr: &SessionManager, owner: &str, agent: &str) {
    assert!(wait_until(
        || mgr
            .inspect_session(owner, Some(agent))
            .ok()
            .is_some_and(|r| r.session.state == SessionState::Running),
        Duration::from_secs(4)
    ));
    mgr.registry.lock().unwrap().live[agent]
        .state
        .lock()
        .unwrap()
        .recovery_required = true;
    mgr.shutdown("host restart");
}
