use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use org_office::rules::OrgCommand;
use org_office::{Office, TestOffice};
use org_office_sessions::{
    ActiveTurnRecord, PendingWakeItem, PendingWakeQueueRecord, ProcessExitOracle, RuntimeRegistry,
    SessionManager, SessionManagerConfig, WakeKind,
};
use org_proto::hiring::{
    AgentSetStatus, AgentSetStatusParams, HireProposalWire, HrHire, HrHireParams,
    ProviderConnectionCreate, ProviderConnectionCreateParams,
};
use org_proto::inbox::{
    Action, InboxClears, InboxKind, InboxListParams, InboxState, Open, OpenTarget,
};
use org_proto::org::{MemberAddPersonParams, TeamCreateParams};
use org_proto::providers::{
    DiscoveredModelEntitlement, DiscoveredModelInput, ProviderBindingSetParams,
    ProviderConnectionRefreshParams,
};
use org_proto::sessions::MemberSessionClearStall;
use org_proto::{Call, ErrorCode, Outcome, Request};
use serde_json::json;

use crate::inbox::{Query, Source};
use crate::live::{follow_session_approvals, LiveEvents};
use crate::office_runtime::hq_inbox_with_sessions;

use super::RecoveryInboxSource;

fn new_uuid_v7() -> String {
    let ms = org_office::organization_family::testkit::CREATION_AT.0;
    static SEQ: AtomicU64 = AtomicU64::new(900);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut bytes = [0u8; 16];
    bytes[0..6].copy_from_slice(&ms.to_be_bytes()[2..8]);
    bytes[6] = 0x70 | ((seq >> 8) as u8 & 0x0f);
    bytes[7] = (seq & 0xff) as u8;
    bytes[8] = 0x80;
    bytes[15] = (seq & 0xff) as u8;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
        bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
    )
}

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

fn hire_agent(office: &Office, owner: &str, team_id: &str, handle: &str) -> String {
    let conn_req = Request::new::<ProviderConnectionCreate>(
        1,
        &ProviderConnectionCreateParams {
            command_id: new_uuid_v7(),
            key: format!("{handle}-conn"),
            name: format!("{handle} conn"),
            provider_type: "anthropic".into(),
            auth_mode: "api_key".into(),
            subscription_identity: None,
            runtime_driver: "claude".into(),
            endpoint_url: None,
            max_concurrent_turns: 2,
        },
    )
    .unwrap();
    let created = office
        .dispatch_hiring_rpc(Some(owner), &conn_req)
        .unwrap()
        .into_result::<ProviderConnectionCreate>()
        .unwrap();
    let conn_id = created.connection_id;
    let prof_id = created.default_profile_id;
    office
        .provider_binding_set(
            owner,
            ProviderBindingSetParams {
                operation_id: new_uuid_v7(),
                connection_id: conn_id.clone(),
                expected_revision: None,
                auth_context_ref: format!("vault://{conn_id}"),
                runtime_binary_path: None,
                account_identity_ref: None,
            },
        )
        .unwrap()
        .unwrap();
    office
        .provider_connection_refresh(
            owner,
            ProviderConnectionRefreshParams {
                connection_id: conn_id,
                driver_version: Some("1.0.0".into()),
                auth_signed_in: Some(true),
                observed_subscription_identity: None,
                operator_attested_subscription: false,
                models: vec![DiscoveredModelInput {
                    model_id: "claude-sonnet-4-6".into(),
                    driver_model_id: "claude-sonnet-4-6".into(),
                    entitlement: DiscoveredModelEntitlement::Confirmed,
                    capabilities_json: "{}".into(),
                }],
                issue_code: None,
                ttl_seconds: Some(300),
            },
        )
        .unwrap()
        .unwrap();

    let emp_id = new_uuid_v7();
    let hire_req = Request::new::<HrHire>(
        2,
        &HrHireParams {
            command_id: new_uuid_v7(),
            request_id: new_uuid_v7(),
            employee_id: emp_id.clone(),
            home_team_id: team_id.into(),
            role_id: None,
            proposal: HireProposalWire {
                name: format!("Agent {handle}"),
                handle: handle.into(),
                title: Some("Engineer".into()),
                focus: None,
                role_text: None,
                title_in_team: Some("Engineer".into()),
                reports_to_employee_id: Some(owner.into()),
                office_id: None,
                model_profile_id: Some(prof_id),
                model_id: Some("claude-sonnet-4-6".into()),
                permission_preset: Some("safe_ask".into()),
                tools_config: Vec::new(),
                system_prompt_markdown: None,
                body: Some("Work safely.".into()),
                effort: None,
            },
            reason: "recovery inbox test".into(),
        },
    )
    .unwrap();
    assert!(matches!(
        office
            .dispatch_hiring_rpc(Some(owner), &hire_req)
            .unwrap()
            .outcome,
        Outcome::Result(_)
    ));
    emp_id
}

