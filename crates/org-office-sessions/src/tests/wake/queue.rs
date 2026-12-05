//! Pending-wake coalescing, hourly limits, the deadlock breaker, and budget holds (`C8`, `L3`).

use super::*;

#[test]
fn c8_busy_agent_coalesces_three_arriving_wakes_into_one_follow_up_turn() {
    let fx = WakeFixture::new(SLOW_TURN_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));

    mgr.start_session(
        &fx.owner_id,
        &MemberSessionStartParams {
            command_id: next_id(),
            employee_id: fx.agent_a.clone(),
            instruction: Some("Initial work".into()),
            workspace: None,
            resume_runtime_session_id: None,
            fresh: false,
            model: None,
            effort: None,
        },
    )
    .unwrap();
    assert!(wait_until(
        || mgr
            .inspect_session(&fx.owner_id, Some(&fx.agent_a))
            .ok()
            .is_some_and(|r| r.session.state == SessionState::Running),
        Duration::from_secs(2)
    ));
    for i in 1..=3 {
        let res = mgr.enqueue_wake(
            &fx.agent_a,
            PendingWakeItem {
                item_id: format!("m-{i}"),
                kind: WakeKind::Handoff,
                sender_id: fx.agent_b.clone(),
                sender_name: "Grace".into(),
                sender_handle: None,
                sender_relation: None,
                sender_is_person: false,
                conversation_id: Some("c1".into()),
                audience: None,
                source_id: format!("msg-{i}"),
                summary: format!("Queued item {i}"),
                attachment_ids: Vec::new(),
                enqueued_at_ms: now_ms(),
                session_affinity: None,
                model_override: None,
                effort_override: None,
            },
        );
        assert_eq!(
            res,
            WakeOutcome::Queued {
                reason: WakeHoldReason::Busy
            }
        );
    }
    assert!(wait_until(
        || fx.recorded.turns.lock().unwrap().len() >= 2,
        Duration::from_secs(3)
    ));
    let coalesced = fx.recorded.turns.lock().unwrap()[1].clone();
    assert!(coalesced.contains("Queued item 1"));
    assert!(coalesced.contains("Queued item 2"));
    assert!(coalesced.contains("Queued item 3"));
    mgr.stop_all("done");
}

#[test]
fn c8_hourly_limit_person_exemption_and_post_restart_pending_wakes() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_manager(2, Duration::from_millis(2000), Duration::from_secs(2));

    let make_agent_wake = |id: &str| PendingWakeItem {
        item_id: id.into(),
        kind: WakeKind::Ask,
        sender_id: fx.agent_b.clone(),
        sender_name: "Grace".into(),
        sender_handle: None,
        sender_relation: None,
        sender_is_person: false,
        conversation_id: None,
        audience: None,
        source_id: id.into(),
        summary: format!("Peer ask {id}"),
        attachment_ids: Vec::new(),
        enqueued_at_ms: now_ms(),
        session_affinity: None,
        model_override: None,
        effort_override: None,
    };

    assert_eq!(
        mgr.enqueue_wake(&fx.agent_a, make_agent_wake("ask-1")),
        WakeOutcome::Started
    );
    mgr.stop_all("step1");
    assert_eq!(
        mgr.enqueue_wake(&fx.agent_a, make_agent_wake("ask-2")),
        WakeOutcome::Started
    );
    mgr.stop_all("step2");
    assert_eq!(
        mgr.enqueue_wake(&fx.agent_a, make_agent_wake("ask-3")),
        WakeOutcome::Queued {
            reason: WakeHoldReason::HourlyLimit
        }
    );

    // Person task assignment is exempt from hourly limit (AVAIL-2, AVAIL-6)!
    let p_wake = mgr.on_task_assigned(
        &fx.agent_a,
        &fx.owner_id,
        "Owner",
        true,
        "T-A99",
        "Urgent prod fix",
    );
    assert_eq!(p_wake, WakeOutcome::Started);
    mgr.stop_all("step3");

    // Simulate window expiry (LIVE-3) + full office restart (LIVE-4) with durable pending wake.
    std::thread::sleep(Duration::from_millis(2100));
    let mgr_after_restart = fx.make_manager(2, Duration::from_millis(2000), Duration::from_secs(2));
    mgr_after_restart
        .store()
        .write_pending_wakes(&crate::wake::PendingWakeQueueRecord {
            version: 1,
            employee_id: fx.agent_a.clone(),
            items: vec![PendingWakeItem {
                item_id: "after-restart-1".into(),
                kind: WakeKind::Mention,
                sender_id: fx.agent_b.clone(),
                sender_name: "Grace".into(),
                sender_handle: None,
                sender_relation: None,
                sender_is_person: false,
                conversation_id: Some("c-gen".into()),
                audience: None,
                source_id: "msg-restart".into(),
                summary: "Survives restart".into(),
                attachment_ids: Vec::new(),
                enqueued_at_ms: now_ms(),
                session_affinity: None,
                model_override: None,
                effort_override: None,
            }],
            hold_reason: Some(WakeHoldReason::HourlyLimit),
            held_since_ms: Some(now_ms().saturating_sub(2200)),
            retry_after_ms: Some(now_ms().saturating_sub(10)),
            updated_at: crate::credentials::rfc3339_now(),
            seen_item_ids: Vec::new(),
            interrupted_item_ids: Vec::new(),
            interrupted_at_ms: None,
            restart_note: None,
        })
        .unwrap();
    assert_eq!(
        mgr_after_restart.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Started
    );
    mgr_after_restart.stop_all("done");
}

