use std::fs;
use std::time::{Duration, SystemTime};

use org_proto::external_auth::{AuthLoginRequestParams, MemberExternalApproveParams};
use ring::signature::{Ed25519KeyPair, KeyPair as _};

use crate::credentials::{format_rfc3339_ms, now_ms, rfc3339_now};
use crate::external::{ExternalLeaseRecord, EXTERNAL_LEASE_VERSION};
use crate::lifecycle::WakeBackoff;
use crate::wake::{PendingWakeItem, PendingWakeQueueRecord, WakeHoldReason, WakeKind, WakeOutcome};

use super::*;

fn fixed_past_mtime() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
}

fn backdate_mtime(path: &std::path::Path, when: SystemTime) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .expect("open file to backdate mtime")
        .set_modified(when)
        .expect("set_modified");
}

fn make_wake(sender_id: &str, item_id: &str, summary: &str) -> PendingWakeItem {
    PendingWakeItem {
        item_id: item_id.into(),
        kind: WakeKind::TaskAssignment,
        sender_id: sender_id.into(),
        sender_name: "Owner".into(),
        sender_handle: None,
        sender_relation: None,
        sender_is_person: true,
        conversation_id: None,
        source_id: item_id.into(),
        summary: summary.into(),
        attachment_ids: Vec::new(),
        enqueued_at_ms: now_ms(),
        session_affinity: None,
        model_override: None,
        effort_override: None,
    }
}

fn test_pubkey_b64() -> String {
    use base64::Engine as _;
    let rng = ring::rand::SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    base64::engine::general_purpose::STANDARD.encode(kp.public_key().as_ref())
}

fn approve_external_lease(mgr: &SessionManager, owner_id: &str, employee_id: &str) {
    let login = mgr
        .external_login_request(
            employee_id,
            &AuthLoginRequestParams {
                member: employee_id.into(),
                pubkey_ed25519_b64: test_pubkey_b64(),
                workspace_label: "test-ws".into(),
                hostname: None,
                workspace_path: None,
            },
        )
        .unwrap();
    mgr.external_approve(
        owner_id,
        &MemberExternalApproveParams {
            command_id: None,
            code: login.approval_code.into(),
            ttl_secs: None,
            takeover: false,
        },
    )
    .unwrap();
}

#[test]
fn set_hold_reports_only_real_hold_transitions() {
    let mut queue = PendingWakeQueueRecord::empty("emp-1");
    assert!(queue.set_hold(WakeHoldReason::Busy, 1_000, None));
    let first_updated = queue.updated_at.clone();
    assert_eq!(queue.hold_reason, Some(WakeHoldReason::Busy));
    assert_eq!(queue.held_since_ms, Some(1_000));
    assert_eq!(queue.retry_after_ms, None);

    // Identical Busy hold is a no-op so callers skip disk rewrites and fsyncs.
    assert!(!queue.set_hold(WakeHoldReason::Busy, 3_000, None));
    assert_eq!(queue.held_since_ms, Some(1_000));
    assert_eq!(queue.updated_at, first_updated);

    // Changing hold reason transitions held_since_ms and requires persistence.
    assert!(queue.set_hold(WakeHoldReason::HourlyLimit, 5_000, Some(65_000)));
    assert_eq!(queue.hold_reason, Some(WakeHoldReason::HourlyLimit));
    assert_eq!(queue.held_since_ms, Some(5_000));
    assert_eq!(queue.retry_after_ms, Some(65_000));

    // Same HourlyLimit + same retry_after_ms is a no-op; changing retry_after_ms writes.
    assert!(!queue.set_hold(WakeHoldReason::HourlyLimit, 7_000, Some(65_000)));
    assert!(queue.set_hold(WakeHoldReason::HourlyLimit, 9_000, Some(70_000)));
    assert_eq!(queue.held_since_ms, Some(5_000));
    assert_eq!(queue.retry_after_ms, Some(70_000));

    // AdmissionRefused detail: unchanged detail skips writes; changed detail updates; clearing clears.
    assert!(queue.set_hold_with_detail(
        WakeHoldReason::AdmissionRefused,
        11_000,
        None,
        Some("vault_credential_missing: openai"),
    ));
    assert_eq!(
        queue.hold_detail.as_deref(),
        Some("vault_credential_missing: openai")
    );
    assert!(!queue.set_hold_with_detail(
        WakeHoldReason::AdmissionRefused,
        12_000,
        None,
        Some("vault_credential_missing: openai"),
    ));
    assert!(queue.set_hold_with_detail(
        WakeHoldReason::AdmissionRefused,
        13_000,
        None,
        Some("provider_connection_disabled: openai"),
    ));
    assert_eq!(
        queue.hold_detail.as_deref(),
        Some("provider_connection_disabled: openai")
    );
    queue.clear_hold();
    assert_eq!(queue.hold_reason, None);
    assert_eq!(queue.hold_detail, None);
}