fn seed_active_turn_and_wakes(mgr: &SessionManager, emp_id: &str, wake_count: usize) {
    let now = "2026-12-05T00:00:00Z".to_owned();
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
            objective: "do work".into(),
            attachment_ids: Vec::new(),
            accepted_commands: Vec::new(),
            resume_attempts: 0,
            consecutive_stalls: 0,
            stall_locked: false,
            recovery_required: false,
            recovery_reason: None,
            wakes: Vec::new(),
            active: true,
            updated_at: now.clone(),
        })
        .unwrap();
    let mut rec = PendingWakeQueueRecord::empty(emp_id);
    rec.items = (0..wake_count)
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
            source_id: format!("m-{i}"),
            summary: "ping".into(),
            enqueued_at_ms: 1_700_000_000_000 + i as u64,
            attachment_ids: Vec::new(),
            session_affinity: None,
            model_override: None,
            effort_override: None,
        })
        .collect();
    rec.updated_at = now;
    mgr.store().write_pending_wakes(&rec).unwrap();
}

#[test]
fn recovery_required_surfaces_problem_card_in_inbox_and_clears_after_clear_stall() {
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
    let person = office
        .submit_org(
            &owner,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: new_uuid_v7(),
                name: "Pat".into(),
                handle: Some("pat".into()),
                home_team_id: Some(root.clone()),
                contact: None,
            }),
        )
        .unwrap()
        .unwrap()
        .id
        .unwrap();
    let ada_id = hire_agent(&office, &owner, &core, "ada");

    let tmp = tempfile::tempdir().unwrap();
    let sessions = Arc::new(SessionManager::new(
        Arc::clone(&office),
        SessionManagerConfig::with_runtimes(
            tmp.path().join("office.sock"),
            RuntimeRegistry::empty(),
        ),
    ));
    SessionManager::attach_self(&sessions);
    let live = Arc::new(LiveEvents::for_owner(Box::new(|| {}), owner.clone()));
    follow_session_approvals(&live, &sessions);
    let hq = hq_inbox_with_sessions(Arc::clone(&office), Some(Arc::clone(&sessions))).unwrap();

    // Healthy start: no recovery problem items.
    let initial = hq
        .list(InboxListParams {
            state: InboxState::Open,
            kinds: Some(vec![InboxKind::Problem]),
            project: None,
            team: None,
            cursor: None,
            limit: Some(50),
            has_image: None,
            has_file: None,
        })
        .unwrap();
    assert_eq!(initial.counts.problems, 0);
    assert!(initial.items.is_empty());

    // Enter recovery_required via real startup scan.
    seed_active_turn_and_wakes(&sessions, &ada_id, 4);
    let head_before = live.mailbox_head();
    let report = sessions
        .recover_on_startup_with(&AlwaysAliveOracle)
        .unwrap();
    assert_eq!(report.newly_recovery_required.len(), 1);
    assert!(
        live.mailbox_head() > head_before,
        "entering recovery_required must advance inbox revision for live hints"
    );

    // Owner sees InboxKind::Problem card with clear-stall Call action and Open Member action.
    let page = hq
        .list(InboxListParams {
            state: InboxState::Open,
            kinds: Some(vec![InboxKind::Problem]),
            project: None,
            team: None,
            cursor: None,
            limit: Some(50),
            has_image: None,
            has_file: None,
        })
        .unwrap();
    assert_eq!(page.counts.problems, 1);
    assert_eq!(page.items.len(), 1);
    let item = &page.items[0];
    assert_eq!(item.source, "recovery");
    assert_eq!(item.kind, InboxKind::Problem);
    assert_eq!(item.clears, InboxClears::Unblocked);
    assert!(!item.dismissable);
    assert_eq!(item.member.as_deref(), Some(ada_id.as_str()));
    assert_eq!(item.team.as_deref(), Some(core.as_str()));
    assert!(
        item.summary.contains("Agent ada"),
        "summary: {}",
        item.summary
    );
    let ctx = item.context.as_deref().unwrap();
    assert!(ctx.contains("4 pending wakes"), "context: {ctx}");
    assert!(
        ctx.contains("agentic-org agent clear-stall --member @ada"),
        "context: {ctx}"
    );
    assert!(item.actions.iter().any(|a| {
        matches!(
            a,
            Action::Call { op, params, fresh, input: None, .. }
                if op == MemberSessionClearStall::METHOD
                    && params.get("employee_id") == Some(&json!(ada_id))
                    && fresh == &["command_id"]
        )
    }));
    assert!(item.actions.iter().any(|a| {
        matches!(
            a,
            Action::Open { open: Open { target: OpenTarget::Member, id }, .. }
                if id == &ada_id
        )
    }));

    // Team scoping filters items while keeping unfiltered counts intact.
    let wrong_team = hq
        .list(InboxListParams {
            state: InboxState::Open,
            kinds: Some(vec![InboxKind::Problem]),
            project: None,
            team: Some(root.clone()),
            cursor: None,
            limit: Some(50),
            has_image: None,
            has_file: None,
        })
        .unwrap();
    assert_eq!(wrong_team.counts.problems, 1);
    assert!(wrong_team.items.is_empty());

    // Non-owner read fails closed.
    let source = RecoveryInboxSource::new(Arc::clone(&office), Arc::clone(&sessions));
    assert_eq!(source.name(), "recovery");
    let query = Query {
        state: InboxState::Open,
        kinds: None,
        project: None,
        team: None,
        after: None,
        has: Default::default(),
        limit: 50,
    };
    assert_eq!(
        source.read_for_caller(&person, &query).err().unwrap().code,
        ErrorCode::NotAuthorized
    );

    // Owner clears stall -> live revision advances and Problem card disappears automatically.
    let head_clear = live.mailbox_head();
    sessions.clear_stall_lock(&owner, &ada_id).unwrap();
    assert!(
        live.mailbox_head() > head_clear,
        "clearing recovery_required must advance inbox revision for live hints"
    );
    let after_clear = hq
        .list(InboxListParams {
            state: InboxState::Open,
            kinds: Some(vec![InboxKind::Problem]),
            project: None,
            team: None,
            cursor: None,
            limit: Some(50),
            has_image: None,
            has_file: None,
        })
        .unwrap();
    assert_eq!(after_clear.counts.problems, 0);
    assert!(after_clear.items.is_empty());
}

