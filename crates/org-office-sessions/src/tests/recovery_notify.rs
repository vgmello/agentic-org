//! Real-path tests for manager/lead notifications on fresh `recovery_required` transitions,
//! recipient fallback resolution, redaction, and `recovery_required_sessions_for` (`T-A417` Slice 2).

use std::io;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use org_office::rules::OrgCommand;
use org_office::{Office, TestOffice};
use org_proto::hiring::{AgentUpdate, AgentUpdateParams};
use org_proto::msg::{KIND_INFO, OFFICE_SENDER};
use org_proto::org::{
    MemberAddPersonParams, MemberRemoveParams, TeamCreateParams, TeamSetLeadParams,
};
use org_proto::{ErrorCode, Request};

use super::{hire_agent_with_runtime, new_uuid_v7};
use crate::credentials::{now_ms, rfc3339_now};
use crate::manager::{SessionManager, SessionManagerConfig};
use crate::recovery::{ActiveTurnRecord, ProcessExitOracle};
use crate::wake::{PendingWakeItem, PendingWakeQueueRecord, WakeKind};

struct AlwaysAliveOracle;
impl ProcessExitOracle for AlwaysAliveOracle {
    fn prove_exited(
        &self,
        _mark: &str,
        _pid: Option<u32>,
        _started_identity: Option<&str>,
        _boot: Option<&str>,
    ) -> io::Result<bool> {
        Ok(false)
    }
}

fn add_person(office: &Office, owner: &str, name: &str, team: &str) -> String {
    office
        .submit_org(
            owner,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: new_uuid_v7(),
                name: name.to_owned(),
                handle: Some(name.to_lowercase()),
                home_team_id: Some(team.to_owned()),
                contact: None,
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap()
}

fn set_team_lead(office: &Office, owner: &str, team_id: &str, lead: Option<String>) {
    let version = office
        .org_snapshot()
        .unwrap()
        .teams
        .into_iter()
        .find(|t| t.id == team_id)
        .unwrap()
        .version;
    office
        .submit_org(
            owner,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: new_uuid_v7(),
                team_id: team_id.to_owned(),
                expected_version: version,
                lead_member_id: lead,
            }),
        )
        .unwrap()
        .unwrap();
}

fn set_agent_reports_to(office: &Office, owner: &str, agent_id: &str, manager_id: Option<String>) {
    let rev = office
        .load_employee(agent_id)
        .unwrap()
        .unwrap()
        .meta
        .revision;
    let req = Request::new::<AgentUpdate>(
        1,
        &AgentUpdateParams {
            command_id: new_uuid_v7(),
            member_id: agent_id.to_owned(),
            expected_version: rev,
            name: None,
            role_id: None,
            clear_role_id: false,
            reports_to_member_id: manager_id.clone(),
            clear_reports_to: manager_id.is_none(),
            title: None,
            clear_title: false,
            focus: None,
            clear_focus: false,
            role_text: None,
            clear_role_text: false,
            title_in_team: None,
            clear_title_in_team: false,
            body: None,
        },
    )
    .unwrap();
    let resp = office.dispatch_hiring_rpc(Some(owner), &req).unwrap();
    assert!(
        matches!(resp.outcome, org_proto::Outcome::Result(_)),
        "agent update failed: {resp:?}"
    );
}

fn seed_active_turn(mgr: &SessionManager, emp_id: &str, recovery_required: bool) {
    mgr.store()
        .write_active_turn(&ActiveTurnRecord {
            version: 1,
            employee_id: emp_id.to_owned(),
            run_id: "run-1".into(),
            session_id: "sess-1".into(),
            runtime_session_id: None,
            mark: "mark-1".into(),
            pid: Some(99_999),
            pgid: None,
            started_identity: None,
            boot_identity: None,
            objective: "work".into(),
            attachment_ids: Vec::new(),
            accepted_commands: Vec::new(),
            resume_attempts: 0,
            consecutive_stalls: 0,
            stall_locked: false,
            recovery_required,
            recovery_reason: None,
            wakes: Vec::new(),
            active: true,
            updated_at: rfc3339_now(),
        })
        .unwrap();
}

