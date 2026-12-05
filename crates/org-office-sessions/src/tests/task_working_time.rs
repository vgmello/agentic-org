//! Regression tests for task working time (`working_ms`, `TASK-415`):
//! - durable `TaskTimeStore` accumulation, restart survival, concurrency, and fail-closed version checks;
//! - zero runs, active running turns, completed runs, multi-agent accumulation, and restart durability;
//! - mid-turn `bind_turn_task` (idempotent same-task, flush on switch, skip private Chief of Staff partitions);
//! - reader authorization (owner, active person, assignee, cross-team peer without session leak, unauthorized caller refused).

use std::sync::mpsc;

use org_office::rules::OrgCommand;
use org_proto::org::{MemberAddPersonParams, MemberRemoveParams, TeamCreateParams};
use org_proto::tasks::TaskRunState;

use super::*;

#[test]
fn task_time_store_persists_accumulates_rejects_bad_version_and_handles_concurrency() {
    let dir = tempfile::tempdir().unwrap();
    let store = SessionStore::new(dir.path(), "office-1");

    // Zero runs -> 0 ms.
    assert_eq!(store.completed_task_working_ms("T-A1"), 0);
    assert_eq!(store.record_task_working_ms("T-A1", 0).unwrap(), 0);
    assert!(
        !store.task_working_time_path().exists(),
        "zero-ms recording should not write an unnecessary file"
    );

    // Accumulates completed runs cleanly across distinct tasks with zero cross-task bleed.
    assert_eq!(store.record_task_working_ms("T-A1", 1_500).unwrap(), 1_500);
    assert_eq!(store.record_task_working_ms("T-A1", 2_500).unwrap(), 4_000);
    assert_eq!(store.record_task_working_ms("T-A2", 750).unwrap(), 750);
    assert_eq!(store.completed_task_working_ms("T-A1"), 4_000);
    assert_eq!(store.completed_task_working_ms("T-A2"), 750);
    assert_eq!(store.completed_task_working_ms("T-A99"), 0);

    // Invalid task keys fail closed with InvalidInput.
    for bad in ["", "   ", " T-A1", "T-A1\n", &"x".repeat(129)] {
        let err = store.record_task_working_ms(bad, 100).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "bad key: {bad:?}");
    }

    // Survives restart (fresh SessionStore reading same durable directory).
    let reloaded = SessionStore::new(dir.path(), "office-1");
    assert_eq!(reloaded.completed_task_working_ms("T-A1"), 4_000);
    assert_eq!(reloaded.completed_task_working_ms("T-A2"), 750);
    let on_disk = reloaded.read_task_working_times().unwrap();
    assert_eq!(on_disk.get("T-A1"), Some(&4_000));
    assert_eq!(on_disk.get("T-A2"), Some(&750));

    // Concurrent updates across 8 threads never lose updates in memory or on disk.
    let shared = Arc::new(reloaded);
    let mut handles = Vec::new();
    for _ in 0..8 {
        let s = Arc::clone(&shared);
        handles.push(std::thread::spawn(move || {
            for _ in 0..5 {
                s.record_task_working_ms("T-A3", 100).unwrap();
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(shared.completed_task_working_ms("T-A3"), 4_000);
    let after_concurrent = SessionStore::new(dir.path(), "office-1");
    assert_eq!(after_concurrent.completed_task_working_ms("T-A3"), 4_000);

    // Rule 7 exact-match version check: unsupported version fails closed on both read and write.
    let bad_dir = tempfile::tempdir().unwrap();
    let bad_store = SessionStore::new(bad_dir.path(), "office-1");
    fs::create_dir_all(bad_store.task_working_time_path().parent().unwrap()).unwrap();
    fs::write(
        bad_store.task_working_time_path(),
        br#"{"version": 2, "tasks": {"T-A1": 999}}"#,
    )
    .unwrap();
    let err = bad_store.read_task_working_times().unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    let bad_loaded = SessionStore::new(bad_dir.path(), "office-1");
    assert_eq!(
        bad_loaded.completed_task_working_ms("T-A1"),
        0,
        "unsupported store version must not trust on-disk totals"
    );
    let write_err = bad_loaded.record_task_working_ms("T-A1", 50).unwrap_err();
    assert_eq!(write_err.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn working_ms_aggregates_zero_active_completed_restart_and_reader_authorization() {
    let _ = org_platform::process::harden_self();
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner_id = office.owner_member_id().to_owned();
    let root_team_id = office.org_snapshot().unwrap().teams[0].id.clone();

    // Create a second team so we prove cross-team active readers see task working_ms while
    // never gaining access to private session blockers.
    let team_b_id = office
        .submit_org(
            &owner_id,
            OrgCommand::TeamCreate(TeamCreateParams {
                command_id: new_uuid_v7(),
                name: "Platform".into(),
                owner_team_id: Some(root_team_id.clone()),
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();

    // Active person reader + deactivated person (unauthorized reader).
    let active_person_id = office
        .submit_org(
            &owner_id,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: new_uuid_v7(),
                name: "Carol Person".into(),
                handle: Some("carol".into()),
                contact: None,
                home_team_id: Some(team_b_id.clone()),
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let inactive_person_id = office
        .submit_org(
            &owner_id,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: new_uuid_v7(),
                name: "Former Member".into(),
                handle: Some("former".into()),
                contact: None,
                home_team_id: Some(root_team_id.clone()),
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let inactive_version = office
        .org_snapshot()
        .unwrap()
        .members
        .into_iter()
        .find(|m| m.id == inactive_person_id)
        .unwrap()
        .version;
    office
        .submit_org(
            &owner_id,
            OrgCommand::MemberRemove(MemberRemoveParams {
                command_id: new_uuid_v7(),
                member_id: inactive_person_id.clone(),
                expected_version: inactive_version,
            }),
        )
        .unwrap()
        .unwrap();

    let (emp_id, _) = hire_agent_with_runtime(
        &office,
        &owner_id,
        &root_team_id,
        "anthropic",
        "claude",
        "ada-work",
        "claude-sonnet-4-6",
    );
    let (peer_id, _) = hire_agent_with_runtime(
        &office,
        &owner_id,
        &team_b_id,
        "anthropic",
        "claude",
        "bob-cross-team",
        "claude-sonnet-4-6",
    );

    let bin_dir = tempfile::tempdir().unwrap();
    let sock_dir = tempfile::tempdir().unwrap();
    let fake_claude = write_fake_cli(
        bin_dir.path(),
        "claude",
        r#"#!/bin/sh
read init_line
echo '{"type":"control_response","response":{"subtype":"success","request_id":"host-1","response":{"agents":["ada-work"],"current_permission_mode":"default","pid":1240,"version":"2.1.311"}}}'
read user_line
echo '{"type":"system","subtype":"init","session_id":"00000000-0000-0000-0000-000000000014","permissionMode":"default"}'
echo '{"type":"control_request","request_id":"apr-work-1","request":{"subtype":"can_use_tool","tool_name":"mystery_tool","input":{}}}'
read d1
sleep 0.1
echo '{"type":"result","subtype":"success","is_error":false,"result":"done"}'
read never
"#,
    );
    let mut registry = RuntimeRegistry::production();
    registry.register(
        Arc::new(org_agent_runtime_claude::ClaudeRuntime::new()),
        Some(fake_claude),
    );
    let mut cfg = SessionManagerConfig::production(sock_dir.path().join("office.sock"));
    cfg.runtimes = registry.clone();
    cfg.helper_dir = Some(bin_dir.path().to_path_buf());
    let manager = Arc::new(SessionManager::new(Arc::clone(&office), cfg));
    SessionManager::attach_self(&manager);

    // 1. Zero runs: authorized readers see Some(0); unauthorized/inactive callers fail closed.
    let stranger_id = new_uuid_v7();
    assert_eq!(manager.task_working_ms(&owner_id, "T-A1"), Some(0));
    assert_eq!(manager.task_working_ms(&active_person_id, "T-A1"), Some(0));
    assert_eq!(manager.task_working_ms(&emp_id, "T-A1"), Some(0));
    assert_eq!(manager.task_working_ms(&peer_id, "T-A1"), Some(0));
    assert_eq!(manager.task_working_ms(&inactive_person_id, "T-A1"), None);
    assert_eq!(manager.task_working_ms(&stranger_id, "T-A1"), None);

    // Seed a prior completed run of 5_000 ms on T-A1 before starting an active turn.
    manager
        .store()
        .record_task_working_ms("T-A1", 5_000)
        .unwrap();
    assert_eq!(manager.task_working_ms(&owner_id, "T-A1"), Some(5_000));
    assert_eq!(manager.task_working_ms(&peer_id, "T-A2"), Some(0));

    // 2. Active run: working_ms = completed (5_000) + live elapsed (> 0), grows while active.
    let _ = manager.on_task_assigned(&emp_id, &owner_id, "Owner", true, "T-A1", "Track time");
    let wait_deadline = Instant::now() + Duration::from_secs(6);
    while manager.pending_approvals_for(&owner_id).unwrap().is_empty()
        && Instant::now() < wait_deadline
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(manager.pending_approvals_for(&owner_id).unwrap().len(), 1);
    std::thread::sleep(Duration::from_millis(30));

    let sample_rows = |caller: &str| {
        let mut rows = vec![task_row("T-A1", &emp_id), task_row("T-A2", &emp_id)];
        manager.annotate_task_runs(caller, &mut rows);
        rows
    };

    let owner_rows = sample_rows(&owner_id);
    let live_t1 = owner_rows[0]
        .working_ms
        .expect("owner must see working_ms on active task");
    assert!(
        live_t1 > 5_000,
        "active turn elapsed time must add on top of completed 5_000ms, got {live_t1}"
    );
    assert_eq!(
        owner_rows[0].run.as_ref().unwrap().blocker_kind.as_deref(),
        Some("approval")
    );
    assert_eq!(
        owner_rows[1].working_ms,
        Some(0),
        "other tasks with zero runs must stay at 0ms"
    );

    // Cross-team peer agent sees working_ms, but NEVER sees the assignee's private blocker_kind.
    let peer_rows = sample_rows(&peer_id);
    let peer_live = peer_rows[0]
        .working_ms
        .expect("cross-team active peer must see task working_ms");
    assert!(peer_live >= live_t1);
    assert_eq!(
        peer_rows[0].run.as_ref().unwrap().state,
        TaskRunState::Blocked
    );
    assert_eq!(peer_rows[0].run.as_ref().unwrap().blocker_kind, None);

    // Active person sees working_ms.
    let person_rows = sample_rows(&active_person_id);
    assert!(person_rows[0].working_ms.unwrap() >= live_t1);

    // Inactive/deactivated person and unknown stranger fail closed (no working_ms).
    assert_eq!(sample_rows(&inactive_person_id)[0].working_ms, None);
    assert_eq!(sample_rows(&stranger_id)[0].working_ms, None);

    std::thread::sleep(Duration::from_millis(30));
    let live_t2 = manager.task_working_ms(&peer_id, "T-A1").unwrap();
    assert!(
        live_t2 > live_t1,
        "working_ms must advance while turn is active: {live_t1} -> {live_t2}"
    );

    // 3. Turn completion: working_ms persists completed duration after turn ends.
    manager
        .decide_approval(&owner_id, &emp_id, "apr-work-1", "allow_once", None)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(6);
    while manager.task_run(&owner_id, &emp_id, "T-A1").is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(manager.task_run(&owner_id, &emp_id, "T-A1").is_none());

    let after_complete = manager.task_working_ms(&owner_id, "T-A1").unwrap();
    assert!(
        after_complete >= live_t2,
        "completed turn duration must persist: expected >= {live_t2}, got {after_complete}"
    );
    let completed_rows = sample_rows(&peer_id);
    assert_eq!(completed_rows[0].run, None);
    assert_eq!(completed_rows[0].working_ms, Some(after_complete));
    assert_eq!(completed_rows[1].working_ms, Some(0));

    // 4. Restart durability: a fresh SessionManager on the same Office retains persisted totals.
    manager.stop_all("restart test");
    let mut cfg2 = SessionManagerConfig::production(sock_dir.path().join("office2.sock"));
    cfg2.runtimes = registry;
    cfg2.helper_dir = Some(bin_dir.path().to_path_buf());
    let restarted = SessionManager::new(Arc::clone(&office), cfg2);
    assert_eq!(
        restarted.task_working_ms(&owner_id, "T-A1"),
        Some(after_complete)
    );
    assert_eq!(restarted.task_working_ms(&peer_id, "T-A2"), Some(0));
}

#[test]
fn mid_turn_bind_preserves_same_task_flushes_on_switch_and_skips_private_partition() {
    let office: Arc<Office> = Arc::new(Office::for_test(TestOffice::default()));
    let owner_id = office.owner_member_id().to_owned();
    let sock_dir = tempfile::tempdir().unwrap();
    let cfg = SessionManagerConfig::production(sock_dir.path().join("office.sock"));
    let manager = SessionManager::new(Arc::clone(&office), cfg);

    let insert_live = |emp_id: &str,
                       started: Option<Instant>,
                       serving: Option<&str>,
                       partition: Option<crate::partition::PartitionKey>| {
        let (tx, _rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(crate::pump::SessionRuntimeState {
            employee_id: emp_id.to_owned(),
            office_id: office.info().office_id.clone(),
            state: SessionState::Running,
            run_id: Some("run-1".into()),
            session_id: Some("sess-1".into()),
            runtime_id: Some("claude".into()),
            runtime_session_id: None,
            private_home: sock_dir.path().display().to_string(),
            workspace_spec: sock_dir.path().display().to_string(),
            permission_preset: "safe_ask".into(),
            sandbox_enabled: true,
            allow_host_auth: false,
            spec_hash: "h".into(),
            watchdog: StallWatchdog::new(Duration::from_secs(60), Instant::now()),
            recovery_required: false,
            last_reply: None,
            last_error: None,
            backgrounds: BackgroundRegistry::new(),
            pending_approvals: Vec::new(),
            policy: org_agent_runtime::PermissionPolicy {
                version: 1,
                allow: Vec::new(),
                deny: Vec::new(),
            },
            preset: PermissionPreset::SafeAsk,
            allowed_tools: None,
            writable_roots: Vec::new(),
            suspended_on_asks: Vec::new(),
            waiting_for_member_id: None,
            waiting_for_name: None,
            suspended_since: None,
            pending_wake_count: 0,
            pending_wake_reason: None,
            queued_turns: 0,
            activity: Default::default(),
            serving_task: serving.map(str::to_owned),
            serving_task_started_at: started,
        }));
        let handle = crate::manager::LiveSessionHandle {
            state,
            tx,
            thread: None,
            connection_id: None,
            auth_mode: None,
            route_digest: String::new(),
            oauth_expires_at_ms: None,
            workspace: None,
            active_permit: Arc::new(Mutex::new(None)),
            supports_mid_turn: false,
            sandbox_plan: crate::manager::SandboxPlan::unsandboxed(),
            partition,
            active_model: None,
            active_effort: None,
            pinned_override: Default::default(),
        };
        manager
            .registry
            .lock()
            .unwrap()
            .live
            .insert(emp_id.to_owned(), handle);
    };

    // Normal agent already serving T-A1 for 500ms.
    let t_start = Instant::now() - Duration::from_millis(500);
    insert_live("emp-normal", Some(t_start), Some("T-A1"), None);

    // Re-binding the SAME task (e.g., commenting mid-turn) must NOT reset the timer.
    manager.bind_turn_task("emp-normal", "T-A1");
    let after_rebind = manager.task_working_ms(&owner_id, "T-A1").unwrap();
    assert!(
        after_rebind >= 500,
        "re-binding same task must preserve prior elapsed time, got {after_rebind}"
    );
    assert_eq!(manager.store().completed_task_working_ms("T-A1"), 0);

    // Switching to T-A2 flushes T-A1's elapsed ms into the durable store and starts T-A2.
    manager.bind_turn_task("emp-normal", "T-A2");
    let flushed_a1 = manager.store().completed_task_working_ms("T-A1");
    assert!(
        flushed_a1 >= 500,
        "switching tasks must flush previous task elapsed ms, got {flushed_a1}"
    );
    assert_eq!(manager.task_working_ms(&owner_id, "T-A1"), Some(flushed_a1));

    // A private Chief of Staff caller partition must NEVER expose or bind task working time.
    insert_live(
        "emp-tess",
        Some(t_start),
        Some("T-PRIVATE"),
        Some(crate::partition::PartitionKey::tess_ask(&owner_id)),
    );
    manager.bind_turn_task("emp-tess", "T-PRIVATE-2");
    assert_eq!(manager.task_working_ms(&owner_id, "T-PRIVATE"), Some(0));
    assert_eq!(manager.task_working_ms(&owner_id, "T-PRIVATE-2"), Some(0));
    assert_eq!(manager.store().completed_task_working_ms("T-PRIVATE"), 0);
}

fn task_row(key: &str, assignee: &str) -> org_proto::tasks::TaskView {
    serde_json::from_value(serde_json::json!({
        "id": key, "office_code": "A", "number": 1, "key": key, "revision": 1, "team_id": "t",
        "type": "task", "title": key, "status": "in_progress", "assignee_id": assignee,
        "priority": "normal", "labels": [], "reference_files": [], "modified_files": [],
        "depends_on": [], "dependents": [], "checklist_total": 0, "checklist_done": 0,
        "comment_count": 0, "watcher_count": 0, "created_by_kind": "employee",
        "updated_by_kind": "employee"
    }))
    .unwrap()
}