#[test]
fn unchanged_busy_hold_performs_zero_redundant_pending_wakes_rewrites() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = Arc::new(fx.make_manager(50, Duration::from_secs(3600), Duration::from_secs(30)));
    SessionManager::attach_self(&mgr);

    approve_external_lease(&mgr, &fx.owner_id, &fx.agent_a);
    assert_eq!(
        mgr.enqueue_wake(
            &fx.agent_a,
            make_wake(&fx.owner_id, "task:busy-noop", "Stay queued while leased"),
        ),
        WakeOutcome::Queued {
            reason: WakeHoldReason::Busy
        }
    );

    let wakes_path = mgr.store().pending_wakes_path(&fx.agent_a).unwrap();
    let initial = mgr
        .store()
        .read_pending_wakes(&fx.agent_a)
        .unwrap()
        .expect("pending wakes persisted");
    assert_eq!(initial.hold_reason, Some(WakeHoldReason::Busy));

    let past = fixed_past_mtime();
    backdate_mtime(&wakes_path, past);

    // Direct retries (e.g., triggered by another agent releasing a permit) must not rewrite disk.
    for _ in 0..3 {
        assert_eq!(
            mgr.process_due_wakes_for(&fx.agent_a),
            WakeOutcome::Queued {
                reason: WakeHoldReason::Busy
            }
        );
    }

    // Background retry ticks across >60s must neither attempt the leased member nor rewrite disk.
    let mut backoff = WakeBackoff::default();
    let base = now_ms();
    for offset in [0u64, 2_000, 4_000, 30_000, 62_000] {
        let attempted = mgr.process_due_wakes_with_backoff(&mut backoff, base + offset);
        assert!(
            !attempted.contains(&fx.agent_a),
            "externally leased agent must not be retried at +{offset}ms"
        );
    }

    assert_eq!(
        fs::metadata(&wakes_path).unwrap().modified().unwrap(),
        past,
        "pending-wakes.v1.json must not be rewritten when Busy hold is unchanged"
    );
    let after = mgr
        .store()
        .read_pending_wakes(&fx.agent_a)
        .unwrap()
        .expect("pending wakes still present");
    assert_eq!(after.updated_at, initial.updated_at);
}