#[test]
fn c8_mutual_suspension_deadlock_breaker_resumes_peer_without_human_intervention() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));

    // Agent B is suspended waiting for an answer from Agent A (LIVE-8 / ADR-0030 d7).
    mgr.store()
        .write_suspended_state(&crate::wake::SuspendedStateRecord {
            version: 1,
            employee_id: fx.agent_b.clone(),
            session_id: "sess-b-1".into(),
            runtime_session_id: Some("rsid-b-1".into()),
            suspended_since: crate::credentials::rfc3339_now(),
            asks: vec![SuspendedAskEntry {
                ask_id: "ask-b-to-a".into(),
                conversation_id: "dm-ab".into(),
                question_summary: "What API version do you emit?".into(),
                waiting_for_member_id: Some(fx.agent_a.clone()),
                waiting_for_name: Some("Ada".into()),
                asked_by_subagent: false,
                opened_at_ms: now_ms(),
            }],
            reaped_background_tasks: Vec::new(),
            pending_resume_answers: Vec::new(),
            hold_reason: None,
            held_since_ms: None,
            updated_at: crate::credentials::rfc3339_now(),
        })
        .unwrap();

    // An ordinary peer message stays queued as Suspended (WAKE-3).
    let blocked = mgr.enqueue_wake(
        &fx.agent_b,
        PendingWakeItem {
            item_id: "other-dm".into(),
            kind: WakeKind::DirectMessage,
            sender_id: fx.agent_a.clone(),
            sender_name: "Ada".into(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: false,
            conversation_id: Some("dm-ab".into()),
            audience: None,
            source_id: "msg-ab".into(),
            summary: "Just checking in".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    assert_eq!(
        blocked,
        WakeOutcome::Queued {
            reason: WakeHoldReason::Suspended
        }
    );

    // An ask from Agent A (whom B is waiting on) breaks the mutual deadlock and wakes B!
    let broken = mgr.enqueue_wake(
        &fx.agent_b,
        PendingWakeItem {
            item_id: "ask-a-to-b".into(),
            kind: WakeKind::Ask,
            sender_id: fx.agent_a.clone(),
            sender_name: "Ada".into(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: false,
            conversation_id: Some("dm-ab".into()),
            audience: None,
            source_id: "ask-a-to-b".into(),
            summary: "Which auth header format?".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    assert_eq!(broken, WakeOutcome::Started);
    assert!(wait_until(
        || !fx.recorded.turns.lock().unwrap().is_empty(),
        Duration::from_secs(3)
    ));
    let turn_text = fx.recorded.turns.lock().unwrap()[0].clone();
    assert!(turn_text.contains("Which auth header format?"));
    assert!(turn_text.contains("What API version do you emit?"));
    assert_eq!(
        fx.recorded.resumes.lock().unwrap()[0].as_deref(),
        Some("rsid-b-1")
    );
    mgr.stop_all("done");
}

#[test]
fn pass1_idle_live_session_accepts_subsequent_wake_and_person_run_clears_stall_lock() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));

    // 1. High #1 regression: start a session, wait until Idle (binding stays active!), then
    // enqueue a peer wake -> MUST dispatch immediately instead of sticking in Busy forever.
    mgr.start_session(
        &fx.owner_id,
        &MemberSessionStartParams {
            command_id: next_id(),
            employee_id: fx.agent_a.clone(),
            instruction: Some("First turn".into()),
            workspace: None,
            resume_runtime_session_id: None,
            fresh: false,
            model: None,
            effort: None,
        },
    )
    .unwrap();
    assert!(wait_until(
        || mgr
            .inspect_session(&fx.owner_id, Some(&fx.agent_a))
            .ok()
            .is_some_and(|r| r.session.state == SessionState::Idle),
        Duration::from_secs(3)
    ));
    let wake = mgr.enqueue_wake(
        &fx.agent_a,
        PendingWakeItem {
            item_id: "idle-wake-1".into(),
            kind: WakeKind::DirectMessage,
            sender_id: fx.owner_id.clone(),
            sender_name: "Owner".into(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: true,
            conversation_id: Some("dm-oa".into()),
            audience: None,
            source_id: "msg-idle-1".into(),
            summary: "Follow up while live idle".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    assert_eq!(wake, WakeOutcome::Started);
    assert!(wait_until(
        || fx.recorded.turns.lock().unwrap().len() >= 2,
        Duration::from_secs(3)
    ));
    mgr.stop_all("step1");

    // 2. Medium #9 regression: person Run clears stall_locked (LIVE-13), while autonomous wake stays held.
    let mut rec = mgr.store().read_active_turn(&fx.agent_a).unwrap().unwrap();
    rec.stall_locked = true;
    rec.consecutive_stalls = 3;
    mgr.store().write_active_turn(&rec).unwrap();
    let held = mgr.enqueue_wake(
        &fx.agent_a,
        PendingWakeItem {
            item_id: "stall-held-1".into(),
            kind: WakeKind::Ask,
            sender_id: fx.agent_b.clone(),
            sender_name: "Grace".into(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: false,
            conversation_id: None,
            audience: None,
            source_id: "ask-s1".into(),
            summary: "Should stay held".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    assert_eq!(
        held,
        WakeOutcome::Queued {
            reason: WakeHoldReason::StallLocked
        }
    );
    mgr.start_session(
        &fx.owner_id,
        &MemberSessionStartParams {
            command_id: next_id(),
            employee_id: fx.agent_a.clone(),
            instruction: Some("Owner manually resumes stalled agent".into()),
            workspace: None,
            resume_runtime_session_id: None,
            fresh: false,
            model: None,
            effort: None,
        },
    )
    .expect("person Run must clear stall_locked and start");
    mgr.stop_all("done");
}

#[test]
fn pass1_concurrent_live8_deadlock_process_due_wakes_and_redaction() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_millis(80));

    // 1. High #2 regression: agent B is suspended on A AND already has A's ask queued in
    // pending-wakes.v1.json (real concurrent LIVE-8); process_due_wakes breaks deadlock!
    mgr.store()
        .write_suspended_state(&crate::wake::SuspendedStateRecord {
            version: 1,
            employee_id: fx.agent_b.clone(),
            session_id: "sess-b-live8".into(),
            runtime_session_id: Some("rsid-b-live8".into()),
            suspended_since: crate::credentials::rfc3339_now(),
            asks: vec![SuspendedAskEntry {
                ask_id: "ask-b-live8".into(),
                conversation_id: "dm-ab".into(),
                question_summary: "Need secret sk-ant-oat01-SECRETTOKEN1234567890".into(),
                waiting_for_member_id: Some(fx.agent_a.clone()),
                waiting_for_name: Some("Ada".into()),
                asked_by_subagent: false,
                opened_at_ms: now_ms(),
            }],
            reaped_background_tasks: Vec::new(),
            pending_resume_answers: Vec::new(),
            hold_reason: None,
            held_since_ms: None,
            updated_at: crate::credentials::rfc3339_now(),
        })
        .unwrap();
    // Medium #12: secret prefix is redacted on disk!
    let raw_susp =
        fs::read_to_string(mgr.store().suspended_state_path(&fx.agent_b).unwrap()).unwrap();
    assert!(!raw_susp.contains("SECRETTOKEN1234567890"), "{raw_susp}");

    mgr.store()
        .write_pending_wakes(&crate::wake::PendingWakeQueueRecord {
            version: 1,
            employee_id: fx.agent_b.clone(),
            items: vec![PendingWakeItem {
                item_id: "live8-queued-ask".into(),
                kind: WakeKind::Ask,
                sender_id: fx.agent_a.clone(),
                sender_name: "Ada".into(),
                sender_handle: None,
                sender_relation: None,
                sender_is_person: false,
                conversation_id: Some("dm-ab".into()),
                audience: None,
                source_id: "ask-a-live8".into(),
                summary: "Concurrent peer ask".into(),
                attachment_ids: Vec::new(),
                enqueued_at_ms: now_ms(),
                session_affinity: None,
                model_override: None,
                effort_override: None,
            }],
            hold_reason: Some(WakeHoldReason::Busy),
            held_since_ms: Some(now_ms().saturating_sub(50)),
            retry_after_ms: None,
            updated_at: crate::credentials::rfc3339_now(),
            seen_item_ids: Vec::new(),
            interrupted_item_ids: Vec::new(),
            interrupted_at_ms: None,
            restart_note: None,
        })
        .unwrap();
    assert_eq!(mgr.process_due_wakes_for(&fx.agent_b), WakeOutcome::Started);
    assert!(wait_until(
        || !fx.recorded.turns.lock().unwrap().is_empty(),
        Duration::from_secs(3)
    ));
    mgr.stop_all("done");
}

#[test]
fn l3_office_agent_budget_hold_blocks_wake_until_extended_or_cleared() {
    use org_proto::budgets::{
        BudgetExtendOnceParams, BudgetPeriodKind, BudgetScopeKind, BudgetSetParams,
        BudgetTimeZoneSource, BudgetUnit,
    };
    use org_proto::costs::{
        AttributionBasis, CostUsageRecordParams, UsageActorKind, UsageScopeKind,
    };

    let fx = WakeFixture::new(SLOW_TURN_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));

    // Set a 1,000-token daily budget for agent_a and record 1,000 tokens -> triggers L3 hold!
    let budget = fx
        .office
        .budget_set(
            &fx.owner_id,
            BudgetSetParams {
                operation_id: next_id(),
                scope_kind: BudgetScopeKind::Agent,
                task_id: None,
                agent_id: Some(fx.agent_a.clone()),
                release_id: None,
                period_kind: BudgetPeriodKind::Day,
                unit: BudgetUnit::Tokens,
                limit_amount: 1_000,
                time_zone: Some("UTC".into()),
                time_zone_source: Some(BudgetTimeZoneSource::OwnerPerson),
                reason: None,
            },
        )
        .unwrap()
        .unwrap()
        .budget;
    let occurred_at =
        org_office::format_rfc3339_ms(org_office::organization_family::testkit::CREATION_AT.0);
    fx.office
        .record_office_usage(CostUsageRecordParams {
            id: None,
            producer_id: "test-session".into(),
            source_event_id: "ev-budget-hit".into(),
            run_id: None,
            actor_kind: UsageActorKind::Agent,
            employee_id: Some(fx.agent_a.clone()),
            runtime: "fake".into(),
            provider: None,
            model: None,
            occurred_at,
            source_metadata_json: None,
            input_tokens: Some(600),
            output_tokens: Some(400),
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            reasoning_tokens: Some(0),
            token_issue: None,
            runtime_cost_micro_usd: None,
            is_subscription: false,
            scope_kind: UsageScopeKind::Organization,
            task_id: None,
            project_id: None,
            team_id: None,
            feature_id: None,
            milestone_id: None,
            release_id: None,
            task_type_snapshot: None,
            work_type: None,
            attribution_basis: AttributionBasis::Unattributed,
        })
        .unwrap()
        .unwrap();

    // Wake for agent_a is held on BudgetHold, while agent_b is unaffected!
    let held = mgr.on_task_assigned(
        &fx.agent_a,
        &fx.owner_id,
        "Owner",
        true,
        "task-1",
        "Check status",
    );
    assert_eq!(
        held,
        WakeOutcome::Queued {
            reason: WakeHoldReason::BudgetHold
        }
    );

    // One-time +20% extension (1_000 -> 1_200 > 1_000) releases hold and retry_budget_held wakes agent_a!
    fx.office
        .budget_extend_once(
            &fx.owner_id,
            BudgetExtendOnceParams {
                operation_id: next_id(),
                budget_id: budget.id,
                reason: Some("finish turn".into()),
            },
        )
        .unwrap()
        .unwrap();
    mgr.retry_budget_held();
    assert!(wait_until(
        || !fx.recorded.turns.lock().unwrap().is_empty(),
        Duration::from_secs(3)
    ));
    mgr.stop_all("done");
}

/// `TASK-333.3`: a held wake backs off per member (2 s doubling, capped) instead of retrying
/// every loop tick, and a new wake for that member retries at once.
#[test]
fn held_wakes_back_off_and_a_new_wake_retries_immediately() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = Arc::new(fx.make_manager(50, Duration::from_secs(3600), Duration::from_secs(30)));
    SessionManager::attach_self(&mgr);
    mgr.set_budget_hold(Some("hold".into()));
    assert_eq!(
        mgr.on_task_assigned(&fx.agent_a, &fx.owner_id, "Owner", true, "t-1", "One"),
        WakeOutcome::Queued {
            reason: WakeHoldReason::BudgetHold
        }
    );
    let a = fx.agent_a.as_str();
    let tried = |b: &mut crate::lifecycle::WakeBackoff, now: u64| {
        mgr.process_due_wakes_with_backoff(b, now)
            .iter()
            .any(|id| id == a)
    };
    let mut backoff = crate::lifecycle::WakeBackoff::default();
    let t0 = 1_000_000u64;
    assert!(
        tried(&mut backoff, t0),
        "first pass attempts the held member"
    );
    assert_eq!(backoff.delay_ms(a), Some(2_000));
    assert!(!tried(&mut backoff, t0 + 1_999), "inside the 2 s backoff");
    assert!(tried(&mut backoff, t0 + 2_000));
    assert_eq!(backoff.delay_ms(a), Some(4_000), "backoff doubles");
    assert!(!tried(&mut backoff, t0 + 5_999));
    assert!(tried(&mut backoff, t0 + 6_000));
    assert_eq!(backoff.delay_ms(a), Some(8_000));

    // A new wake for the member retries on the next pass, inside its backoff window.
    let _ = mgr.on_task_assigned(&fx.agent_a, &fx.owner_id, "Owner", true, "t-2", "Two");
    assert!(
        tried(&mut backoff, t0 + 6_001),
        "a new wake retries immediately"
    );
    assert_eq!(backoff.delay_ms(a), Some(16_000));

    // The delay is capped at five minutes.
    let mut now = t0 + 6_001;
    for _ in 0..12 {
        now += backoff.delay_ms(a).unwrap();
        assert!(tried(&mut backoff, now));
    }
    assert_eq!(backoff.delay_ms(a), Some(300_000));

    // Lifting the hold retries the member directly; the loop then drops its backoff at once.
    mgr.set_budget_hold(None);
    assert!(
        tried(&mut backoff, now + 1),
        "a cleared hold ends the backoff"
    );
    assert_eq!(backoff.delay_ms(a), None);
}

#[test]
fn idle_employee_is_only_reconciled_on_the_full_scan() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_manager(50, Duration::from_secs(3600), Duration::from_secs(30));
    std::fs::create_dir_all(
        mgr.store()
            .pending_wakes_path(&fx.agent_a)
            .unwrap()
            .parent()
            .unwrap(),
    )
    .unwrap();
    let mut backoff = crate::lifecycle::WakeBackoff::default();
    let scan = |state: &mut _, at| {
        mgr.process_due_wakes_with_backoff(state, at)
            .contains(&fx.agent_a)
    };
    assert!(scan(&mut backoff, 1));
    assert!(!scan(&mut backoff, 2_001));
    assert!(scan(&mut backoff, 60_001));
}

/// TASK-333.11: a member with no execution configuration is refused before any process starts,
/// and the refusal reason is recorded once per hold, not once per retry.
#[test]
fn wake_without_execution_config_starts_no_process_and_records_reason_once() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let snap = fx.office.org_snapshot().unwrap();
    let marker = fx._bin_dir.path().join("launched");
    let claude_bin = fx._bin_dir.path().join("claude");
    fs::write(
        &claude_bin,
        format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
    )
    .unwrap();
    fs::set_permissions(&claude_bin, fs::Permissions::from_mode(0o755)).unwrap();
    let req = Request::new::<HrHire>(
        2,
        &HrHireParams {
            command_id: next_id(),
            request_id: next_id(),
            employee_id: next_id(),
            home_team_id: snap.teams[0].id.clone(),
            role_id: None,
            proposal: HireProposalWire {
                name: "Hal".into(),
                handle: "hal".into(),
                title: Some("Recruiter".into()),
                focus: None,
                role_text: None,
                title_in_team: None,
                reports_to_employee_id: Some(fx.owner_id.clone()),
                office_id: None,
                model_profile_id: None,
                model_id: None,
                permission_preset: None,
                tools_config: Vec::new(),
                system_prompt_markdown: None,
                body: None,
                effort: None,
            },
            reason: "No execution config".into(),
        },
    )
    .unwrap();
    let resp = fx
        .office
        .dispatch_hiring_rpc(Some(&fx.owner_id), &req)
        .unwrap();
    let org_proto::Outcome::Result(val) = resp.outcome else {
        panic!("hire failed: {resp:?}");
    };
    let hired: org_proto::hiring::HireOpResult = serde_json::from_value(val).unwrap();
    let agent = hired.employee_id.unwrap();
    // Sign the only connection out so no ready profile can stand in for the missing config.
    let conn = fx.office.load_provider_connections().unwrap().remove(0);
    fx.office
        .provider_connection_refresh(
            &fx.owner_id,
            org_proto::providers::ProviderConnectionRefreshParams {
                connection_id: conn.id.as_str().to_owned(),
                driver_version: Some("1.0.0".into()),
                auth_signed_in: Some(false),
                observed_subscription_identity: None,
                operator_attested_subscription: false,
                models: Vec::new(),
                issue_code: None,
                ttl_seconds: Some(300),
            },
        )
        .unwrap()
        .unwrap();

    let mut reg = RuntimeRegistry::production();
    reg.register(
        Arc::new(org_agent_runtime_claude::ClaudeRuntime::new()),
        Some(claude_bin),
    );
    let mut cfg = SessionManagerConfig::production(fx._sock_dir.path().join("office.sock"));
    cfg.runtimes = reg;
    let mgr = SessionManager::new(Arc::clone(&fx.office), cfg);
    let wake = |id: &str| PendingWakeItem {
        item_id: id.into(),
        kind: WakeKind::Handoff,
        sender_id: fx.owner_id.clone(),
        sender_name: "Owner".into(),
        sender_handle: None,
        sender_relation: None,
        sender_is_person: true,
        conversation_id: None,
        audience: None,
        source_id: id.into(),
        summary: "Hire someone".into(),
        attachment_ids: Vec::new(),
        enqueued_at_ms: now_ms(),
        session_affinity: None,
        model_override: None,
        effort_override: None,
    };
    let refused = WakeOutcome::Queued {
        reason: WakeHoldReason::AdmissionRefused,
    };
    assert_eq!(mgr.enqueue_wake(&agent, wake("w-1")), refused);
    assert_eq!(mgr.enqueue_wake(&agent, wake("w-2")), refused);
    std::thread::sleep(Duration::from_millis(200));
    assert!(!marker.exists(), "no runtime process may start");
    let history = fs::read_to_string(mgr.store().history_path(&agent).unwrap()).unwrap();
    let held: Vec<&str> = history
        .lines()
        .filter(|l| l.contains("\"wake_held\""))
        .collect();
    assert_eq!(held.len(), 1, "{history}");
    assert!(held[0].contains("EXECUTION_NOT_CONFIGURED"), "{}", held[0]);
}

fn suspended_on_ask(
    fx: &WakeFixture,
    ask_id: &str,
    opened_at_ms: u64,
) -> crate::wake::SuspendedStateRecord {
    crate::wake::SuspendedStateRecord {
        version: 1,
        employee_id: fx.agent_b.clone(),
        session_id: "sess-b-1".into(),
        runtime_session_id: Some("rsid-b-1".into()),
        suspended_since: crate::credentials::rfc3339_now(),
        asks: vec![SuspendedAskEntry {
            ask_id: ask_id.into(),
            conversation_id: "dm-ab".into(),
            question_summary: "Which schema?".into(),
            waiting_for_member_id: Some(fx.agent_a.clone()),
            waiting_for_name: Some("Ada".into()),
            asked_by_subagent: false,
            opened_at_ms,
        }],
        reaped_background_tasks: Vec::new(),
        pending_resume_answers: Vec::new(),
        hold_reason: None,
        held_since_ms: None,
        updated_at: crate::credentials::rfc3339_now(),
    }
}

/// `TASK-333.39`: the owner's DM reaches an agent suspended on a required ask.
#[test]
fn owner_dm_reaches_agent_suspended_on_required_ask() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    mgr.store()
        .write_suspended_state(&suspended_on_ask(&fx, "ask-b-owner", now_ms()))
        .unwrap();
    let outcome = mgr.enqueue_wake(
        &fx.agent_b,
        PendingWakeItem {
            item_id: "owner-dm".into(),
            kind: WakeKind::DirectMessage,
            sender_id: fx.owner_id.clone(),
            sender_name: "Owner".into(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: true,
            conversation_id: Some("dm-ob".into()),
            audience: None,
            source_id: "msg-ob".into(),
            summary: "Stop and report status".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    assert_eq!(outcome, WakeOutcome::Started);
    assert!(wait_until(
        || !fx.recorded.turns.lock().unwrap().is_empty(),
        Duration::from_secs(3)
    ));
    assert!(fx.recorded.turns.lock().unwrap()[0].contains("Stop and report status"));
    mgr.stop_all("done");
}

/// `TASK-333.39`: an unanswered required ask times out and resumes its asker with `timed_out`.
#[test]
fn unanswered_required_ask_times_out_and_resumes_asker() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_manager(12, Duration::from_secs(3600), Duration::from_secs(2));
    let timeout_ms = crate::wake::REQUIRED_ASK_TIMEOUT.as_millis() as u64;
    mgr.store()
        .write_suspended_state(&suspended_on_ask(
            &fx,
            "ask-b-late",
            now_ms() - timeout_ms - 1,
        ))
        .unwrap();
    assert_eq!(mgr.process_due_wakes_for(&fx.agent_b), WakeOutcome::Started);
    assert!(wait_until(
        || !fx.recorded.turns.lock().unwrap().is_empty(),
        Duration::from_secs(3)
    ));
    let turn_text = fx.recorded.turns.lock().unwrap()[0].clone();
    assert!(turn_text.contains("timed_out"), "{turn_text}");
    assert!(turn_text.contains("ask-b-late"), "{turn_text}");
    assert_eq!(
        fx.recorded.resumes.lock().unwrap()[0].as_deref(),
        Some("rsid-b-1")
    );
    assert!(mgr
        .store()
        .read_suspended_state(&fx.agent_b)
        .unwrap()
        .is_none());
    mgr.stop_all("done");
}

#[test]
fn task_458_idle_agent_coalesces_rapid_task_review_and_dm_burst_into_one_turn() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_arc_manager_with_coalesce(Duration::from_millis(200));

    let r1 = mgr.on_task_assigned(
        &fx.agent_a,
        &fx.agent_b,
        "Grace",
        false,
        "T-A787",
        "Wire CodeGraph MCP",
    );
    let r2 = mgr.enqueue_wake(
        &fx.agent_a,
        PendingWakeItem {
            item_id: "rev-burst-1".into(),
            kind: WakeKind::ReviewRequested,
            sender_id: fx.agent_b.clone(),
            sender_name: "Grace".into(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: false,
            audience: None,
            conversation_id: None,
            source_id: "RV-A99".into(),
            summary: "Review requested on RV-A99".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    let r3 = mgr.enqueue_wake(
        &fx.agent_a,
        PendingWakeItem {
            item_id: "dm-burst-1".into(),
            kind: WakeKind::DirectMessage,
            sender_id: fx.agent_b.clone(),
            sender_name: "Grace".into(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: false,
            audience: None,
            conversation_id: Some("dm-ab".into()),
            source_id: "msg-burst-1".into(),
            summary: "Scope note for T-A787".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    for outcome in [r1, r2, r3] {
        assert_eq!(
            outcome,
            WakeOutcome::Queued {
                reason: WakeHoldReason::Coalescing
            }
        );
    }
    // Retry loop scans before the coalesce deadline must not fire early.
    assert_eq!(
        mgr.process_due_wakes_for(&fx.agent_a),
        WakeOutcome::Queued {
            reason: WakeHoldReason::Coalescing
        }
    );
    assert!(fx.recorded.turns.lock().unwrap().is_empty());

    assert!(wait_until(
        || !fx.recorded.turns.lock().unwrap().is_empty(),
        Duration::from_secs(3)
    ));
    std::thread::sleep(Duration::from_millis(250));
    let turns = fx.recorded.turns.lock().unwrap().clone();
    assert_eq!(
        turns.len(),
        1,
        "burst of 3 wakes must coalesce into 1 turn, got: {turns:#?}"
    );
    assert!(turns[0].contains("Wire CodeGraph MCP"), "{}", turns[0]);
    assert!(
        turns[0].contains("Review requested on RV-A99"),
        "{}",
        turns[0]
    );
    assert!(turns[0].contains("Scope note for T-A787"), "{}", turns[0]);
    mgr.stop_all("done");
}

#[test]
fn task_458_supervisor_recovery_wake_bypasses_burst_coalescing() {
    let fx = WakeFixture::new(LOOP_ECHO_SCRIPT);
    let mgr = fx.make_arc_manager_with_coalesce(Duration::from_secs(5));

    let dm = mgr.enqueue_wake(
        &fx.agent_a,
        PendingWakeItem {
            item_id: "dm-before-recovery".into(),
            kind: WakeKind::DirectMessage,
            sender_id: fx.agent_b.clone(),
            sender_name: "Grace".into(),
            sender_handle: None,
            sender_relation: None,
            sender_is_person: false,
            audience: None,
            conversation_id: Some("dm-ab".into()),
            source_id: "msg-rec-1".into(),
            summary: "Queued DM".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    assert_eq!(
        dm,
        WakeOutcome::Queued {
            reason: WakeHoldReason::Coalescing
        }
    );

    let recovery = mgr.enqueue_wake(
        &fx.agent_a,
        PendingWakeItem {
            item_id: "recovery-now".into(),
            kind: WakeKind::Recovery,
            sender_id: fx.owner_id.clone(),
            sender_name: "Office Supervisor".into(),
            sender_handle: None,
            sender_relation: Some("office_supervisor".into()),
            sender_is_person: true,
            audience: None,
            conversation_id: None,
            source_id: "rec-1".into(),
            summary: "Resume after restart".into(),
            attachment_ids: Vec::new(),
            enqueued_at_ms: now_ms(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        },
    );
    assert_eq!(recovery, WakeOutcome::Started);
    assert!(wait_until(
        || !fx.recorded.turns.lock().unwrap().is_empty(),
        Duration::from_secs(3)
    ));
    let turns = fx.recorded.turns.lock().unwrap().clone();
    assert_eq!(turns.len(), 1);
    assert!(turns[0].contains("Queued DM"), "{}", turns[0]);
    assert!(turns[0].contains("Resume after restart"), "{}", turns[0]);
    mgr.stop_all("done");
}