fn seed_pending_wakes(mgr: &SessionManager, emp_id: &str, count: usize) {
    let mut rec = PendingWakeQueueRecord::empty(emp_id);
    rec.items = (0..count)
        .map(|i| PendingWakeItem {
            item_id: format!("w-{i}"),
            kind: WakeKind::DirectMessage,
            sender_id: "sender-1".into(),
            sender_name: "Sender".into(),
            sender_handle: Some("sender".into()),
            sender_relation: None,
            sender_is_person: true,
            audience: None,
            conversation_id: None,
            source_id: format!("msg-{i}"),
            summary: "ping".into(),
            enqueued_at_ms: 1_700_000_000_000 + i as u64,
            attachment_ids: Vec::new(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        })
        .collect();
    rec.updated_at = rfc3339_now();
    mgr.store().write_pending_wakes(&rec).unwrap();
}

fn office_dms_for(office: &Office, member_id: &str) -> Vec<(String, String)> {
    let page = office
        .mailbox_list_headers(
            Some(member_id),
            None,
            Some(OFFICE_SENDER),
            None,
            false,
            true,
            None,
            50,
        )
        .unwrap();
    page.headers
        .into_iter()
        .map(|h| {
            let full = office.mailbox_get(&h.id).unwrap().unwrap();
            assert_eq!(full.message.header.from_member_id, OFFICE_SENDER);
            assert_eq!(full.message.header.kind, KIND_INFO);
            (
                full.message.header.subject.unwrap_or_default(),
                full.message.body,
            )
        })
        .collect()
}

#[test]
fn fresh_recovery_required_notifies_manager_once_and_deduplicates_restarts_and_repersists() {
    let _ = org_platform::process::harden_self();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root = office.org_snapshot().unwrap().teams[0].id.clone();
    let core = office
        .submit_org(
            &owner,
            OrgCommand::TeamCreate(TeamCreateParams {
                command_id: new_uuid_v7(),
                slug: None,
                name: "Core".into(),
                owner_team_id: Some(root.clone()),
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let lead = add_person(&office, &owner, "Lena", &core);
    let manager = add_person(&office, &owner, "Mona", &root);
    set_team_lead(&office, &owner, &core, Some(lead.clone()));

    let (ada_id, _) = hire_agent_with_runtime(
        &office,
        &owner,
        &core,
        "anthropic",
        "claude-code",
        "ada",
        "claude-sonnet-4-6",
    );
    set_agent_reports_to(&office, &owner, &ada_id, Some(manager.clone()));

    let tmp = tempfile::tempdir().unwrap();
    let mgr = Arc::new(SessionManager::new(
        Arc::clone(&office),
        SessionManagerConfig::production(tmp.path().join("office.sock")),
    ));
    SessionManager::attach_self(&mgr);

    seed_active_turn(&mgr, &ada_id, false);
    seed_pending_wakes(&mgr, &ada_id, 2);

    // Restart #1: unproven exit transitions false -> true and sends one DM to immediate manager.
    let report1 = mgr.recover_on_startup_with(&AlwaysAliveOracle).unwrap();
    assert_eq!(report1.newly_recovery_required.len(), 1);
    let mona_dms = office_dms_for(&office, &manager);
    assert_eq!(mona_dms.len(), 1, "immediate manager must get exactly 1 DM");
    assert!(office_dms_for(&office, &lead).is_empty());
    assert!(office_dms_for(&office, &owner).is_empty());
    assert!(office_dms_for(&office, &ada_id).is_empty());
    let (subject, body) = &mona_dms[0];
    assert!(subject.contains("@ada"), "subject: {subject}");
    assert!(body.contains("@ada"), "body: {body}");
    assert!(body.contains("Pending wakes: 2"), "body: {body}");
    assert!(
        body.contains("agentic-org agent clear-stall --member @ada"),
        "body: {body}"
    );

    // Restart #2: already recovery_required -> MUST NOT re-spam.
    let report2 = mgr.recover_on_startup_with(&AlwaysAliveOracle).unwrap();
    assert!(report2.newly_recovery_required.is_empty());
    assert_eq!(office_dms_for(&office, &manager).len(), 1);

    // Repeated persist_and_notify_recovery_required -> MUST NOT re-spam.
    mgr.persist_and_notify_recovery_required(
        &ada_id,
        Some("run-1"),
        Some("sess-1"),
        None,
        Some("repeated persist"),
        false,
    );
    assert_eq!(office_dms_for(&office, &manager).len(), 1);
    // Person managers never get an agent pending-wake queue file.
    assert!(mgr.store().read_pending_wakes(&manager).unwrap().is_none());

    // Clear recovery lock, then re-enter recovery_required with a secret/path in reason -> sends 1 fresh redacted DM.
    mgr.clear_stall_lock(&owner, &ada_id).unwrap();
    let secret = "sk-ant-secretvalue1234567890";
    let durable_leak = format!(
        "crashed at {} with token {secret}",
        office.durable_root().display()
    );
    mgr.persist_and_notify_recovery_required(
        &ada_id,
        Some("run-2"),
        Some("sess-2"),
        None,
        Some(&durable_leak),
        false,
    );
    let mona_dms_after = office_dms_for(&office, &manager);
    assert_eq!(mona_dms_after.len(), 2);
    // `mailbox_list_headers` returns newest first.
    let latest_body = &mona_dms_after[0].1;
    assert!(
        !latest_body.contains(secret),
        "secret leaked: {latest_body}"
    );
    assert!(
        !latest_body.contains(&office.durable_root().display().to_string()),
        "durable_root leaked: {latest_body}"
    );
    assert!(latest_body.contains("[REDACTED]"), "body: {latest_body}");
}

#[test]
fn recipient_fallback_resolves_team_lead_then_owner_and_skips_inactive_and_self() {
    let _ = org_platform::process::harden_self();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root = office.org_snapshot().unwrap().teams[0].id.clone();
    let core = office
        .submit_org(
            &owner,
            OrgCommand::TeamCreate(TeamCreateParams {
                command_id: new_uuid_v7(),
                slug: None,
                name: "Core".into(),
                owner_team_id: Some(root.clone()),
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let lead = add_person(&office, &owner, "Lena", &core);
    let inactive_mgr = add_person(&office, &owner, "Mona", &root);
    set_team_lead(&office, &owner, &core, Some(lead.clone()));

    let (ada_id, _) = hire_agent_with_runtime(
        &office,
        &owner,
        &core,
        "anthropic",
        "claude-code",
        "ada",
        "claude-sonnet-4-6",
    );

    // Deactivate Mona while she has no direct reports, then prove resolver skips an inactive
    // `reports_to_employee_id` and falls back to home team lead Lena.
    let mona_ver = office
        .load_employee(&inactive_mgr)
        .unwrap()
        .unwrap()
        .meta
        .revision;
    office
        .submit_org(
            &owner,
            OrgCommand::MemberRemove(MemberRemoveParams {
                command_id: new_uuid_v7(),
                member_id: inactive_mgr.clone(),
                expected_version: mona_ver,
            }),
        )
        .unwrap()
        .unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let mgr = Arc::new(SessionManager::new(
        Arc::clone(&office),
        SessionManagerConfig::production(tmp.path().join("office.sock")),
    ));
    SessionManager::attach_self(&mgr);

    let mona_emp_id = office.load_employee(&inactive_mgr).unwrap().unwrap().id;
    let mut stale_ada = office.load_employee(&ada_id).unwrap().unwrap();
    stale_ada.reports_to_employee_id = Some(mona_emp_id);
    let snap = office.org_snapshot().unwrap();
    let resolved = mgr
        .resolve_recovery_recipient(&stale_ada, Some(&snap))
        .expect("inactive reports_to must fall back to active home team lead");
    assert_eq!(resolved.id.as_str(), lead);

    // Real-path: find an agent with `reports_to_employee_id == None` (the built-in Chief of Staff
    // on `root`), assign a team lead on `root`, and verify DM falls back to that team lead.
    let no_mgr_agent_id = office
        .org_snapshot()
        .unwrap()
        .members
        .into_iter()
        .find(|m| {
            m.kind == org_proto::MemberKind::Agent
                && office
                    .load_employee(&m.id)
                    .ok()
                    .flatten()
                    .is_some_and(|e| e.reports_to_employee_id.is_none())
        })
        .expect("built-in agent with no reports_to")
        .id;
    let root_lead = add_person(&office, &owner, "RootLead", &root);
    set_team_lead(&office, &owner, &root, Some(root_lead.clone()));

    mgr.persist_and_notify_recovery_required(
        &no_mgr_agent_id,
        None,
        None,
        None,
        Some("absent manager fallback"),
        false,
    );
    assert!(office_dms_for(&office, &inactive_mgr).is_empty());
    assert_eq!(office_dms_for(&office, &root_lead).len(), 1);
    assert!(office_dms_for(&office, &owner).is_empty());

    // Now make that agent the lead of its own home team (self!) -> must skip self and notify owner.
    mgr.clear_stall_lock(&owner, &no_mgr_agent_id).unwrap();
    set_team_lead(&office, &owner, &root, Some(no_mgr_agent_id.clone()));

    mgr.persist_and_notify_recovery_required(
        &no_mgr_agent_id,
        None,
        None,
        None,
        Some("self-lead owner fallback"),
        false,
    );
    assert!(office_dms_for(&office, &no_mgr_agent_id).is_empty());
    assert_eq!(office_dms_for(&office, &root_lead).len(), 1);
    assert_eq!(office_dms_for(&office, &owner).len(), 1);
}

#[test]
fn recovery_required_sessions_snapshot_enforces_owner_only_and_clears_after_clear_stall() {
    let _ = org_platform::process::harden_self();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root = office.org_snapshot().unwrap().teams[0].id.clone();
    let person = add_person(&office, &owner, "Pat", &root);
    let (ada_id, _) = hire_agent_with_runtime(
        &office,
        &owner,
        &root,
        "anthropic",
        "claude-code",
        "ada",
        "claude-sonnet-4-6",
    );

    let tmp = tempfile::tempdir().unwrap();
    let mgr = Arc::new(SessionManager::new(
        Arc::clone(&office),
        SessionManagerConfig::production(tmp.path().join("office.sock")),
    ));
    SessionManager::attach_self(&mgr);

    assert_eq!(
        mgr.recovery_required_sessions_for(&person)
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized
    );
    assert_eq!(
        mgr.recovery_required_sessions_for(&ada_id)
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized
    );
    assert!(mgr
        .recovery_required_sessions_for(&owner)
        .unwrap()
        .is_empty());

    seed_pending_wakes(&mgr, &ada_id, 3);
    mgr.persist_and_notify_recovery_required(
        &ada_id,
        Some("run-9"),
        Some("sess-9"),
        None,
        Some("failed with token sk-proj-topsecret987654321"),
        false,
    );
    let stuck = mgr.recovery_required_sessions_for(&owner).unwrap();
    assert_eq!(stuck.len(), 1);
    assert_eq!(stuck[0].employee_id, ada_id);
    assert_eq!(stuck[0].pending_wake_count, 3);
    let reason = stuck[0].reason.as_deref().unwrap();
    assert!(!reason.contains("sk-proj-topsecret987654321"));
    assert!(reason.contains("[REDACTED]"));

    mgr.clear_stall_lock(&owner, &ada_id).unwrap();
    assert!(mgr
        .recovery_required_sessions_for(&owner)
        .unwrap()
        .is_empty());
}

struct AlwaysExitedOracle;
impl ProcessExitOracle for AlwaysExitedOracle {
    fn prove_exited(
        &self,
        _mark: &str,
        _pid: Option<u32>,
        _started_identity: Option<&str>,
        _boot: Option<&str>,
    ) -> io::Result<bool> {
        Ok(true)
    }
}

#[test]
fn agent_manager_receives_dm_and_durable_wake_without_premature_startup_spawn() {
    let _ = org_platform::process::harden_self();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root = office.org_snapshot().unwrap().teams[0].id.clone();

    let (lead_agent_id, _) = hire_agent_with_runtime(
        &office,
        &owner,
        &root,
        "anthropic",
        "claude-code",
        "ui-lead",
        "claude-sonnet-4-6",
    );
    let (worker_id, _) = hire_agent_with_runtime(
        &office,
        &owner,
        &root,
        "anthropic",
        "claude-code",
        "ui-eng",
        "claude-sonnet-4-6",
    );
    set_agent_reports_to(&office, &owner, &worker_id, Some(lead_agent_id.clone()));

    let tmp = tempfile::tempdir().unwrap();
    let mgr = Arc::new(SessionManager::new(
        Arc::clone(&office),
        SessionManagerConfig::production(tmp.path().join("office.sock")),
    ));
    SessionManager::attach_self(&mgr);

    seed_active_turn(&mgr, &worker_id, false);
    seed_pending_wakes(&mgr, &worker_id, 2);

    // Startup recovery notifies the agent manager via DM + durable wake item without spawning prematurely.
    let report = mgr.recover_on_startup_with(&AlwaysAliveOracle).unwrap();
    assert_eq!(report.newly_recovery_required.len(), 1);

    let dm_headers = office
        .mailbox_list_headers(
            Some(&lead_agent_id),
            None,
            Some(OFFICE_SENDER),
            None,
            false,
            true,
            None,
            50,
        )
        .unwrap()
        .headers;
    assert_eq!(dm_headers.len(), 1, "agent manager must receive 1 DM");
    let dm_id = dm_headers[0].id.clone();
    let full = office.mailbox_get(&dm_id).unwrap().unwrap();
    assert!(full.message.body.contains("@ui-eng"));
    assert!(full
        .message
        .body
        .contains("agentic-org agent clear-stall --member @ui-eng"));

    // Durable wake item references the committed DM and updates waiting_messages.
    let wakes = mgr
        .store()
        .read_pending_wakes(&lead_agent_id)
        .unwrap()
        .expect("agent manager must have persisted pending-wakes.v1.json");
    assert_eq!(wakes.items.len(), 1);
    let wake = &wakes.items[0];
    assert_eq!(wake.kind, WakeKind::DirectMessage);
    assert_eq!(wake.source_id, dm_id);
    assert_eq!(wake.sender_id, OFFICE_SENDER);
    assert_eq!(wake.sender_relation.as_deref(), Some("office_supervisor"));
    assert!(wake.summary.contains("@ui-eng"));
    assert!(wake
        .summary
        .contains("agentic-org agent clear-stall --member @ui-eng"));
    assert_eq!(
        mgr.waiting_messages_counter(&lead_agent_id)
            .load(Ordering::Acquire),
        1
    );
    // No premature session spawned during startup recovery.
    assert!(
        !mgr.registry
            .lock()
            .unwrap()
            .live
            .contains_key(&lead_agent_id),
        "startup recovery must not spawn agent manager before socket is live"
    );

    // Second restart must not duplicate the DM or wake item.
    let report2 = mgr.recover_on_startup_with(&AlwaysAliveOracle).unwrap();
    assert!(report2.newly_recovery_required.is_empty());
    assert_eq!(office_dms_for(&office, &lead_agent_id).len(), 1);
    assert_eq!(
        mgr.store()
            .read_pending_wakes(&lead_agent_id)
            .unwrap()
            .unwrap()
            .items
            .len(),
        1
    );
}

#[test]
fn requeue_after_recovery_refusal_refreshes_updated_at_and_notifies_agent_manager() {
    let _ = org_platform::process::harden_self();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root = office.org_snapshot().unwrap().teams[0].id.clone();

    let (lead_agent_id, _) = hire_agent_with_runtime(
        &office,
        &owner,
        &root,
        "anthropic",
        "claude-code",
        "lead-eng",
        "claude-sonnet-4-6",
    );
    let (worker_id, _) = hire_agent_with_runtime(
        &office,
        &owner,
        &root,
        "anthropic",
        "claude-code",
        "worker-eng",
        "claude-sonnet-4-6",
    );
    set_agent_reports_to(&office, &owner, &worker_id, Some(lead_agent_id.clone()));

    let tmp = tempfile::tempdir().unwrap();
    let mgr = Arc::new(SessionManager::new(
        Arc::clone(&office),
        SessionManagerConfig::production(tmp.path().join("office.sock")),
    ));
    SessionManager::attach_self(&mgr);

    let stale_ts = "2020-01-01T00:00:00Z".to_owned();
    let interrupted_wake = PendingWakeItem {
        item_id: "dm-loop-1".into(),
        kind: WakeKind::DirectMessage,
        sender_id: owner.clone(),
        sender_name: "Owner".into(),
        sender_handle: Some("owner".into()),
        sender_relation: Some("owner".into()),
        sender_is_person: true,
        audience: None,
        conversation_id: None,
        source_id: "dm-loop-1".into(),
        summary: "fix bug".into(),
        enqueued_at_ms: now_ms(),
        attachment_ids: Vec::new(),
        session_affinity: None,
        model_override: None,
        effort_override: None,
    };
    let mut queue = PendingWakeQueueRecord::empty(&worker_id);
    queue.interrupted_item_ids = vec!["dm-loop-1".into()];
    queue.interrupted_at_ms = Some(now_ms());
    queue.updated_at = stale_ts.clone();
    mgr.store().write_pending_wakes(&queue).unwrap();

    mgr.store()
        .write_active_turn(&ActiveTurnRecord {
            version: 1,
            employee_id: worker_id.clone(),
            run_id: "run-loop".into(),
            session_id: "sess-loop".into(),
            runtime_session_id: None,
            mark: "mark-loop".into(),
            pid: Some(42_000),
            pgid: None,
            started_identity: None,
            boot_identity: None,
            objective: "work".into(),
            attachment_ids: Vec::new(),
            accepted_commands: Vec::new(),
            resume_attempts: 0,
            consecutive_stalls: 0,
            stall_locked: false,
            recovery_required: false,
            recovery_reason: None,
            wakes: vec![interrupted_wake],
            active: false,
            updated_at: stale_ts.clone(),
        })
        .unwrap();

    // Proven exit triggers `requeue_after_recovery`, which detects the second restart interruption
    // of `dm-loop-1`, flips `recovery_required = true`, refreshes `updated_at`, and notifies the manager.
    mgr.recover_on_startup_with(&AlwaysExitedOracle).unwrap();
    let persisted = mgr.store().read_active_turn(&worker_id).unwrap().unwrap();
    assert!(persisted.recovery_required);
    assert_ne!(
        persisted.updated_at, stale_ts,
        "requeue_after_recovery must refresh updated_at when entering recovery_required"
    );
    assert_eq!(office_dms_for(&office, &lead_agent_id).len(), 1);
    assert_eq!(
        mgr.store()
            .read_pending_wakes(&lead_agent_id)
            .unwrap()
            .unwrap()
            .items
            .len(),
        1
    );
}