#[test]
fn wake_retry_skips_active_managed_turn_and_drains_promptly_on_completion() {
    let gate_dir = tempfile::tempdir().unwrap();
    let gate_file = gate_dir.path().join("release-turn");
    let gated_script = format!(
        "#!/bin/sh\necho '{{\"kind\":\"ready\"}}'\nwhile IFS= read -r line; do\n  while [ ! -f '{}' ]; do sleep 0.02; done\n  printf '{{\"kind\":\"reply\",\"text\":\"done\"}}\\n'\ndone\n",
        gate_file.display()
    );
    let fx = WakeFixture::new(&gated_script);
    let mgr = Arc::new(fx.make_manager(50, Duration::from_secs(3600), Duration::from_secs(30)));
    SessionManager::attach_self(&mgr);

    assert_eq!(
        mgr.enqueue_wake(
            &fx.agent_a,
            make_wake(&fx.owner_id, "task:turn-1", "First long turn"),
        ),
        WakeOutcome::Started
    );
    assert!(
        wait_until(
            || mgr.has_active_managed_turn(&fx.agent_a)
                && fx.recorded.turns.lock().unwrap().len() == 1,
            Duration::from_secs(5)
        ),
        "first managed turn did not become active"
    );

    // Queue a second wake while the managed turn is actively running.
    assert_eq!(
        mgr.enqueue_wake(
            &fx.agent_a,
            make_wake(&fx.owner_id, "task:turn-2", "Second queued wake"),
        ),
        WakeOutcome::Queued {
            reason: WakeHoldReason::Busy
        }
    );
    let wakes_path = mgr.store().pending_wakes_path(&fx.agent_a).unwrap();
    let past = fixed_past_mtime();
    backdate_mtime(&wakes_path, past);

    // Retry ticks must skip the actively running member and leave pending-wakes.v1.json untouched.
    let mut backoff = WakeBackoff::default();
    let t0 = now_ms();
    for offset in [0u64, 2_000, 4_000, 62_000] {
        let attempted = mgr.process_due_wakes_with_backoff(&mut backoff, t0 + offset);
        assert!(
            !attempted.contains(&fx.agent_a),
            "busy managed agent must be skipped at +{offset}ms"
        );
    }
    assert_eq!(
        mgr.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Queued {
            reason: WakeHoldReason::Busy
        }
    );
    assert_eq!(
        fs::metadata(&wakes_path).unwrap().modified().unwrap(),
        past,
        "pending-wakes.v1.json must not be rewritten while managed turn holds Busy"
    );

    // Release the active turn: turn-end drain must run the queued wake promptly.
    fs::write(&gate_file, "go").unwrap();
    assert!(
        wait_until(
            || {
                let turns = fx.recorded.turns.lock().unwrap();
                turns.len() >= 2 && turns[1].contains("Second queued wake")
            },
            Duration::from_secs(5)
        ),
        "queued wake did not drain promptly when managed turn completed"
    );
    assert!(
        wait_until(
            || mgr
                .store()
                .read_pending_wakes(&fx.agent_a)
                .ok()
                .flatten()
                .is_none_or(|q| q.items.is_empty()),
            Duration::from_secs(5)
        ),
        "drained wake should be cleared from pending-wakes.v1.json"
    );

    // Also verify unmanaged-binding release: skipped while bound, attempted on the very next tick.
    let _binding = mgr
        .bindings()
        .issue(&fx.agent_b, "run-unmanaged-1", "sess-unmanaged-1", 1, None)
        .unwrap();
    assert_eq!(
        mgr.enqueue_wake(
            &fx.agent_b,
            make_wake(&fx.owner_id, "task:after-bind", "Wake after binding drops"),
        ),
        WakeOutcome::Queued {
            reason: WakeHoldReason::Busy
        }
    );
    let b_path = mgr.store().pending_wakes_path(&fx.agent_b).unwrap();
    backdate_mtime(&b_path, past);
    let attempted = mgr.process_due_wakes_with_backoff(&mut backoff, t0 + 64_000);
    assert!(!attempted.contains(&fx.agent_b));
    assert_eq!(fs::metadata(&b_path).unwrap().modified().unwrap(), past);

    mgr.bindings().revoke(&fx.agent_b, Some("run-unmanaged-1"));
    let attempted = mgr.process_due_wakes_with_backoff(&mut backoff, t0 + 66_000);
    assert!(
        attempted.contains(&fx.agent_b),
        "member must be retried immediately on the first tick after binding release"
    );
    assert!(
        wait_until(
            || fx
                .recorded
                .turns
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.contains("Wake after binding drops")),
            Duration::from_secs(5)
        ),
        "held wake did not start after unmanaged binding release"
    );

    mgr.stop_all("test end");
}