#[test]
fn paused_agent_in_recovery_required_is_omitted_from_inbox() {
    let _ = org_platform::process::harden_self();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let owner = office.owner_member_id().to_owned();
    let root = office.org_snapshot().unwrap().teams[0].id.clone();
    let ada_id = hire_agent(&office, &owner, &root, "ada");

    let tmp = tempfile::tempdir().unwrap();
    let sessions = Arc::new(SessionManager::new(
        Arc::clone(&office),
        SessionManagerConfig::with_runtimes(
            tmp.path().join("office.sock"),
            RuntimeRegistry::empty(),
        ),
    ));
    SessionManager::attach_self(&sessions);
    let hq = hq_inbox_with_sessions(Arc::clone(&office), Some(Arc::clone(&sessions))).unwrap();

    sessions
        .store()
        .persist_recovery_required(&ada_id, Some("run-1"), Some("sess-1"), None)
        .unwrap();
    let before_pause = hq
        .list(InboxListParams {
            state: InboxState::Open,
            kinds: Some(vec![InboxKind::Problem]),
            project: None,
            team: None,
            cursor: None,
            limit: Some(50),
            has_image: None,
            has_file: None,
        })
        .unwrap();
    assert_eq!(before_pause.counts.problems, 1);

    // Pause the agent: only active agents surface in the recovery inbox source.
    let rev = office
        .load_employee(&ada_id)
        .unwrap()
        .unwrap()
        .meta
        .revision;
    let pause_req = Request::new::<AgentSetStatus>(
        3,
        &AgentSetStatusParams {
            command_id: new_uuid_v7(),
            member_id: ada_id.clone(),
            expected_version: rev,
            paused: true,
        },
    )
    .unwrap();
    let resp = office
        .dispatch_hiring_rpc(Some(&owner), &pause_req)
        .unwrap();
    assert!(matches!(resp.outcome, Outcome::Result(_)), "{resp:?}");

    let after_pause = hq
        .list(InboxListParams {
            state: InboxState::Open,
            kinds: Some(vec![InboxKind::Problem]),
            project: None,
            team: None,
            cursor: None,
            limit: Some(50),
            has_image: None,
            has_file: None,
        })
        .unwrap();
    assert_eq!(after_pause.counts.problems, 0);
    assert!(after_pause.items.is_empty());
}