#[test]
fn wake_retry_skips_active_external_lease_and_wakes_on_revoke_and_expiry() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = Arc::new(fx.make_manager(50, Duration::from_secs(3600), Duration::from_secs(30)));
    SessionManager::attach_self(&mgr);

    // Part 1: active external lease skipped by org-wake-retry, then woken immediately on revoke.
    approve_external_lease(&mgr, &fx.owner_id, &fx.agent_a);
    assert_eq!(
        mgr.enqueue_wake(
            &fx.agent_a,
            make_wake(&fx.owner_id, "task:ext-revoke", "Wake after lease revoke"),
        ),
        WakeOutcome::Queued {
            reason: WakeHoldReason::Busy
        }
    );
    let a_path = mgr.store().pending_wakes_path(&fx.agent_a).unwrap();
    let past = fixed_past_mtime();
    backdate_mtime(&a_path, past);

    let mut backoff = WakeBackoff::default();
    let base = now_ms();
    for offset in [0u64, 2_000, 62_000] {
        let attempted = mgr.process_due_wakes_with_backoff(&mut backoff, base + offset);
        assert!(!attempted.contains(&fx.agent_a));
    }
    assert_eq!(fs::metadata(&a_path).unwrap().modified().unwrap(), past);

    assert!(
        mgr.external_revoke(&fx.owner_id, &fx.agent_a, None)
            .unwrap()
            .revoked
    );
    assert!(
        wait_until(
            || fx
                .recorded
                .turns
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.contains("Wake after lease revoke")),
            Duration::from_secs(5)
        ),
        "held wake did not start promptly on external lease revoke"
    );

    // Part 2: short-lived external lease skipped while active (clearing any stale backoff),
    // then woken on the very first retry tick once the lease expires naturally.
    mgr.set_budget_hold(Some("temporary hold".into()));
    assert_eq!(
        mgr.enqueue_wake(
            &fx.agent_b,
            make_wake(&fx.owner_id, "task:ext-expire", "Wake after lease expiry"),
        ),
        WakeOutcome::Queued {
            reason: WakeHoldReason::BudgetHold
        }
    );
    let t_hold = now_ms();
    assert!(mgr
        .process_due_wakes_with_backoff(&mut backoff, t_hold)
        .contains(&fx.agent_b));
    assert!(backoff.delay_ms(&fx.agent_b).is_some());
    mgr.stop_all("part 1 done");

    // Write a short-lived external lease before opening a fresh manager (with no budget hold)
    // so it loads into the RAM cache through the normal disk path.
    let expires_at_ms = now_ms().saturating_add(300);
    mgr.store()
        .write_external_lease(&ExternalLeaseRecord {
            version: EXTERNAL_LEASE_VERSION,
            session_id: "ext-short-ttl".into(),
            employee_id: fx.agent_b.clone(),
            pubkey_ed25519_b64: test_pubkey_b64(),
            workspace_label: "expiring-ws".into(),
            hostname: None,
            workspace_path: None,
            approved_by: fx.owner_id.clone(),
            approved_at: rfc3339_now(),
            expires_at: format_rfc3339_ms(expires_at_ms),
            revoked_at: None,
        })
        .unwrap();
    let mgr2 = Arc::new(fx.make_manager(50, Duration::from_secs(3600), Duration::from_secs(30)));
    SessionManager::attach_self(&mgr2);
    assert!(mgr2.has_active_external_lease(&fx.agent_b));
    assert_eq!(
        mgr2.enqueue_wake(
            &fx.agent_b,
            make_wake(&fx.owner_id, "task:ext-expire-2", "Wake right after expiry"),
        ),
        WakeOutcome::Queued {
            reason: WakeHoldReason::Busy
        }
    );
    let b_path = mgr2.store().pending_wakes_path(&fx.agent_b).unwrap();
    backdate_mtime(&b_path, past);

    // First tick settles the prior BudgetHold backoff (transitioning to Busy with zero disk
    // rewrite); subsequent ticks while the lease is active skip agent_b completely.
    let _ = mgr2.process_due_wakes_with_backoff(&mut backoff, now_ms());
    assert_eq!(backoff.delay_ms(&fx.agent_b), None);
    let attempted = mgr2.process_due_wakes_with_backoff(&mut backoff, now_ms());
    assert!(!attempted.contains(&fx.agent_b));
    assert_eq!(fs::metadata(&b_path).unwrap().modified().unwrap(), past);

    // Wait for natural lease expiry; the very first retry tick must attempt and start the wake.
    assert!(
        wait_until(
            || !mgr2.has_active_external_lease(&fx.agent_b),
            Duration::from_secs(2)
        ),
        "short-lived external lease did not expire"
    );
    let attempted = mgr2.process_due_wakes_with_backoff(&mut backoff, now_ms());
    assert!(
        attempted.contains(&fx.agent_b),
        "agent must be attempted immediately on the first retry tick after lease expiry"
    );
    assert!(
        wait_until(
            || fx
                .recorded
                .turns
                .lock()
                .unwrap()
                .iter()
                .any(|t| t.contains("Wake right after expiry")),
            Duration::from_secs(5)
        ),
        "held wake did not start promptly after external lease expiry"
    );

    mgr2.stop_all("test end");
}
