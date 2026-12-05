//! Dual-engine (`Sqlite` + `Memory`) office-level tests for `TASK-41` (`C2`: HR hiring,
//! role catalog, `may_hire` / `max_members` enforcement, HR message guard, agent lifecycle,
//! private home provisioning, and projection rebuild equivalence).

use std::os::unix::fs::PermissionsExt;

use org_proto::hiring::{
    AgentExecutionGet, AgentExecutionGetParams, AgentExecutionRecord, AgentExecutionSet,
    AgentExecutionSetParams, AgentMove, AgentMoveParams, AgentOffboard, AgentOffboardParams,
    AgentSetStatus, AgentSetStatusParams, AgentUpdate, AgentUpdateParams, EntityOpResult,
    HireOpResult, HireProposalWire, HireRequestRecord, HrHire, HrHireConfirm, HrHireConfirmParams,
    HrHireDraft, HrHireDraftParams, HrHireInspect, HrHireInspectParams, HrHireList,
    HrHireListParams, HrHireListResult, HrHireParams, HrHireWithdraw, HrHireWithdrawParams,
    MemberSetMayHire, MemberSetMayHireParams, ModelProfileList, ModelProfileListParams,
    ModelProfileListResult, ProviderConnectionCreate, ProviderConnectionCreateParams, RoleCreate,
    RoleCreateParams, RoleInspect, RoleInspectParams, RoleList, RoleListParams, RoleListResult,
    RoleRecord, RoleUpdate, RoleUpdateParams, TeamLimitRequestCreate, TeamLimitRequestCreateParams,
    TeamLimitRequestDecide, TeamLimitRequestDecideParams, TeamLimitRequestList,
    TeamLimitRequestListParams, TeamLimitRequestListResult, TeamLimitRequestOpResult,
    TeamSetMaxMembers, TeamSetMaxMembersParams,
};
use org_proto::org::{
    MemberAddPersonParams, MemberSetReportsToParams, OrgSnapshot, TeamCreateParams, TeamMoveParams,
    TeamSetLeadParams,
};
use org_proto::{ApiError, Call, CallError, ErrorCode, Request};

use super::{engines, Site, CREATOR, HR, TOP_TEAM};
use org_office::organization_family::features::HIRE_DENIED;
use org_office::rules::OrgCommand;
use org_office::Office;

const ROLE_BE: &str = "01900000-0000-7000-8000-000000000101";
const REQ_1: &str = "01900000-0000-7000-8000-000000000121";
const REQ_2: &str = "01900000-0000-7000-8000-000000000122";
const REQ_3: &str = "01900000-0000-7000-8000-000000000123";
const AGENT_1: &str = "01900000-0000-7000-8000-000000000131";
const AGENT_2: &str = "01900000-0000-7000-8000-000000000132";
const AGENT_3: &str = "01900000-0000-7000-8000-000000000133";

fn cmd_id(n: u32) -> String {
    let ms = org_office::organization_family::testkit::CREATION_AT.0;
    format!(
        "{:08x}-{:04x}-7000-8000-00000001{:04x}",
        (ms >> 16) as u32,
        (ms & 0xffff) as u16,
        n
    )
}

fn call_c2<C: Call>(
    office: &Office,
    actor: &str,
    params: &C::Params,
) -> Result<C::Result, ApiError> {
    let req = Request::new::<C>(1, params).expect("encode request");
    let resp = office
        .dispatch_hiring_rpc(Some(actor), &req)
        .expect("method handled by dispatch_hiring_rpc");
    match resp.into_result::<C>() {
        Ok(v) => Ok(v),
        Err(CallError::Api(err)) => Err(err),
        Err(CallError::Decode(e)) => panic!("decode result: {e}"),
    }
}

fn snapshot(office: &Office) -> OrgSnapshot {
    office.org_snapshot().expect("snapshot")
}

/// The command's answer must commit; the ID of the entity it created, if any.
fn org_write(office: &Office, actor: &str, cmd: OrgCommand) -> Option<String> {
    let reply = office.submit_org(actor, cmd).expect("store ok");
    reply.expect("committed").id
}

fn base_proposal(name: &str, handle: &str, profile_id: &str) -> HireProposalWire {
    HireProposalWire {
        name: name.into(),
        handle: handle.into(),
        title: Some("Engineer".into()),
        focus: Some("Backend".into()),
        model_profile_id: Some(profile_id.into()),
        model_id: Some("claude-sonnet-4-6".into()),
        permission_preset: Some("workspace_edits".into()),
        tools_config: vec![],
        system_prompt_markdown: Some("Be helpful and concise.".into()),
        ..HireProposalWire::default()
    }
}

#[test]
fn c2_roles_provider_two_step_hire_fail_retry_and_private_home() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();

        // 1. Role catalog create, update, list, inspect.
        let created: EntityOpResult = call_c2::<RoleCreate>(
            &office,
            CREATOR,
            &RoleCreateParams {
                command_id: cmd_id(1),
                role_id: ROLE_BE.into(),
                key: Some("backend-engineer".into()),
                name: "Backend Engineer".into(),
                body: "Builds Rust services.".into(),
            },
        )
        .unwrap();
        assert_eq!(created.revision, 1);

        let updated: EntityOpResult = call_c2::<RoleUpdate>(
            &office,
            CREATOR,
            &RoleUpdateParams {
                command_id: cmd_id(2),
                role_id: ROLE_BE.into(),
                expected_version: 1,
                key: None,
                clear_key: false,
                name: Some("Senior Backend Engineer".into()),
                body: Some("Builds resilient Rust services.".into()),
            },
        )
        .unwrap();
        assert_eq!(updated.revision, 2);

        let roles: RoleListResult =
            call_c2::<RoleList>(&office, CREATOR, &RoleListParams {}).unwrap();
        assert_eq!(roles.roles.len(), 1);
        let inspected: RoleRecord = call_c2::<RoleInspect>(
            &office,
            CREATOR,
            &RoleInspectParams {
                role: "backend-engineer".into(),
            },
        )
        .unwrap();
        assert_eq!(inspected.name, "Senior Backend Engineer");
        assert_eq!(inspected.created_by_kind.as_deref(), Some("employee"));
        assert_eq!(inspected.created_by_id.as_deref(), Some(CREATOR));
        assert_eq!(inspected.updated_by_kind.as_deref(), Some("employee"));
        assert_eq!(inspected.updated_by_id.as_deref(), Some(CREATOR));

        // 2. Provider connection atomically creates an auto-generated default model profile
        // with office-minted IDs.
        let created_conn = call_c2::<ProviderConnectionCreate>(
            &office,
            CREATOR,
            &ProviderConnectionCreateParams {
                command_id: cmd_id(3),
                key: "claude-prod".into(),
                name: "Claude Prod".into(),
                provider_type: "anthropic".into(),
                auth_mode: "api_key".into(),
                subscription_identity: None,
                runtime_driver: "claude-code".into(),
                endpoint_url: None,
                max_concurrent_turns: 2,
            },
        )
        .unwrap();
        assert!(org_proto::is_uuid_v7(&created_conn.connection_id));
        assert!(org_proto::is_uuid_v7(&created_conn.default_profile_id));
        assert_ne!(created_conn.connection_id, created_conn.default_profile_id);
        let prof_1 = created_conn.default_profile_id;
        let profiles: ModelProfileListResult =
            call_c2::<ModelProfileList>(&office, CREATOR, &ModelProfileListParams {}).unwrap();
        assert_eq!(profiles.profiles.len(), 1);
        assert_eq!(profiles.profiles[0].id, prof_1);
        assert!(profiles.profiles[0].is_auto_generated);

        // 3. DraftHire creates ONLY hires/<id>.yaml (zero employee, zero private home).
        let drafted: HireOpResult = call_c2::<HrHireDraft>(
            &office,
            CREATOR,
            &HrHireDraftParams {
                command_id: cmd_id(4),
                request_id: REQ_1.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: Some(ROLE_BE.into()),
                proposal: base_proposal("Turing", "turing", &prof_1),
                reason: "Need backend engineer".into(),
            },
        )
        .unwrap();
        assert_eq!(drafted.state, "drafting");
        assert!(drafted.employee_id.is_none());
        assert!(!office.agent_private_home_path(AGENT_1).exists());
        assert!(snapshot(&office).members.iter().all(|m| m.id != AGENT_1));

        // 4. ConfirmHire with simulated failure keeps state = hiring + failed_step; zero agent & zero home.
        let failed: HireOpResult = call_c2::<HrHireConfirm>(
            &office,
            CREATOR,
            &HrHireConfirmParams {
                command_id: cmd_id(5),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                expected_version: 1,
                fail_at_step: Some("provision_home".into()),
            },
        )
        .unwrap();
        assert_eq!(failed.state, "hiring");
        assert_eq!(failed.failed_step.as_deref(), Some("provision_home"));
        assert!(!office.agent_private_home_path(AGENT_1).exists());
        assert!(snapshot(&office).members.iter().all(|m| m.id != AGENT_1));

        // 5. Retry ConfirmHire ("Try again") transitions to Hired, creates execution & 0700 home.
        let hired: HireOpResult = call_c2::<HrHireConfirm>(
            &office,
            CREATOR,
            &HrHireConfirmParams {
                command_id: cmd_id(6),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                expected_version: 2,
                fail_at_step: None,
            },
        )
        .unwrap();
        assert_eq!(hired.state, "hired");
        assert_eq!(hired.employee_id.as_deref(), Some(AGENT_1));
        let hired_member = snapshot(&office)
            .members
            .into_iter()
            .find(|m| m.id == AGENT_1)
            .expect("hired agent in snapshot");
        assert_eq!(hired_member.role_id.as_deref(), Some(ROLE_BE));
        let home = office.agent_private_home_path(AGENT_1);
        assert!(home.is_dir(), "private home must exist after confirm");
        assert_eq!(
            std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
            0o700
        );

        let exec: AgentExecutionRecord = call_c2::<AgentExecutionGet>(
            &office,
            CREATOR,
            &AgentExecutionGetParams {
                employee_id: AGENT_1.into(),
            },
        )
        .unwrap();
        assert_eq!(exec.model_profile_id, prof_1);
        assert_eq!(exec.model_id, "claude-sonnet-4-6");
        assert_eq!(exec.permission_preset, "workspace_edits");

        // 6. WithdrawHire works on drafting request and refuses already-hired request.
        call_c2::<HrHireDraft>(
            &office,
            CREATOR,
            &HrHireDraftParams {
                command_id: cmd_id(7),
                request_id: REQ_2.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: base_proposal("Grace", "grace", &prof_1),
                reason: "Extra capacity".into(),
            },
        )
        .unwrap();
        let withdrawn: HireOpResult = call_c2::<HrHireWithdraw>(
            &office,
            CREATOR,
            &HrHireWithdrawParams {
                command_id: cmd_id(8),
                request_id: REQ_2.into(),
                expected_version: 1,
                closed_reason: "No longer needed".into(),
            },
        )
        .unwrap();
        assert_eq!(withdrawn.state, "withdrawn");

        let bad_withdraw = call_c2::<HrHireWithdraw>(
            &office,
            CREATOR,
            &HrHireWithdrawParams {
                command_id: cmd_id(9),
                request_id: REQ_1.into(),
                expected_version: 3,
                closed_reason: "Too late".into(),
            },
        )
        .unwrap_err();
        assert_eq!(bad_withdraw.code, ErrorCode::InvalidRequest);

        // 7. Delete runtime/ and reopen: every role, hire, agent, and execution rebuilds.
        drop(office);
        let _ = std::fs::remove_dir_all(site.runtime_folder());
        let reopened = site.open(engine.clone()).unwrap();
        let listed: HrHireListResult =
            call_c2::<HrHireList>(&reopened, CREATOR, &HrHireListParams::default()).unwrap();
        assert_eq!(listed.hires.len(), 2);
        let req1: HireRequestRecord = call_c2::<HrHireInspect>(
            &reopened,
            CREATOR,
            &HrHireInspectParams {
                request_id: REQ_1.into(),
            },
        )
        .unwrap();
        assert_eq!(req1.state, "hired");
        assert_eq!(
            call_c2::<RoleList>(&reopened, CREATOR, &RoleListParams {})
                .unwrap()
                .roles
                .len(),
            1
        );
        assert_eq!(
            call_c2::<AgentExecutionGet>(
                &reopened,
                CREATOR,
                &AgentExecutionGetParams {
                    employee_id: AGENT_1.into(),
                },
            )
            .unwrap()
            .model_id,
            "claude-sonnet-4-6"
        );
    }
}

#[test]
fn c2_authorization_hire_1_through_6_and_hr_message_guard() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();

        // Add person Ada (default may_hire = true) and hire Agent 1 (default may_hire = false).
        let person_ada = org_write(
            &office,
            CREATOR,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: cmd_id(10),
                name: "Ada".into(),
                handle: Some("ada".into()),
                home_team_id: Some(TOP_TEAM.into()),
                contact: None,
            }),
        )
        .unwrap();
        let hired = call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(11),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Bot One".into(),
                    handle: "bot1".into(),
                    ..HireProposalWire::default()
                },
                reason: "Initial agent".into(),
            },
        )
        .unwrap();
        assert_eq!(hired.state, "hired");

        // HIRE-1 & HIRE-2: Agent 1 has may_hire = false -> refused on hr.hire & @hr messaging.
        let denied = call_c2::<HrHire>(
            &office,
            AGENT_1,
            &HrHireParams {
                command_id: cmd_id(12),
                request_id: REQ_2.into(),
                employee_id: AGENT_2.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Bot Two".into(),
                    handle: "bot2".into(),
                    ..HireProposalWire::default()
                },
                reason: "Unauthorized attempt".into(),
            },
        )
        .unwrap_err();
        assert_eq!(denied.code, ErrorCode::NotAuthorized);
        assert_eq!(denied.message, HIRE_DENIED);

        let hr_msg_err = office
            .check_hr_message_allowed(AGENT_1, "hr")
            .unwrap()
            .unwrap_err();
        assert_eq!(hr_msg_err.code, ErrorCode::NotAuthorized);
        assert_eq!(hr_msg_err.message, HIRE_DENIED);
        assert!(office
            .check_hr_message_allowed(AGENT_1, HR)
            .unwrap()
            .is_err());
        assert!(office
            .check_hr_message_allowed(AGENT_1, person_ada.as_str())
            .unwrap()
            .is_ok());

        // HIRE-5: Agents cannot toggle may_hire; HR lead cannot be toggled; self-toggle refused.
        let agent_toggle = call_c2::<MemberSetMayHire>(
            &office,
            AGENT_1,
            &MemberSetMayHireParams {
                command_id: cmd_id(13),
                member_id: AGENT_1.into(),
                expected_version: 1,
                may_hire: true,
            },
        )
        .unwrap_err();
        assert_eq!(agent_toggle.code, ErrorCode::NotAuthorized);

        let hr_toggle = call_c2::<MemberSetMayHire>(
            &office,
            CREATOR,
            &MemberSetMayHireParams {
                command_id: cmd_id(14),
                member_id: HR.into(),
                expected_version: 1,
                may_hire: false,
            },
        )
        .unwrap_err();
        assert_eq!(hr_toggle.code, ErrorCode::InvalidRequest);

        // Owner grants may_hire = true to Agent 1; until Agent 1 leads a team, still refused!
        call_c2::<MemberSetMayHire>(
            &office,
            CREATOR,
            &MemberSetMayHireParams {
                command_id: cmd_id(15),
                member_id: AGENT_1.into(),
                expected_version: 1,
                may_hire: true,
            },
        )
        .unwrap();
        assert!(office
            .check_hr_message_allowed(AGENT_1, "hr")
            .unwrap()
            .is_err());

        // Appoint Agent 1 as lead of TOP_TEAM -> now Agent 1 can message @hr AND hire!
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(150),
                team_id: TOP_TEAM.into(),
                expected_version: 1,
                lead_member_id: Some(AGENT_1.into()),
            }),
        );
        assert!(office
            .check_hr_message_allowed(AGENT_1, "hr")
            .unwrap()
            .is_ok());
        let hired_by_agent = call_c2::<HrHire>(
            &office,
            AGENT_1,
            &HrHireParams {
                command_id: cmd_id(16),
                request_id: REQ_2.into(),
                employee_id: AGENT_2.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Bot Two".into(),
                    handle: "bot2".into(),
                    ..HireProposalWire::default()
                },
                reason: "Authorized agent hire".into(),
            },
        )
        .unwrap();
        assert_eq!(hired_by_agent.state, "hired");

        // HIRE-3 & HIRE-4: Owner revokes Ada's may_hire -> Ada is refused on draft and @hr msg.
        call_c2::<MemberSetMayHire>(
            &office,
            CREATOR,
            &MemberSetMayHireParams {
                command_id: cmd_id(17),
                member_id: person_ada.as_str().into(),
                expected_version: 1,
                may_hire: false,
            },
        )
        .unwrap();
        assert!(office
            .check_hr_message_allowed(person_ada.as_str(), "hr")
            .unwrap()
            .is_err());
        let ada_denied = call_c2::<HrHireDraft>(
            &office,
            person_ada.as_str(),
            &HrHireDraftParams {
                command_id: cmd_id(18),
                request_id: REQ_3.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Bot Three".into(),
                    handle: "bot3".into(),
                    ..HireProposalWire::default()
                },
                reason: "Revoked hirer".into(),
            },
        )
        .unwrap_err();
        assert_eq!(ada_denied.code, ErrorCode::NotAuthorized);
        assert_eq!(ada_denied.message, HIRE_DENIED);

        // HIRE-6: TeamSetMaxMembers refuses agent lead (even though Agent 1 leads TOP_TEAM!), accepts owner.
        let agent_limit = call_c2::<TeamSetMaxMembers>(
            &office,
            AGENT_1,
            &TeamSetMaxMembersParams {
                command_id: cmd_id(19),
                team_id: TOP_TEAM.into(),
                expected_version: 2,
                max_members: 20,
            },
        )
        .unwrap_err();
        assert_eq!(agent_limit.code, ErrorCode::NotAuthorized);

        // TOP_TEAM currently has 5 active members (Owner, HR, Ada, Agent1, Agent2). Set max = 5.
        call_c2::<TeamSetMaxMembers>(
            &office,
            CREATOR,
            &TeamSetMaxMembersParams {
                command_id: cmd_id(20),
                team_id: TOP_TEAM.into(),
                expected_version: 2,
                max_members: 5,
            },
        )
        .unwrap();
        let over_limit = call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(21),
                request_id: REQ_3.into(),
                employee_id: AGENT_3.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Bot Three".into(),
                    handle: "bot3".into(),
                    ..HireProposalWire::default()
                },
                reason: "Over limit".into(),
            },
        )
        .unwrap_err();
        assert_eq!(over_limit.code, ErrorCode::InvalidRequest);
        assert!(
            over_limit.message.contains("max_members"),
            "{}",
            over_limit.message
        );
    }
}

#[test]
fn c2_agent_lifecycle_move_team_relocation_and_hr_protection() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();

        let team_a = org_write(
            &office,
            CREATOR,
            OrgCommand::TeamCreate(TeamCreateParams {
                command_id: cmd_id(30),
                slug: None,
                name: "Platform".into(),
                owner_team_id: Some(TOP_TEAM.into()),
            }),
        )
        .unwrap();
        let team_b = org_write(
            &office,
            CREATOR,
            OrgCommand::TeamCreate(TeamCreateParams {
                command_id: cmd_id(31),
                slug: None,
                name: "Data".into(),
                owner_team_id: Some(TOP_TEAM.into()),
            }),
        )
        .unwrap();
        let prof_1 = call_c2::<ProviderConnectionCreate>(
            &office,
            CREATOR,
            &ProviderConnectionCreateParams {
                command_id: cmd_id(32),
                key: "claude-main".into(),
                name: "Claude Main".into(),
                provider_type: "anthropic".into(),
                auth_mode: "api_key".into(),
                subscription_identity: None,
                runtime_driver: "claude-code".into(),
                endpoint_url: None,
                max_concurrent_turns: 1,
            },
        )
        .unwrap()
        .default_profile_id;
        call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(33),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                home_team_id: team_a.as_str().into(),
                role_id: None,
                proposal: base_proposal("Atlas", "atlas", &prof_1),
                reason: "Platform lead".into(),
            },
        )
        .unwrap();

        // Update agent profile + execution config.
        let upd = call_c2::<AgentUpdate>(
            &office,
            CREATOR,
            &AgentUpdateParams {
                command_id: cmd_id(34),
                member_id: AGENT_1.into(),
                expected_version: 1,
                name: Some("Atlas Prime".into()),
                role_id: None,
                clear_role_id: false,
                reports_to_member_id: None,
                clear_reports_to: false,
                title: Some("Principal Agent".into()),
                clear_title: false,
                focus: None,
                clear_focus: true,
                role_text: None,
                clear_role_text: false,
                title_in_team: None,
                clear_title_in_team: false,
                body: Some("Updated profile body.".into()),
            },
        )
        .unwrap();
        assert_eq!(upd.revision, 2);

        let exec_upd = call_c2::<AgentExecutionSet>(
            &office,
            CREATOR,
            &AgentExecutionSetParams {
                command_id: cmd_id(35),
                employee_id: AGENT_1.into(),
                expected_version: Some(1),
                model_profile_id: prof_1,
                model_id: "claude-opus-4-6".into(),
                tools_config: Some(vec![]),
                permission_preset: Some("read_only".into()),
                enabled: true,
                system_prompt_markdown: "Strict mode.".into(),
                effort: None,
            },
        )
        .unwrap();
        assert_eq!(exec_upd.revision, 2);

        // MoveTeam relocates both execution.md and hires/*.yaml cleanly and survives rebuild.
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamMove(TeamMoveParams {
                command_id: cmd_id(36),
                team_id: team_a.as_str().into(),
                expected_version: 1,
                owner_team_id: Some(team_b.as_str().into()),
            }),
        );
        // MoveAgent to TEAM_B moves profile.md and execution.md.
        call_c2::<AgentMove>(
            &office,
            CREATOR,
            &AgentMoveParams {
                command_id: cmd_id(37),
                member_id: AGENT_1.into(),
                expected_version: 2,
                to_team_id: team_b.as_str().into(),
            },
        )
        .unwrap();

        // Appoint agent as TEAM_B lead, then pause, resume, and offboard (clears lead!).
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(38),
                team_id: team_b.as_str().into(),
                expected_version: 1,
                lead_member_id: Some(AGENT_1.into()),
            }),
        );
        call_c2::<AgentSetStatus>(
            &office,
            CREATOR,
            &AgentSetStatusParams {
                command_id: cmd_id(39),
                member_id: AGENT_1.into(),
                expected_version: 3,
                paused: true,
            },
        )
        .unwrap();
        call_c2::<AgentSetStatus>(
            &office,
            CREATOR,
            &AgentSetStatusParams {
                command_id: cmd_id(40),
                member_id: AGENT_1.into(),
                expected_version: 4,
                paused: false,
            },
        )
        .unwrap();
        // HR lead cannot be paused or offboarded.
        assert_eq!(
            call_c2::<AgentSetStatus>(
                &office,
                CREATOR,
                &AgentSetStatusParams {
                    command_id: cmd_id(41),
                    member_id: HR.into(),
                    expected_version: 1,
                    paused: true,
                },
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidRequest
        );
        assert_eq!(
            call_c2::<AgentOffboard>(
                &office,
                CREATOR,
                &AgentOffboardParams {
                    command_id: cmd_id(42),
                    member_id: HR.into(),
                    expected_version: 1,
                },
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidRequest
        );

        call_c2::<AgentOffboard>(
            &office,
            CREATOR,
            &AgentOffboardParams {
                command_id: cmd_id(43),
                member_id: AGENT_1.into(),
                expected_version: 5,
            },
        )
        .unwrap();
        let snap = snapshot(&office);
        let team_b = snap.teams.iter().find(|t| t.id == team_b.as_str()).unwrap();
        assert!(team_b.lead_member_id.is_none(), "offboard clears team lead");

        // Delete runtime/ and rebuild after MoveTeam + MoveAgent + OffboardAgent!
        drop(office);
        let _ = std::fs::remove_dir_all(site.runtime_folder());
        let reopened = site.open(engine.clone()).unwrap();
        assert_eq!(
            call_c2::<AgentExecutionGet>(
                &reopened,
                CREATOR,
                &AgentExecutionGetParams {
                    employee_id: AGENT_1.into(),
                },
            )
            .unwrap()
            .model_id,
            "claude-opus-4-6"
        );
    }
}

const AGENT_4: &str = "01900000-0000-7000-8000-000000000134";
const REQ_4: &str = "01900000-0000-7000-8000-000000000124";

/// Teams A and B under the top team, and C under A.
fn setup_three_teams(office: &Office) -> [String; 3] {
    let create = |n, name: &str, parent: &str| {
        org_write(
            office,
            CREATOR,
            OrgCommand::TeamCreate(TeamCreateParams {
                command_id: cmd_id(n),
                slug: None,
                name: name.into(),
                owner_team_id: Some(parent.into()),
            }),
        )
        .unwrap()
    };
    let team_a = create(200, "Engineering", TOP_TEAM);
    let team_b = create(201, "Marketing", TOP_TEAM);
    let team_c = create(202, "Backend", &team_a);
    [team_a, team_b, team_c]
}

fn quick_hire(
    office: &Office,
    actor: &str,
    cmd: u32,
    req: &str,
    emp: &str,
    team: &str,
    handle: &str,
) -> Result<HireOpResult, ApiError> {
    call_c2::<HrHire>(
        office,
        actor,
        &HrHireParams {
            command_id: cmd_id(cmd),
            request_id: req.into(),
            employee_id: emp.into(),
            home_team_id: team.into(),
            role_id: None,
            proposal: HireProposalWire {
                name: handle.to_uppercase(),
                handle: handle.into(),
                ..HireProposalWire::default()
            },
            reason: "test hire".into(),
        },
    )
}

#[test]
fn c2_hire_2_whitespace_hire_4_hire_7_and_cross_subtree_move() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        let teams = setup_three_teams(&office);
        let [team_a, team_b, team_c] = teams.each_ref().map(String::as_str);
        let person_ada = org_write(
            &office,
            CREATOR,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: cmd_id(210),
                name: "Ada".into(),
                handle: Some("ada".into()),
                home_team_id: Some(team_a.into()),
                contact: None,
            }),
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(211),
                team_id: team_a.into(),
                expected_version: 1,
                lead_member_id: Some(person_ada.as_str().into()),
            }),
        );
        // HIRE-4: Ada leads TEAM_A so cannot hire into unrelated sibling TEAM_B.
        assert_eq!(
            quick_hire(
                &office,
                person_ada.as_str(),
                212,
                REQ_1,
                AGENT_1,
                team_b,
                "mkt"
            )
            .unwrap_err()
            .code,
            ErrorCode::NotAuthorized
        );
        quick_hire(
            &office,
            person_ada.as_str(),
            213,
            REQ_1,
            AGENT_1,
            team_a,
            "director",
        )
        .unwrap();
        // Cross-subtree MoveAgent by Team A lead to Team B is refused.
        assert_eq!(
            call_c2::<AgentMove>(
                &office,
                person_ada.as_str(),
                &AgentMoveParams {
                    command_id: cmd_id(214),
                    member_id: AGENT_1.into(),
                    expected_version: 1,
                    to_team_id: team_b.into(),
                },
            )
            .unwrap_err()
            .code,
            ErrorCode::NotAuthorized
        );
        // HIRE-2 whitespace and @hr variants must all be refused for Agent 1 (may_hire=false).
        for variant in [" hr ", "@hr", " @HR ", &format!(" {HR} ")] {
            assert_eq!(
                office
                    .check_hr_message_allowed(AGENT_1, variant)
                    .unwrap()
                    .unwrap_err()
                    .code,
                ErrorCode::NotAuthorized
            );
        }
        verify_hire_7_ancestor_director(&office, team_a, team_c);
    }
}

fn verify_hire_7_ancestor_director(office: &Office, team_a: &str, team_c: &str) {
    org_write(
        office,
        CREATOR,
        OrgCommand::TeamSetLead(TeamSetLeadParams {
            command_id: cmd_id(215),
            team_id: team_a.into(),
            expected_version: 2,
            lead_member_id: Some(AGENT_1.into()),
        }),
    );
    call_c2::<MemberSetMayHire>(
        office,
        CREATOR,
        &MemberSetMayHireParams {
            command_id: cmd_id(216),
            member_id: AGENT_1.into(),
            expected_version: 1,
            may_hire: true,
        },
    )
    .unwrap();
    quick_hire(office, AGENT_1, 217, REQ_2, AGENT_2, team_c, "sublead").unwrap();
    org_write(
        office,
        CREATOR,
        OrgCommand::TeamSetLead(TeamSetLeadParams {
            command_id: cmd_id(218),
            team_id: team_c.into(),
            expected_version: 1,
            lead_member_id: Some(AGENT_2.into()),
        }),
    );
    assert_eq!(
        quick_hire(office, AGENT_2, 219, REQ_3, AGENT_3, team_c, "worker")
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized
    );
    assert_eq!(
        quick_hire(office, AGENT_1, 220, REQ_3, AGENT_3, team_c, "worker")
            .unwrap()
            .state,
        "hired"
    );
}

#[test]
fn c2_bounds_stalled_giveup_revoked_confirm_and_role_name_lookup() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        verify_bounds_role_lookup_and_giveup(&office);
        verify_confirm_after_hirer_revoked(&office);
    }
}

fn verify_bounds_role_lookup_and_giveup(office: &Office) {
    for bad in [0u64, 101] {
        assert_eq!(
            call_c2::<TeamSetMaxMembers>(
                office,
                CREATOR,
                &TeamSetMaxMembersParams {
                    command_id: cmd_id(300 + bad as u32),
                    team_id: TOP_TEAM.into(),
                    expected_version: 1,
                    max_members: bad,
                },
            )
            .unwrap_err()
            .code,
            ErrorCode::InvalidRequest
        );
    }
    call_c2::<RoleCreate>(
        office,
        CREATOR,
        &RoleCreateParams {
            command_id: cmd_id(310),
            role_id: ROLE_BE.into(),
            key: None,
            name: "Security Reviewer".into(),
            body: "Reviews code.".into(),
        },
    )
    .unwrap();
    assert_eq!(
        call_c2::<RoleInspect>(
            office,
            CREATOR,
            &RoleInspectParams {
                role: "security reviewer".into(),
            },
        )
        .unwrap()
        .id,
        ROLE_BE
    );
    call_c2::<HrHireDraft>(
        office,
        CREATOR,
        &HrHireDraftParams {
            command_id: cmd_id(311),
            request_id: REQ_4.into(),
            home_team_id: TOP_TEAM.into(),
            role_id: None,
            proposal: HireProposalWire {
                name: "Stalled".into(),
                handle: "stalled".into(),
                ..HireProposalWire::default()
            },
            reason: "Will stall".into(),
        },
    )
    .unwrap();
    assert_eq!(
        call_c2::<HrHireConfirm>(
            office,
            CREATOR,
            &HrHireConfirmParams {
                command_id: cmd_id(312),
                request_id: REQ_4.into(),
                employee_id: AGENT_4.into(),
                expected_version: 1,
                fail_at_step: Some("provision_home".into()),
            },
        )
        .unwrap()
        .state,
        "hiring"
    );
    assert_eq!(
        call_c2::<HrHireWithdraw>(
            office,
            CREATOR,
            &HrHireWithdrawParams {
                command_id: cmd_id(313),
                request_id: REQ_4.into(),
                expected_version: 2,
                closed_reason: "Given up".into(),
            },
        )
        .unwrap()
        .state,
        "failed"
    );
    assert_eq!(
        call_c2::<HrHireConfirm>(
            office,
            CREATOR,
            &HrHireConfirmParams {
                command_id: cmd_id(314),
                request_id: REQ_4.into(),
                employee_id: AGENT_4.into(),
                expected_version: 3,
                fail_at_step: None,
            },
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidRequest
    );
}

fn verify_confirm_after_hirer_revoked(office: &Office) {
    let person_ada = org_write(
        office,
        CREATOR,
        OrgCommand::MemberAddPerson(MemberAddPersonParams {
            command_id: cmd_id(320),
            name: "Ada".into(),
            handle: Some("ada".into()),
            home_team_id: Some(TOP_TEAM.into()),
            contact: None,
        }),
    )
    .unwrap();
    org_write(
        office,
        CREATOR,
        OrgCommand::TeamSetLead(TeamSetLeadParams {
            command_id: cmd_id(321),
            team_id: TOP_TEAM.into(),
            expected_version: 1,
            lead_member_id: Some(person_ada.as_str().into()),
        }),
    );
    call_c2::<HrHireDraft>(
        office,
        person_ada.as_str(),
        &HrHireDraftParams {
            command_id: cmd_id(322),
            request_id: REQ_1.into(),
            home_team_id: TOP_TEAM.into(),
            role_id: None,
            proposal: HireProposalWire {
                name: "Turing".into(),
                handle: "turing".into(),
                ..HireProposalWire::default()
            },
            reason: "Draft before revoke".into(),
        },
    )
    .unwrap();
    call_c2::<MemberSetMayHire>(
        office,
        CREATOR,
        &MemberSetMayHireParams {
            command_id: cmd_id(323),
            member_id: person_ada.as_str().into(),
            expected_version: 1,
            may_hire: false,
        },
    )
    .unwrap();
    assert_eq!(
        call_c2::<HrHireConfirm>(
            office,
            person_ada.as_str(),
            &HrHireConfirmParams {
                command_id: cmd_id(324),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                expected_version: 1,
                fail_at_step: None,
            },
        )
        .unwrap_err()
        .code,
        ErrorCode::NotAuthorized
    );
    assert_eq!(
        call_c2::<HrHireConfirm>(
            office,
            CREATOR,
            &HrHireConfirmParams {
                command_id: cmd_id(325),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                expected_version: 1,
                fail_at_step: None,
            },
        )
        .unwrap()
        .state,
        "hired"
    );
}

#[test]
fn role_inspect_prefers_exact_id_over_colliding_key() {
    const ROLE_A: &str = "01900000-0000-7000-8000-0000000000a1";
    const ROLE_B: &str = "01900000-0000-7000-8000-0000000000b2";
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        call_c2::<RoleCreate>(
            &office,
            CREATOR,
            &RoleCreateParams {
                command_id: cmd_id(90),
                role_id: ROLE_A.into(),
                key: Some(ROLE_B.into()),
                name: "Shadowing Role".into(),
                body: "First role with colliding key.".into(),
            },
        )
        .unwrap();
        call_c2::<RoleCreate>(
            &office,
            CREATOR,
            &RoleCreateParams {
                command_id: cmd_id(91),
                role_id: ROLE_B.into(),
                key: Some("real-role-b".into()),
                name: "Target Role".into(),
                body: "Second role targeted by exact ID.".into(),
            },
        )
        .unwrap();
        let inspected: RoleRecord = call_c2::<RoleInspect>(
            &office,
            CREATOR,
            &RoleInspectParams {
                role: ROLE_B.into(),
            },
        )
        .unwrap();
        assert_eq!(inspected.id, ROLE_B);
        assert_eq!(inspected.name, "Target Role");
    }
}

fn effort_set(
    n: u32,
    profile_id: &str,
    expected: Option<u64>,
    effort: Option<&str>,
) -> AgentExecutionSetParams {
    AgentExecutionSetParams {
        command_id: cmd_id(n),
        employee_id: AGENT_1.into(),
        expected_version: expected,
        model_profile_id: profile_id.into(),
        model_id: "claude-opus-4-6".into(),
        tools_config: Some(vec![]),
        permission_preset: Some("workspace_edits".into()),
        effort: effort.map(str::to_owned),
        enabled: true,
        system_prompt_markdown: "Think hard.".into(),
    }
}

fn effort_of(office: &Office) -> (Option<String>, u64) {
    let exec: AgentExecutionRecord = call_c2::<AgentExecutionGet>(
        office,
        CREATOR,
        &AgentExecutionGetParams {
            employee_id: AGENT_1.into(),
        },
    )
    .unwrap();
    (exec.effort, exec.revision)
}

/// The agent's `execution.md` as text, wherever its home team's chain puts it. Only that
/// file is read: the office is open, so other durable files may come and go meanwhile.
fn execution_file(site: &Site) -> String {
    let suffix = format!("agents/{AGENT_1}/execution.md");
    let mut folders = vec![site.roots.durable.clone()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.ends_with(&suffix) {
                return std::fs::read_to_string(&path).unwrap();
            }
            if path.is_dir() {
                folders.push(path);
            }
        }
    }
    panic!("no {suffix} under the durable root");
}

/// TASK-181: an agent's reasoning effort is set at hire and by `agent.execution_set`, read
/// back by `agent.execution_get`, written to `execution.md` only when set, refused when it is
/// not one of the five levels, cleared by a set without it, and rebuilt from the files the
/// same way on SQLite and on Memory.
#[test]
fn agent_execution_effort_round_trips_on_every_engine_and_unknown_levels_are_refused() {
    let mut seen = Vec::new();
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        let profile_id = create_execution_test_profile(&office);

        // A hire proposal names an unknown effort: refused before anything is written.
        let mut bad = base_proposal("Atlas", "atlas", &profile_id);
        bad.effort = Some("turbo".into());
        let hire = |n: u32, proposal: HireProposalWire| {
            call_c2::<HrHire>(
                &office,
                CREATOR,
                &HrHireParams {
                    command_id: cmd_id(n),
                    request_id: REQ_1.into(),
                    employee_id: AGENT_1.into(),
                    home_team_id: TOP_TEAM.into(),
                    role_id: None,
                    proposal,
                    reason: "Deep reviews".into(),
                },
            )
        };
        assert_eq!(hire(401, bad).unwrap_err().code, ErrorCode::InvalidRequest);
        let mut proposal = base_proposal("Atlas", "atlas", &profile_id);
        proposal.effort = Some("high".into());
        hire(402, proposal).unwrap();
        assert_eq!(effort_of(&office), (Some("high".into()), 1));
        let inspected: HireRequestRecord = call_c2::<HrHireInspect>(
            &office,
            CREATOR,
            &HrHireInspectParams {
                request_id: REQ_1.into(),
            },
        )
        .unwrap();
        assert_eq!(inspected.proposal.effort.as_deref(), Some("high"));

        call_c2::<AgentExecutionSet>(
            &office,
            CREATOR,
            &effort_set(403, &profile_id, Some(1), Some("xhigh")),
        )
        .unwrap();
        assert_eq!(effort_of(&office), (Some("xhigh".into()), 2));
        office.sync_store().unwrap();
        assert!(
            execution_file(&site).contains("\neffort: \"xhigh\"\n"),
            "{}",
            execution_file(&site)
        );

        // Unknown levels, an empty one and `none` are refused and change nothing.
        for (n, wrong) in [(404, "turbo"), (405, ""), (406, "none"), (407, "XHIGH")] {
            let err = call_c2::<AgentExecutionSet>(
                &office,
                CREATOR,
                &effort_set(n, &profile_id, Some(2), Some(wrong)),
            )
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidRequest, "{wrong:?}");
        }
        assert_eq!(effort_of(&office), (Some("xhigh".into()), 2));

        // Every level is accepted; the last one stays across a rebuild from the files.
        for (n, level) in [(408, "low"), (409, "medium"), (410, "high"), (411, "max")] {
            call_c2::<AgentExecutionSet>(
                &office,
                CREATOR,
                &effort_set(n, &profile_id, None, Some(level)),
            )
            .unwrap();
            assert_eq!(effort_of(&office).0.as_deref(), Some(level));
        }
        drop(office);
        let _ = std::fs::remove_dir_all(site.runtime_folder());
        let office = site.open(engine.clone()).unwrap();
        assert_eq!(effort_of(&office), (Some("max".into()), 6));

        // A full replacement without an effort clears it: no key in the file any more.
        call_c2::<AgentExecutionSet>(
            &office,
            CREATOR,
            &effort_set(412, &profile_id, Some(6), None),
        )
        .unwrap();
        assert_eq!(effort_of(&office), (None, 7));
        office.sync_store().unwrap();
        assert!(!execution_file(&site).contains("effort"));
        drop(office);
        let _ = std::fs::remove_dir_all(site.runtime_folder());
        let office = site.open(engine.clone()).unwrap();
        assert_eq!(effort_of(&office), (None, 7));
        seen.push(execution_file(&site).replace(&profile_id, "<profile_id>"));
    }
    // Both engines leave the same `execution.md` behind (up to each office's minted profile ID).
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0], seen[1]);
}

/// TASK-155: an agent's folder and home are made owner-only even when they already existed
/// more open (an earlier build, a `0002` mask), and a link in the home's place is refused,
/// never followed.
#[test]
fn an_existing_open_agent_home_is_made_owner_only_and_a_linked_one_is_refused() {
    let site = Site::new();
    let office = site.provision(org_office::EngineChoice::Memory).unwrap();
    let mode = |path: &std::path::Path| {
        std::fs::symlink_metadata(path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    let home = office.agent_private_home_path(AGENT_1);
    let agent = home.parent().unwrap().to_path_buf();
    std::fs::create_dir_all(&home).unwrap();
    for dir in [&agent, &home] {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o775)).unwrap();
    }
    std::fs::write(home.join("notes.md"), b"x").unwrap();
    std::fs::set_permissions(
        home.join("notes.md"),
        std::fs::Permissions::from_mode(0o664),
    )
    .unwrap();
    assert_eq!(office.ensure_private_home(AGENT_1).unwrap(), home);
    assert_eq!(mode(&agent), 0o700);
    assert_eq!(mode(&home), 0o700);
    // What the agent wrote inside keeps its own mode: the folder is the boundary.
    assert_eq!(mode(&home.join("notes.md")), 0o664);

    let other_home = office.agent_private_home_path(AGENT_2);
    let outside = site.root.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(other_home.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &other_home).unwrap();
    assert!(office.ensure_private_home(AGENT_2).is_err());
    assert_eq!(mode(&outside), 0o755, "a linked home is never followed");
}

const LIMIT_REQ_1: &str = "01900000-0000-7000-8000-000000000201";
const LIMIT_REQ_2: &str = "01900000-0000-7000-8000-000000000202";
const LIMIT_REQ_3: &str = "01900000-0000-7000-8000-000000000203";
const LIMIT_REQ_4: &str = "01900000-0000-7000-8000-000000000204";

/// TASK-210 AC #2: Team leads can request a durable `team.max_members` increase routed to their
/// manager (reporting manager -> ancestor person lead -> owner). Manager approval atomically
/// raises `max_members`; denial closes without mutating the team; unauthorized requesters,
/// unauthorized approvers, and self-approval fail closed; `MoveTeam` relocates request files;
/// SQLite and Memory parity holds across rebuild.
#[test]
fn task210_team_limit_request_approval_denial_hierarchy_relocation_and_parity() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();

        // Build hierarchy: TOP_TEAM -> TEAM_A (lead = PERSON_ADA) -> TEAM_SUB (lead = AGENT_1)
        // plus sibling TEAM_B (lead = PERSON_BOB) and unprivileged PERSON_EVE in TEAM_B.
        let create = |n, name: &str, parent: &str| {
            org_write(
                &office,
                CREATOR,
                OrgCommand::TeamCreate(TeamCreateParams {
                    command_id: cmd_id(n),
                    slug: None,
                    name: name.into(),
                    owner_team_id: Some(parent.into()),
                }),
            )
            .unwrap()
        };
        let team_a = create(500, "Platform", TOP_TEAM);
        let team_sub = create(501, "Runtime", team_a.as_str());
        let team_b = create(502, "Design", TOP_TEAM);
        let create = |n, name: &str, handle: &str, home: &str| {
            org_write(
                &office,
                CREATOR,
                OrgCommand::MemberAddPerson(MemberAddPersonParams {
                    command_id: cmd_id(n),
                    name: name.into(),
                    handle: Some(handle.into()),
                    home_team_id: Some(home.into()),
                    contact: None,
                }),
            )
            .unwrap()
        };
        let person_ada = create(503, "Ada", "ada", team_a.as_str());
        let person_bob = create(504, "Bob", "bob", team_b.as_str());
        let person_eve = create(505, "Eve", "eve", team_b.as_str());
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(506),
                team_id: team_a.as_str().into(),
                expected_version: 1,
                lead_member_id: Some(person_ada.as_str().into()),
            }),
        );
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(507),
                team_id: team_b.as_str().into(),
                expected_version: 1,
                lead_member_id: Some(person_bob.as_str().into()),
            }),
        );
        call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(508),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                home_team_id: team_sub.as_str().into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Lead Bot".into(),
                    handle: "leadbot".into(),
                    ..HireProposalWire::default()
                },
                reason: "Leads Runtime".into(),
            },
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(509),
                team_id: team_sub.as_str().into(),
                expected_version: 1,
                lead_member_id: Some(AGENT_1.into()),
            }),
        );

        // Unauthorized requester (non-lead Eve, wrong-team lead Bob) fails closed.
        for (n, actor) in [(510, person_eve.as_str()), (511, person_bob.as_str())] {
            let err = call_c2::<TeamLimitRequestCreate>(
                &office,
                actor,
                &TeamLimitRequestCreateParams {
                    command_id: cmd_id(n),
                    request_id: LIMIT_REQ_1.into(),
                    team_id: team_sub.as_str().into(),
                    requested_max_members: 10,
                    reason: "Need more agents".into(),
                },
            )
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::NotAuthorized, "{actor}");
        }

        // Invalid limits (0, 101, <= current default 6) rejected.
        for (n, bad_limit) in [(512, 0), (513, 101), (514, 6), (515, 5)] {
            let err = call_c2::<TeamLimitRequestCreate>(
                &office,
                AGENT_1,
                &TeamLimitRequestCreateParams {
                    command_id: cmd_id(n),
                    request_id: LIMIT_REQ_1.into(),
                    team_id: team_sub.as_str().into(),
                    requested_max_members: bad_limit,
                    reason: "Invalid".into(),
                },
            )
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidRequest, "limit={bad_limit}");
        }

        // 1. Agent lead of TEAM_SUB requests increase -> routed to parent team lead Ada.
        let created: TeamLimitRequestOpResult = call_c2::<TeamLimitRequestCreate>(
            &office,
            AGENT_1,
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(516),
                request_id: LIMIT_REQ_1.into(),
                team_id: team_sub.as_str().into(),
                requested_max_members: 12,
                reason: "Adding specialists".into(),
            },
        )
        .unwrap();
        assert_eq!(created.state, "pending");
        assert_eq!(created.approver_employee_id, person_ada.as_str());
        assert_eq!(created.revision, 1);
        assert!(created.team_revision.is_none());

        // Visibility scoping: unrelated Eve sees nothing; requester, Ada, and owner see it.
        let eve_list: TeamLimitRequestListResult = call_c2::<TeamLimitRequestList>(
            &office,
            person_eve.as_str(),
            &TeamLimitRequestListParams::default(),
        )
        .unwrap();
        assert!(eve_list.requests.is_empty(), "unrelated caller leaked reqs");
        for viewer in [AGENT_1, person_ada.as_str(), CREATOR] {
            let seen: TeamLimitRequestListResult = call_c2::<TeamLimitRequestList>(
                &office,
                viewer,
                &TeamLimitRequestListParams {
                    team_id: Some(team_sub.as_str().into()),
                    state: Some("pending".into()),
                    approver_employee_id: None,
                },
            )
            .unwrap();
            assert_eq!(seen.requests.len(), 1, "viewer={viewer}");
            assert_eq!(seen.requests[0].id, LIMIT_REQ_1);
        }

        // Unauthorized approvers (agent self-approval, sibling lead Bob, Eve) fail closed.
        for (n, actor) in [
            (517, AGENT_1),
            (518, person_bob.as_str()),
            (519, person_eve.as_str()),
        ] {
            let err = call_c2::<TeamLimitRequestDecide>(
                &office,
                actor,
                &TeamLimitRequestDecideParams {
                    command_id: cmd_id(n),
                    request_id: LIMIT_REQ_1.into(),
                    expected_version: 1,
                    approve: true,
                    reason: None,
                },
            )
            .unwrap_err();
            assert_eq!(err.code, ErrorCode::NotAuthorized, "approver={actor}");
        }

        // Stale expected_version fails with Conflict.
        let stale = call_c2::<TeamLimitRequestDecide>(
            &office,
            person_ada.as_str(),
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(520),
                request_id: LIMIT_REQ_1.into(),
                expected_version: 99,
                approve: true,
                reason: None,
            },
        )
        .unwrap_err();
        assert_eq!(stale.code, ErrorCode::Conflict);

        // Parent team lead Ada approves -> team.max_members rises to 12 atomically!
        let approved = call_c2::<TeamLimitRequestDecide>(
            &office,
            person_ada.as_str(),
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(521),
                request_id: LIMIT_REQ_1.into(),
                expected_version: 1,
                approve: true,
                reason: Some("Approved for Q4".into()),
            },
        )
        .unwrap();
        assert_eq!(approved.state, "approved");
        assert_eq!(approved.revision, 2);
        assert_eq!(approved.team_revision, Some(3));
        assert_eq!(
            snapshot(&office)
                .teams
                .iter()
                .find(|t| t.id == team_sub.as_str())
                .unwrap()
                .version,
            3
        );
        // Proves TEAM_SUB's durable max_members is now 12 (requesting 12 fails with current=12).
        let already_12 = call_c2::<TeamLimitRequestCreate>(
            &office,
            AGENT_1,
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(530),
                request_id: LIMIT_REQ_4.into(),
                team_id: team_sub.as_str().into(),
                requested_max_members: 12,
                reason: "Check new limit".into(),
            },
        )
        .unwrap_err();
        assert_eq!(already_12.code, ErrorCode::InvalidRequest);
        assert!(
            already_12.message.contains("(12)"),
            "expected current max_members=12: {}",
            already_12.message
        );

        // Already-decided terminal request cannot be decided again (Conflict).
        let again = call_c2::<TeamLimitRequestDecide>(
            &office,
            CREATOR,
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(522),
                request_id: LIMIT_REQ_1.into(),
                expected_version: 2,
                approve: false,
                reason: None,
            },
        )
        .unwrap_err();
        assert_eq!(again.code, ErrorCode::Conflict);

        // 2. Denial flow + reporting manager routing: set Bob as Ada's reporting manager;
        // Ada (person lead of TEAM_A) requests increase -> routed to Bob, Ada CANNOT self-approve!
        org_write(
            &office,
            CREATOR,
            OrgCommand::MemberSetReportsTo(MemberSetReportsToParams {
                command_id: cmd_id(523),
                member_id: person_ada.as_str().into(),
                expected_version: 1,
                reports_to_member_id: Some(person_bob.as_str().into()),
            }),
        );
        let req2 = call_c2::<TeamLimitRequestCreate>(
            &office,
            person_ada.as_str(),
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(524),
                request_id: LIMIT_REQ_2.into(),
                team_id: team_a.as_str().into(),
                requested_max_members: 15,
                reason: "Grow Platform".into(),
            },
        )
        .unwrap();
        assert_eq!(req2.approver_employee_id, person_bob.as_str());

        // Person requester cannot self-approve their own request!
        let self_approve = call_c2::<TeamLimitRequestDecide>(
            &office,
            person_ada.as_str(),
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(525),
                request_id: LIMIT_REQ_2.into(),
                expected_version: 1,
                approve: true,
                reason: None,
            },
        )
        .unwrap_err();
        assert_eq!(self_approve.code, ErrorCode::NotAuthorized);

        // Reporting manager Bob denies -> closed without changing TEAM_A max_members (still 7).
        let denied = call_c2::<TeamLimitRequestDecide>(
            &office,
            person_bob.as_str(),
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(526),
                request_id: LIMIT_REQ_2.into(),
                expected_version: 1,
                approve: false,
                reason: Some("Split into sub-teams instead".into()),
            },
        )
        .unwrap();
        assert_eq!(denied.state, "denied");
        assert!(denied.team_revision.is_none());
        assert_eq!(
            snapshot(&office)
                .teams
                .iter()
                .find(|t| t.id == team_a.as_str())
                .unwrap()
                .version,
            2,
            "denial must not bump team revision"
        );
        // Proves TEAM_A's durable max_members is still 6 after denial.
        let still_6 = call_c2::<TeamLimitRequestCreate>(
            &office,
            person_ada.as_str(),
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(531),
                request_id: LIMIT_REQ_3.into(),
                team_id: team_a.as_str().into(),
                requested_max_members: 6,
                reason: "Check unchanged limit".into(),
            },
        )
        .unwrap_err();
        assert_eq!(still_6.code, ErrorCode::InvalidRequest);
        assert!(
            still_6.message.contains("(6)"),
            "expected unchanged max_members=6: {}",
            still_6.message
        );

        // 3. Owner fallback routing: Bob leads TEAM_B (parent TOP_TEAM has no person lead, Bob has no reports_to)
        // -> routed to CREATOR (owner).
        let req3 = call_c2::<TeamLimitRequestCreate>(
            &office,
            person_bob.as_str(),
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(527),
                request_id: LIMIT_REQ_3.into(),
                team_id: team_b.as_str().into(),
                requested_max_members: 9,
                reason: "Design growth".into(),
            },
        )
        .unwrap();
        assert_eq!(req3.approver_employee_id, CREATOR);

        // 4. MoveTeam relocates limit-requests/<id>.yaml cleanly and survives rebuild!
        let _req4 = call_c2::<TeamLimitRequestCreate>(
            &office,
            AGENT_1,
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(528),
                request_id: LIMIT_REQ_4.into(),
                team_id: team_sub.as_str().into(),
                requested_max_members: 16,
                reason: "Pre-move request".into(),
            },
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamMove(TeamMoveParams {
                command_id: cmd_id(529),
                team_id: team_sub.as_str().into(),
                expected_version: 3,
                owner_team_id: Some(team_b.as_str().into()),
            }),
        );
        drop(office);
        let _ = std::fs::remove_dir_all(site.runtime_folder());
        let reopened = site.open(engine).unwrap();
        let listed = call_c2::<TeamLimitRequestList>(
            &reopened,
            CREATOR,
            &TeamLimitRequestListParams {
                team_id: Some(team_sub.as_str().into()),
                state: None,
                approver_employee_id: None,
            },
        )
        .unwrap();
        assert_eq!(
            listed.requests.len(),
            2,
            "both requests survive MoveTeam + rebuild"
        );
        assert!(listed
            .requests
            .iter()
            .any(|r| r.id == LIMIT_REQ_1 && r.state == "approved"));
        assert!(listed
            .requests
            .iter()
            .any(|r| r.id == LIMIT_REQ_4 && r.state == "pending"));
    }
}

/// TASK-210 AC #3: Full-team refusals on hire (`hr.hire`, `hr.hire.draft`) and move
/// (`member.agent_move`) preserve `max_members` and return rich actionable hints naming
/// (1) caller-authorized open-capacity teams, (2) creating a sub-team, and (3) raising or
/// requesting a limit increase — without leaking unauthorized sibling teams to non-owners.
#[test]
fn task210_full_team_hire_and_move_surface_actionable_hints_without_leaking_unauthorized_teams() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();

        let create = |n, name: &str, parent: &str| {
            org_write(
                &office,
                CREATOR,
                OrgCommand::TeamCreate(TeamCreateParams {
                    command_id: cmd_id(n),
                    slug: None,
                    name: name.into(),
                    owner_team_id: Some(parent.into()),
                }),
            )
            .unwrap()
        };
        let team_a = create(600, "Platform", TOP_TEAM);
        let team_sub = create(601, "Platform Sub", team_a.as_str());
        let team_b = create(602, "Secret Sibling", TOP_TEAM);
        let person_ada = org_write(
            &office,
            CREATOR,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: cmd_id(603),
                name: "Ada".into(),
                handle: Some("ada".into()),
                home_team_id: Some(team_a.as_str().into()),
                contact: None,
            }),
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(604),
                team_id: team_a.as_str().into(),
                expected_version: 1,
                lead_member_id: Some(person_ada.as_str().into()),
            }),
        );
        call_c2::<MemberSetMayHire>(
            &office,
            CREATOR,
            &MemberSetMayHireParams {
                command_id: cmd_id(605),
                member_id: person_ada.as_str().into(),
                expected_version: 1,
                may_hire: true,
            },
        )
        .unwrap();
        // Cap TEAM_A at 1 (Ada is already in TEAM_A -> full!).
        call_c2::<TeamSetMaxMembers>(
            &office,
            CREATOR,
            &TeamSetMaxMembersParams {
                command_id: cmd_id(606),
                team_id: team_a.as_str().into(),
                expected_version: 2,
                max_members: 1,
            },
        )
        .unwrap();

        // 1. Owner hiring into full TEAM_A gets all 3 actionable steps including open teams.
        let owner_hire_err = call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(607),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                home_team_id: team_a.as_str().into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Bot One".into(),
                    handle: "bot1".into(),
                    ..HireProposalWire::default()
                },
                reason: "Full team hire".into(),
            },
        )
        .unwrap_err();
        assert_eq!(owner_hire_err.code, ErrorCode::InvalidRequest);
        assert!(owner_hire_err.message.contains("max_members"));
        let hint = owner_hire_err.hint().expect("actionable full-team hint");
        assert!(
            hint.contains("Platform Sub"),
            "expected open sub-team: {hint}"
        );
        assert!(
            hint.contains("Secret Sibling"),
            "owner sees open sibling: {hint}"
        );
        assert!(
            hint.contains(&format!("team create --parent-team-id {team_a}")),
            "expected sub-team command: {hint}"
        );
        assert!(
            hint.contains(&format!("team set-limit --team {team_a}")),
            "expected direct set-limit command: {hint}"
        );

        // 2. Non-owner lead Ada drafting into full TEAM_A sees ONLY her authorized open sub-team
        //    (`Platform Sub`), NEVER the unauthorized sibling team (`Secret Sibling`)!
        let ada_draft_err = call_c2::<HrHireDraft>(
            &office,
            person_ada.as_str(),
            &HrHireDraftParams {
                command_id: cmd_id(608),
                request_id: REQ_2.into(),
                home_team_id: team_a.as_str().into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Bot Two".into(),
                    handle: "bot2".into(),
                    ..HireProposalWire::default()
                },
                reason: "Scoped lead draft".into(),
            },
        )
        .unwrap_err();
        assert_eq!(ada_draft_err.code, ErrorCode::InvalidRequest);
        let ada_hint = ada_draft_err.hint().expect("scoped lead hint");
        assert!(
            ada_hint.contains("Platform Sub"),
            "lead should see open sub-team in her subtree: {ada_hint}"
        );
        assert!(
            !ada_hint.contains("Secret Sibling") && !ada_hint.contains(team_b.as_str()),
            "must NEVER leak unauthorized sibling team to non-owner lead: {ada_hint}"
        );
        assert!(ada_hint.contains(&format!(
            "Ask the organization owner to create a sub-team: `team create --parent-team-id {team_a}"
        )));
        assert!(ada_hint.contains(&format!("team request-limit --team {team_a}")));

        // 3. Moving an existing agent from TEAM_SUB into full TEAM_A also returns actionable hint.
        call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(609),
                request_id: REQ_3.into(),
                employee_id: AGENT_2.into(),
                home_team_id: team_sub.as_str().into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Mover".into(),
                    handle: "mover".into(),
                    ..HireProposalWire::default()
                },
                reason: "Will try moving into full team_a.as_str()".into(),
            },
        )
        .unwrap();
        let move_err = call_c2::<AgentMove>(
            &office,
            CREATOR,
            &AgentMoveParams {
                command_id: cmd_id(610),
                member_id: AGENT_2.into(),
                expected_version: 1,
                to_team_id: team_a.as_str().into(),
            },
        )
        .unwrap_err();
        assert_eq!(move_err.code, ErrorCode::InvalidRequest);
        assert!(move_err.message.contains("max_members"));
        let move_hint = move_err.hint().expect("actionable move hint");
        assert!(
            move_hint.contains("Teams with open capacity:") && move_hint.contains("Platform Sub"),
            "{move_hint}"
        );
        assert!(move_hint.contains(&format!("team create --parent-team-id {team_a}")));
        assert!(move_hint.contains(&format!("team set-limit --team {team_a}")));
    }
}

/// TASK-210 Pass-2 adversarial tests:
/// - Removed lead reassigned to unrelated manager Bob -> Bob gets `NotAuthorized` (no lateral escalation).
/// - Offboarded lead -> former `reports_to` manager gets `NotAuthorized`.
/// - `reports_to` manager switched from Bob to Carol -> Bob gets `NotAuthorized`, Carol succeeds.
/// - Owner submitting `team.limit_request.create` is rejected with direct `team set-limit` hint.
/// - Approved `team.limit_request.decide` emits `OrgChange::TeamUpserted` on `OrgFeed`.
#[test]
fn task210_limit_request_stale_reports_to_owner_submit_and_org_feed() {
    const LIMIT_REQ_A: &str = "01900000-0000-7000-8000-000000000771";
    const LIMIT_REQ_B: &str = "01900000-0000-7000-8000-000000000772";
    const LIMIT_REQ_C: &str = "01900000-0000-7000-8000-000000000773";
    const LIMIT_REQ_OWNER: &str = "01900000-0000-7000-8000-000000000774";
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        let create = |n, name: &str| {
            org_write(
                &office,
                CREATOR,
                OrgCommand::TeamCreate(TeamCreateParams {
                    command_id: cmd_id(n),
                    slug: None,
                    name: name.into(),
                    owner_team_id: Some(TOP_TEAM.into()),
                }),
            )
            .unwrap()
        };
        let team_a = create(700, "Alpha");
        let team_b = create(701, "Beta");
        let create = |n, name: &str, handle: &str, team: &str| {
            org_write(
                &office,
                CREATOR,
                OrgCommand::MemberAddPerson(MemberAddPersonParams {
                    command_id: cmd_id(n),
                    name: name.into(),
                    handle: Some(handle.into()),
                    home_team_id: Some(team.into()),
                    contact: None,
                }),
            )
            .unwrap()
        };
        let person_ada = create(702, "Ada", "ada", team_a.as_str());
        let person_bob = create(703, "Bob", "bob", team_b.as_str());
        let person_carol = create(704, "Carol", "carol", team_b.as_str());
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(705),
                team_id: team_a.as_str().into(),
                expected_version: 1,
                lead_member_id: Some(person_ada.as_str().into()),
            }),
        );
        // 1. Owner cannot submit a self-limit request on a team they lead (`TOP_TEAM`).
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(706),
                team_id: TOP_TEAM.into(),
                expected_version: 1,
                lead_member_id: Some(CREATOR.into()),
            }),
        );
        let owner_req_err = call_c2::<TeamLimitRequestCreate>(
            &office,
            CREATOR,
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(707),
                request_id: LIMIT_REQ_OWNER.into(),
                team_id: TOP_TEAM.into(),
                requested_max_members: 10,
                reason: "Owner direct".into(),
            },
        )
        .unwrap_err();
        assert_eq!(owner_req_err.code, ErrorCode::InvalidRequest);
        assert!(owner_req_err
            .hint()
            .is_some_and(|h| h.contains("team set-limit")));

        // 2. Ada reports to Bob and opens LIMIT_REQ_A; then manager switches Bob -> Carol.
        org_write(
            &office,
            CREATOR,
            OrgCommand::MemberSetReportsTo(MemberSetReportsToParams {
                command_id: cmd_id(708),
                member_id: person_ada.as_str().into(),
                expected_version: 1,
                reports_to_member_id: Some(person_bob.as_str().into()),
            }),
        );
        call_c2::<TeamLimitRequestCreate>(
            &office,
            person_ada.as_str(),
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(709),
                request_id: LIMIT_REQ_A.into(),
                team_id: team_a.as_str().into(),
                requested_max_members: 10,
                reason: "Switch manager test".into(),
            },
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::MemberSetReportsTo(MemberSetReportsToParams {
                command_id: cmd_id(710),
                member_id: person_ada.as_str().into(),
                expected_version: 2,
                reports_to_member_id: Some(person_carol.as_str().into()),
            }),
        );
        // Former manager Bob must now be refused; live manager Carol succeeds and emits TeamUpserted.
        let bob_err = call_c2::<TeamLimitRequestDecide>(
            &office,
            person_bob.as_str(),
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(711),
                request_id: LIMIT_REQ_A.into(),
                expected_version: 1,
                approve: true,
                reason: None,
            },
        )
        .unwrap_err();
        assert_eq!(bob_err.code, ErrorCode::NotAuthorized);
        let feed_before = office
            .org_changes_after(0, 100)
            .unwrap()
            .last()
            .map_or(0, |c| c.position.seq);
        call_c2::<TeamLimitRequestDecide>(
            &office,
            person_carol.as_str(),
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(712),
                request_id: LIMIT_REQ_A.into(),
                expected_version: 1,
                approve: true,
                reason: Some("Live manager approved".into()),
            },
        )
        .unwrap();
        let new_changes = office.org_changes_after(feed_before, 100).unwrap();
        assert!(
            new_changes
                .iter()
                .any(|ev| ev.changes.iter().any(|c| matches!(
                    c,
                    org_proto::org::OrgChange::TeamUpserted { team }
                        if team.id == team_a.as_str() && team.version == 3
                ))),
            "approved limit decision must emit TeamUpserted on OrgFeed: {new_changes:?}"
        );

        // 3. Ada opens LIMIT_REQ_B, then loses TEAM_A lead and reports to Bob -> Bob MUST be refused.
        call_c2::<TeamLimitRequestCreate>(
            &office,
            person_ada.as_str(),
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(713),
                request_id: LIMIT_REQ_B.into(),
                team_id: team_a.as_str().into(),
                requested_max_members: 14,
                reason: "Removed lead test".into(),
            },
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(714),
                team_id: team_a.as_str().into(),
                expected_version: 3,
                lead_member_id: None,
            }),
        );
        org_write(
            &office,
            CREATOR,
            OrgCommand::MemberSetReportsTo(MemberSetReportsToParams {
                command_id: cmd_id(715),
                member_id: person_ada.as_str().into(),
                expected_version: 3,
                reports_to_member_id: Some(person_bob.as_str().into()),
            }),
        );
        let stale_bob = call_c2::<TeamLimitRequestDecide>(
            &office,
            person_bob.as_str(),
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(716),
                request_id: LIMIT_REQ_B.into(),
                expected_version: 1,
                approve: true,
                reason: None,
            },
        )
        .unwrap_err();
        assert_eq!(stale_bob.code, ErrorCode::NotAuthorized);

        // 4. Agent lead opens LIMIT_REQ_C while reporting to Bob, then is offboarded -> Bob refused.
        call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(717),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                home_team_id: team_a.as_str().into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Lead Bot".into(),
                    handle: "leadbot".into(),
                    reports_to_employee_id: Some(person_bob.as_str().into()),
                    ..HireProposalWire::default()
                },
                reason: "Agent lead".into(),
            },
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(718),
                team_id: team_a.as_str().into(),
                expected_version: 4,
                lead_member_id: Some(AGENT_1.into()),
            }),
        );
        call_c2::<TeamLimitRequestCreate>(
            &office,
            AGENT_1,
            &TeamLimitRequestCreateParams {
                command_id: cmd_id(719),
                request_id: LIMIT_REQ_C.into(),
                team_id: team_a.as_str().into(),
                requested_max_members: 18,
                reason: "Offboarded lead test".into(),
            },
        )
        .unwrap();
        call_c2::<AgentOffboard>(
            &office,
            CREATOR,
            &AgentOffboardParams {
                command_id: cmd_id(720),
                member_id: AGENT_1.into(),
                expected_version: 1,
            },
        )
        .unwrap();
        let offboard_bob = call_c2::<TeamLimitRequestDecide>(
            &office,
            person_bob.as_str(),
            &TeamLimitRequestDecideParams {
                command_id: cmd_id(721),
                request_id: LIMIT_REQ_C.into(),
                expected_version: 1,
                approve: true,
                reason: None,
            },
        )
        .unwrap_err();
        assert_eq!(offboard_bob.code, ErrorCode::NotAuthorized);
    }
}

fn create_execution_test_profile(office: &Office) -> String {
    call_c2::<ProviderConnectionCreate>(
        office,
        CREATOR,
        &ProviderConnectionCreateParams {
            command_id: cmd_id(400),
            key: "claude-main".into(),
            name: "Claude Main".into(),
            provider_type: "anthropic".into(),
            auth_mode: "api_key".into(),
            subscription_identity: None,
            runtime_driver: "claude-code".into(),
            endpoint_url: None,
            max_concurrent_turns: 1,
        },
    )
    .unwrap()
    .default_profile_id
}

#[test]
fn only_owner_changes_stdio_tools_and_omission_preserves_them() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        let profile_id = create_execution_test_profile(&office);
        let lead = org_write(
            &office,
            CREATOR,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: cmd_id(451),
                name: "Team Lead".into(),
                handle: Some("team-lead".into()),
                home_team_id: Some(TOP_TEAM.into()),
                contact: None,
            }),
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(452),
                team_id: TOP_TEAM.into(),
                expected_version: 1,
                lead_member_id: Some(lead.clone()),
            }),
        );
        let launcher =
            r#"{"kind":"stdio_mcp","name":"example","command":"/usr/bin/true","args":[]}"#;
        let mut proposal = base_proposal("Engineer", "engineer", &profile_id);
        let tools = vec![serde_json::from_str(launcher).unwrap()];
        proposal.tools_config = tools.clone();
        let hire = HrHireParams {
            command_id: cmd_id(453),
            request_id: REQ_1.into(),
            employee_id: AGENT_1.into(),
            home_team_id: TOP_TEAM.into(),
            role_id: None,
            proposal,
            reason: "Engineering".into(),
        };
        let denied = call_c2::<HrHire>(
            &office,
            &lead,
            &HrHireParams {
                command_id: cmd_id(459),
                ..hire.clone()
            },
        )
        .unwrap_err();
        assert_eq!(denied.code, ErrorCode::NotAuthorized);
        call_c2::<HrHire>(&office, CREATOR, &hire).unwrap();
        let get_tools = |office: &Office| {
            call_c2::<AgentExecutionGet>(
                office,
                CREATOR,
                &AgentExecutionGetParams {
                    employee_id: AGENT_1.into(),
                },
            )
            .unwrap()
            .tools_config
        };
        assert_eq!(get_tools(&office), tools);
        let mut tools = tools;
        tools[0].name = "replacement".into();
        let set = |n, tools_config| AgentExecutionSetParams {
            tools_config,
            ..effort_set(n, &profile_id, None, None)
        };
        let denied = call_c2::<AgentExecutionSet>(&office, &lead, &set(454, Some(tools.clone())))
            .unwrap_err();
        assert_eq!(denied.code, ErrorCode::NotAuthorized);
        call_c2::<AgentExecutionSet>(&office, CREATOR, &set(455, Some(tools.clone()))).unwrap();
        call_c2::<AgentExecutionSet>(&office, &lead, &set(456, None)).unwrap();
        let denied =
            call_c2::<AgentExecutionSet>(&office, &lead, &set(457, Some(vec![]))).unwrap_err();
        assert_eq!(denied.code, ErrorCode::NotAuthorized);
        drop(office);
        let _ = std::fs::remove_dir_all(site.runtime_folder());
        let office = site.open(engine.clone()).unwrap();
        assert_eq!(get_tools(&office), tools);
        call_c2::<AgentExecutionSet>(&office, CREATOR, &set(458, Some(vec![]))).unwrap();
        assert!(get_tools(&office).is_empty());
    }
}

/// TASK-421: `provider.connection.create` mints `connection_id` and `default_profile_id`
/// on the office, replays identical minted IDs for the same `command_id`, rejects client-chosen
/// entity IDs strictly (no fallback), and carries exact `field` attribution on every validation
/// refusal (including replayed refusals).
#[test]
fn provider_connection_create_mints_ids_idempotently_rejects_client_ids_and_names_fields() {
    use org_proto::providers::{ProviderConnectionList, ProviderConnectionListParams};

    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();

        let base = |n: u32| ProviderConnectionCreateParams {
            command_id: cmd_id(n),
            key: "claude-team".into(),
            name: "Claude Team".into(),
            provider_type: "anthropic".into(),
            auth_mode: "subscription_cli".into(),
            subscription_identity: Some("team@example.com".into()),
            runtime_driver: "claude".into(),
            endpoint_url: None,
            max_concurrent_turns: 2,
        };

        // 1. Client-supplied entity IDs are rejected strictly at param decode (no fallback).
        for extra_field in ["connection_id", "default_profile_id", "id"] {
            let raw = serde_json::json!({
                "id": 99,
                "method": ProviderConnectionCreate::METHOD,
                "params": {
                    "command_id": cmd_id(500),
                    extra_field: "01900000-0000-7000-8000-000000000999",
                    "key": "client-chosen",
                    "name": "Client Chosen",
                    "provider_type": "anthropic",
                    "auth_mode": "api_key",
                    "runtime_driver": "claude",
                    "max_concurrent_turns": 1
                }
            });
            let req: Request = serde_json::from_value(raw).unwrap();
            let err = office
                .dispatch_hiring_rpc(Some(CREATOR), &req)
                .unwrap()
                .into_result::<ProviderConnectionCreate>()
                .unwrap_err();
            match err {
                CallError::Api(api) => {
                    assert_eq!(api.code, ErrorCode::InvalidRequest, "{extra_field}")
                }
                other => panic!("expected InvalidRequest for {extra_field}, got {other:?}"),
            }
        }

        // 2. Office mints distinct UUIDv7 IDs; retrying the same command_id replays them verbatim.
        let first = call_c2::<ProviderConnectionCreate>(&office, CREATOR, &base(501)).unwrap();
        assert!(org_proto::is_uuid_v7(&first.connection_id));
        assert!(org_proto::is_uuid_v7(&first.default_profile_id));
        assert_ne!(first.connection_id, first.default_profile_id);
        assert_eq!(first.revision, 1);

        let replay = call_c2::<ProviderConnectionCreate>(&office, CREATOR, &base(501)).unwrap();
        assert_eq!(replay, first);

        let mut changed = base(501);
        changed.name = "Different Name".into();
        let reused = call_c2::<ProviderConnectionCreate>(&office, CREATOR, &changed).unwrap_err();
        assert_eq!(reused.code, ErrorCode::OperationReused);

        let conns = office
            .provider_connection_list(
                CREATOR,
                ProviderConnectionListParams {
                    include_archived: true,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(conns.connections.len(), 1);
        assert_eq!(conns.connections[0].id, first.connection_id);
        let profiles =
            call_c2::<ModelProfileList>(&office, CREATOR, &ModelProfileListParams {}).unwrap();
        assert_eq!(profiles.profiles.len(), 1);
        assert_eq!(profiles.profiles[0].id, first.default_profile_id);
        assert_eq!(
            profiles.profiles[0].generated_for_connection_id.as_deref(),
            Some(first.connection_id.as_str())
        );

        // 3. Every validation refusal attributes the exact offending wire field.
        let mut cases: Vec<(u32, ProviderConnectionCreateParams, ErrorCode, &str)> = Vec::new();
        let mut push_case = |n: u32,
                             mutate: fn(&mut ProviderConnectionCreateParams),
                             code: ErrorCode,
                             field: &'static str| {
            let mut p = base(n);
            p.key = format!("fresh-key-{n}");
            p.subscription_identity = Some(format!("fresh-{n}@example.com"));
            mutate(&mut p);
            cases.push((n, p, code, field));
        };
        push_case(
            510,
            |p| p.key = "bad\nkey".into(),
            ErrorCode::InvalidName,
            "key",
        );
        push_case(
            511,
            |p| p.name = "   ".into(),
            ErrorCode::InvalidName,
            "name",
        );
        push_case(
            512,
            |p| p.provider_type = "".into(),
            ErrorCode::InvalidRequest,
            "provider_type",
        );
        push_case(
            513,
            |p| p.auth_mode = "bogus".into(),
            ErrorCode::InvalidRequest,
            "auth_mode",
        );
        push_case(
            514,
            |p| p.runtime_driver = "\t".into(),
            ErrorCode::InvalidRequest,
            "runtime_driver",
        );
        push_case(
            515,
            |p| p.max_concurrent_turns = 0,
            ErrorCode::InvalidRequest,
            "max_concurrent_turns",
        );
        push_case(
            516,
            |p| p.max_concurrent_turns = 1001,
            ErrorCode::InvalidRequest,
            "max_concurrent_turns",
        );
        push_case(
            517,
            |p| p.subscription_identity = None,
            ErrorCode::InvalidRequest,
            "subscription_identity",
        );
        push_case(
            518,
            |p| p.endpoint_url = Some("http://example.com/v1".into()),
            ErrorCode::InvalidRequest,
            "endpoint_url",
        );
        push_case(
            519,
            |p| p.key = "claude-team".into(),
            ErrorCode::AlreadyExists,
            "key",
        );
        push_case(
            520,
            |p| p.subscription_identity = Some("team@example.com".into()),
            ErrorCode::AlreadyExists,
            "subscription_identity",
        );

        for (n, params, expected_code, expected_field) in cases {
            let err = call_c2::<ProviderConnectionCreate>(&office, CREATOR, &params).unwrap_err();
            assert_eq!(err.code, expected_code, "case {n} ({expected_field})");
            assert_eq!(
                err.field.as_deref(),
                Some(expected_field),
                "case {n} ({expected_field}): {err:?}"
            );
            // Stored OrgRejection replays preserve `field` on retry (except pre-admission auth_mode).
            if expected_field != "auth_mode" {
                let replayed =
                    call_c2::<ProviderConnectionCreate>(&office, CREATOR, &params).unwrap_err();
                assert_eq!(replayed.code, expected_code, "replay {n}");
                assert_eq!(
                    replayed.field.as_deref(),
                    Some(expected_field),
                    "replay {n}: {replayed:?}"
                );
            }
        }
        let _ = ProviderConnectionList::METHOD;
    }
}

/// TASK-460: `provider.connection.create` and `provider.connection.update` reject secret-shaped
/// strings in `key`, `name`, and `subscription_identity` without echoing the secret, and enforce
/// `^[a-z0-9][a-z0-9-]{1,47}$` on `key` with exact field attribution.
#[test]
fn provider_connection_create_and_update_reject_secret_shaped_and_invalid_slugs() {
    use org_proto::providers::{ProviderConnectionListParams, ProviderConnectionUpdateParams};

    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();

        let make_create =
            |n: u32, key: String, name: &str, sub: Option<&str>| ProviderConnectionCreateParams {
                command_id: cmd_id(n),
                key,
                name: name.into(),
                provider_type: "anthropic".into(),
                auth_mode: if sub.is_some() {
                    "subscription_cli".into()
                } else {
                    "api_key".into()
                },
                subscription_identity: sub.map(str::to_owned),
                runtime_driver: "claude".into(),
                endpoint_url: None,
                max_concurrent_turns: 1,
            };

        // 1. Secret-shaped keys are rejected with credential-in-slug guidance and zero echo.
        let secrets = [
            "sk-ant-api03-supersecretvalue999",
            "ghp_GitHubSecretToken1234567890",
            "AIzaSyGoogleSecretKey1234567890",
            "xoxb-1234567890-slack-secret",
            "  bEaReR bearer-secret-token-xyz  ",
        ];
        for (idx, secret) in secrets.iter().enumerate() {
            let params = make_create(
                600 + idx as u32,
                (*secret).to_owned(),
                "Normal Display Name",
                None,
            );
            let err = call_c2::<ProviderConnectionCreate>(&office, CREATOR, &params).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidName, "secret {secret:?}");
            assert_eq!(err.field.as_deref(), Some("key"), "secret {secret:?}");
            assert!(
                err.message.contains("encrypted host vault"),
                "expected vault hint for {secret:?}, got: {}",
                err.message
            );
            assert!(
                !err.message.contains(secret.trim()),
                "refusal echoed secret {secret:?}: {}",
                err.message
            );
        }

        // 2. Non-conforming slug formats (length 1, length 49, uppercase, underscore, space, leading hyphen).
        let len_49 = "a".repeat(49);
        let bad_slugs = [
            "a",
            len_49.as_str(),
            "Claude-Team",
            "claude_team",
            "claude team",
            "-claude",
        ];
        for (idx, bad) in bad_slugs.iter().enumerate() {
            let params = make_create(
                620 + idx as u32,
                (*bad).to_owned(),
                "Normal Display Name",
                None,
            );
            let err = call_c2::<ProviderConnectionCreate>(&office, CREATOR, &params).unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidName, "bad slug {bad:?}");
            assert_eq!(err.field.as_deref(), Some("key"), "bad slug {bad:?}");
            assert!(
                !err.message.contains("encrypted host vault"),
                "format error should not claim credential for {bad:?}: {}",
                err.message
            );
        }

        // 3. Secret-shaped `name` and `subscription_identity` are rejected with field attribution and zero echo.
        let bad_name_secret = "sk-ant-name-secret-value-42";
        let err = call_c2::<ProviderConnectionCreate>(
            &office,
            CREATOR,
            &make_create(640, "valid-slug-1".into(), bad_name_secret, None),
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidName);
        assert_eq!(err.field.as_deref(), Some("name"));
        assert!(err.message.contains("encrypted host vault"));
        assert!(!err.message.contains(bad_name_secret));

        let bad_sub_secret = "ghp_SubSecretTokenValue42";
        let err = call_c2::<ProviderConnectionCreate>(
            &office,
            CREATOR,
            &make_create(
                641,
                "valid-slug-2".into(),
                "Claude Team (HQ)",
                Some(bad_sub_secret),
            ),
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidName);
        assert_eq!(err.field.as_deref(), Some("subscription_identity"));
        assert!(err.message.contains("encrypted host vault"));
        assert!(!err.message.contains(bad_sub_secret));

        // 4. Valid boundary slugs (len 2 and len 48) with normal display names succeed.
        let min_slug = call_c2::<ProviderConnectionCreate>(
            &office,
            CREATOR,
            &make_create(650, "a1".into(), "Claude Team (HQ)", None),
        )
        .unwrap();
        let max_slug_str = format!("a{}", "b".repeat(47));
        assert_eq!(max_slug_str.len(), 48);
        let _max_slug = call_c2::<ProviderConnectionCreate>(
            &office,
            CREATOR,
            &make_create(651, max_slug_str, "Max Length Slug Pool", None),
        )
        .unwrap();

        // 5. `provider.connection.update` rejects secret-shaped `name` with `field: "name"` and zero echo.
        for (idx, secret_name) in [
            "sk-ant-update-secret-777",
            "  BEARER update-secret-token-888  ",
        ]
        .iter()
        .enumerate()
        {
            let err = office
                .provider_connection_update(
                    CREATOR,
                    ProviderConnectionUpdateParams {
                        command_id: cmd_id(660 + idx as u32),
                        connection_id: min_slug.connection_id.clone(),
                        expected_version: min_slug.revision,
                        name: Some((*secret_name).to_owned()),
                        endpoint_url: None,
                        clear_endpoint_url: false,
                        enabled: None,
                        archived: None,
                        max_concurrent_turns: None,
                    },
                )
                .unwrap()
                .unwrap_err();
            assert_eq!(err.code, ErrorCode::InvalidName);
            assert_eq!(err.field.as_deref(), Some("name"));
            assert!(err.message.contains("encrypted host vault"));
            assert!(!err.message.contains(secret_name.trim()));
        }

        // Normal display-name update succeeds and persists.
        let updated = office
            .provider_connection_update(
                CREATOR,
                ProviderConnectionUpdateParams {
                    command_id: cmd_id(670),
                    connection_id: min_slug.connection_id.clone(),
                    expected_version: min_slug.revision,
                    name: Some("Claude Team Renamed (HQ)".into()),
                    endpoint_url: None,
                    clear_endpoint_url: false,
                    enabled: None,
                    archived: None,
                    max_concurrent_turns: None,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(updated.revision, min_slug.revision + 1);
        let listed = office
            .provider_connection_list(
                CREATOR,
                ProviderConnectionListParams {
                    include_archived: true,
                },
            )
            .unwrap()
            .unwrap();
        let conn = listed
            .connections
            .iter()
            .find(|c| c.id == min_slug.connection_id)
            .expect("connection exists");
        assert_eq!(conn.key, "a1");
        assert_eq!(conn.name, "Claude Team Renamed (HQ)");
    }
}

#[test]
fn task333_57_hires_without_manager_default_to_tess_explicit_wins_and_clear_falls_back() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        let snap0 = snapshot(&office);
        let tess_id = snap0
            .members
            .iter()
            .find(|m| m.handle.as_deref() == Some("tess"))
            .expect("Tess seeded on org creation")
            .id
            .clone();

        // 1. One-shot hire with no manager defaults to Tess.
        let one_shot = call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(600),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Default One Shot".into(),
                    handle: "default-one-shot".into(),
                    ..HireProposalWire::default()
                },
                reason: "verify default manager".into(),
            },
        )
        .unwrap();
        assert_eq!(one_shot.state, "hired");
        // Idempotent replay with reused command_id returns the exact same result.
        let one_shot_replay = call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(600),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Default One Shot".into(),
                    handle: "default-one-shot".into(),
                    ..HireProposalWire::default()
                },
                reason: "verify default manager".into(),
            },
        )
        .unwrap();
        assert_eq!(one_shot_replay, one_shot);

        // 2. Two-step draft + confirm with no manager: draft stays None, confirm defaults to Tess.
        call_c2::<HrHireDraft>(
            &office,
            CREATOR,
            &HrHireDraftParams {
                command_id: cmd_id(601),
                request_id: REQ_2.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Default Two Step".into(),
                    handle: "default-two-step".into(),
                    ..HireProposalWire::default()
                },
                reason: "verify two-step default manager".into(),
            },
        )
        .unwrap();
        let req2_draft = call_c2::<HrHireInspect>(
            &office,
            CREATOR,
            &HrHireInspectParams {
                request_id: REQ_2.into(),
            },
        )
        .unwrap();
        assert_eq!(req2_draft.state, "drafting");
        assert_eq!(req2_draft.proposal.reports_to_employee_id, None);
        call_c2::<HrHireConfirm>(
            &office,
            CREATOR,
            &HrHireConfirmParams {
                command_id: cmd_id(602),
                request_id: REQ_2.into(),
                employee_id: AGENT_2.into(),
                expected_version: 1,
                fail_at_step: None,
            },
        )
        .unwrap();
        let req2_hired = call_c2::<HrHireInspect>(
            &office,
            CREATOR,
            &HrHireInspectParams {
                request_id: REQ_2.into(),
            },
        )
        .unwrap();
        assert_eq!(req2_hired.state, "hired");
        assert_eq!(
            req2_hired.proposal.reports_to_employee_id.as_deref(),
            Some(tess_id.as_str())
        );

        // 3. Explicit manager still wins.
        call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(603),
                request_id: REQ_3.into(),
                employee_id: AGENT_3.into(),
                home_team_id: TOP_TEAM.into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Explicit Manager".into(),
                    handle: "explicit-manager".into(),
                    reports_to_employee_id: Some(AGENT_1.into()),
                    ..HireProposalWire::default()
                },
                reason: "verify explicit manager wins".into(),
            },
        )
        .unwrap();

        let snap = snapshot(&office);
        let mgr_of = |id: &str| {
            snap.members
                .iter()
                .find(|m| m.id == id)
                .expect("member exists")
                .reports_to_member_id
                .clone()
        };
        assert_eq!(
            mgr_of(AGENT_1).as_deref(),
            Some(tess_id.as_str()),
            "one-shot hire without manager defaults to Tess"
        );
        assert_eq!(
            mgr_of(AGENT_2).as_deref(),
            Some(tess_id.as_str()),
            "two-step hire without manager defaults to Tess"
        );
        assert_eq!(
            mgr_of(AGENT_3).as_deref(),
            Some(AGENT_1),
            "explicit manager wins over Tess default"
        );

        // Recorded hire request proposals also reflect the resolved Tess manager.
        let req1 = call_c2::<HrHireInspect>(
            &office,
            CREATOR,
            &HrHireInspectParams {
                request_id: REQ_1.into(),
            },
        )
        .unwrap();
        assert_eq!(
            req1.proposal.reports_to_employee_id.as_deref(),
            Some(tess_id.as_str())
        );

        // 4. Clearing a manager later via AgentUpdate falls back to Tess.
        let upd = call_c2::<AgentUpdate>(
            &office,
            CREATOR,
            &AgentUpdateParams {
                command_id: cmd_id(604),
                member_id: AGENT_3.into(),
                expected_version: 1,
                name: None,
                role_id: None,
                clear_role_id: false,
                reports_to_member_id: None,
                clear_reports_to: true,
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
        assert_eq!(upd.revision, 2);
        let snap_after_clear = snapshot(&office);
        let agent3_mgr = snap_after_clear
            .members
            .iter()
            .find(|m| m.id == AGENT_3)
            .unwrap()
            .reports_to_member_id
            .clone();
        assert_eq!(
            agent3_mgr.as_deref(),
            Some(tess_id.as_str()),
            "clearing an agent's manager falls back to Tess"
        );

        // 5. Tess always reports to the owner: assigning her a manager is refused,
        // and clearing her manager keeps None.
        let tess_ver = snap_after_clear
            .members
            .iter()
            .find(|m| m.id == tess_id)
            .unwrap()
            .version;
        let tess_assign_err = call_c2::<AgentUpdate>(
            &office,
            CREATOR,
            &AgentUpdateParams {
                command_id: cmd_id(606),
                member_id: tess_id.clone(),
                expected_version: tess_ver,
                name: None,
                role_id: None,
                clear_role_id: false,
                reports_to_member_id: Some(AGENT_1.into()),
                clear_reports_to: false,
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
        .unwrap_err();
        assert_eq!(tess_assign_err.code, ErrorCode::InvalidRequest);
        call_c2::<AgentUpdate>(
            &office,
            CREATOR,
            &AgentUpdateParams {
                command_id: cmd_id(605),
                member_id: tess_id.clone(),
                expected_version: tess_ver,
                name: None,
                role_id: None,
                clear_role_id: false,
                reports_to_member_id: None,
                clear_reports_to: true,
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
        let snap_after_tess = snapshot(&office);
        let tess_mgr = snap_after_tess
            .members
            .iter()
            .find(|m| m.id == tess_id)
            .unwrap()
            .reports_to_member_id
            .clone();
        assert_eq!(tess_mgr, None, "Tess always reports to the owner (None)");
    }
}

#[test]
fn owner_ref_fail_closed_hire_auth_and_person_deactivate_by_handle() {
    for engine in engines() {
        let site = Site::new();
        let office = site.provision(engine.clone()).unwrap();
        let team_a = org_write(
            &office,
            CREATOR,
            OrgCommand::TeamCreate(TeamCreateParams {
                command_id: cmd_id(701),
                name: "Platform".into(),
                slug: None,
                owner_team_id: None,
            }),
        )
        .unwrap();
        let person_ada = org_write(
            &office,
            CREATOR,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: cmd_id(702),
                name: "Ada".into(),
                handle: Some("ada".into()),
                home_team_id: Some(team_a.as_str().into()),
                contact: None,
            }),
        )
        .unwrap();
        org_write(
            &office,
            CREATOR,
            OrgCommand::TeamSetLead(TeamSetLeadParams {
                command_id: cmd_id(703),
                team_id: team_a.as_str().into(),
                expected_version: 1,
                lead_member_id: Some(person_ada.as_str().into()),
            }),
        );

        // 1. `--reports-to @owner`, `owner`, and trimmed case-insensitive ` Me ` all resolve
        // against real org-office (even though `"owner"` is a reserved handle).
        call_c2::<HrHire>(
            &office,
            CREATOR,
            &HrHireParams {
                command_id: cmd_id(704),
                request_id: REQ_1.into(),
                employee_id: AGENT_1.into(),
                home_team_id: "platform".into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Owner Report Bot".into(),
                    handle: "ownerbot".into(),
                    reports_to_employee_id: Some(" @Owner ".into()),
                    ..HireProposalWire::default()
                },
                reason: "Reports directly to @owner".into(),
            },
        )
        .unwrap();
        let hired = office.load_employee(AGENT_1).unwrap().unwrap();
        assert_eq!(
            hired.reports_to_employee_id.as_ref().map(|id| id.as_str()),
            Some(CREATOR),
            "{engine:?}"
        );

        call_c2::<HrHireDraft>(
            &office,
            person_ada.as_str(),
            &HrHireDraftParams {
                command_id: cmd_id(705),
                request_id: REQ_2.into(),
                home_team_id: "platform".into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Draft Bot".into(),
                    handle: "draftbot".into(),
                    reports_to_employee_id: Some(" Me ".into()),
                    ..HireProposalWire::default()
                },
                reason: "Reports to me".into(),
            },
        )
        .unwrap();
        let drafted = call_c2::<HrHireInspect>(
            &office,
            CREATOR,
            &HrHireInspectParams {
                request_id: REQ_2.into(),
            },
        )
        .unwrap();
        assert_eq!(
            drafted.proposal.reports_to_employee_id.as_deref(),
            Some(person_ada.as_str()),
            "{engine:?}"
        );

        // 2. Fail-closed authorization order: an unauthorized caller (AGENT_1, may_hire=false)
        // and a non-owner lead (Ada) probing a nonexistent team slug both get unrecorded
        // NotAuthorized (HIRE_DENIED), never NotFound and never a recorded receipt.
        let unauth_cmd = cmd_id(706);
        let unauth_err = call_c2::<HrHire>(
            &office,
            AGENT_1,
            &HrHireParams {
                command_id: unauth_cmd.clone(),
                request_id: REQ_3.into(),
                employee_id: AGENT_2.into(),
                home_team_id: "no-such-secret-team".into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Blocked".into(),
                    handle: "blocked".into(),
                    ..HireProposalWire::default()
                },
                reason: "unauthorized probe".into(),
            },
        )
        .unwrap_err();
        assert_eq!(unauth_err.code, ErrorCode::NotAuthorized, "{engine:?}");
        assert_eq!(unauth_err.message, HIRE_DENIED, "{engine:?}");
        assert_eq!(
            office
                .operation(AGENT_1, &unauth_cmd)
                .unwrap()
                .unwrap_err()
                .code,
            ErrorCode::NotFound,
            "unauthorized hire probe must not leave a recorded receipt ({engine:?})"
        );

        let lead_probe_cmd = cmd_id(707);
        let lead_probe_err = call_c2::<HrHireDraft>(
            &office,
            person_ada.as_str(),
            &HrHireDraftParams {
                command_id: lead_probe_cmd.clone(),
                request_id: REQ_3.into(),
                home_team_id: "no-such-secret-team".into(),
                role_id: None,
                proposal: HireProposalWire {
                    name: "Blocked".into(),
                    handle: "blocked2".into(),
                    ..HireProposalWire::default()
                },
                reason: "lead probe".into(),
            },
        )
        .unwrap_err();
        assert_eq!(lead_probe_err.code, ErrorCode::NotAuthorized, "{engine:?}");
        assert_eq!(lead_probe_err.message, HIRE_DENIED, "{engine:?}");
        assert_eq!(
            office
                .operation(person_ada.as_str(), &lead_probe_cmd)
                .unwrap()
                .unwrap_err()
                .code,
            ErrorCode::NotFound,
            "non-owner missing-team probe must not leave a recorded receipt ({engine:?})"
        );

        // 3. `person deactivate` (`member.remove`) accepts `@handle` and `me`.
        let person_bob = org_write(
            &office,
            CREATOR,
            OrgCommand::MemberAddPerson(MemberAddPersonParams {
                command_id: cmd_id(708),
                name: "Bob".into(),
                handle: Some("bob".into()),
                home_team_id: Some(team_a.as_str().into()),
                contact: None,
            }),
        )
        .unwrap();
        let owner_remove_err = office
            .submit_org(
                CREATOR,
                OrgCommand::MemberRemove(org_proto::org::MemberRemoveParams {
                    command_id: cmd_id(709),
                    member_id: "me".into(),
                    expected_version: 1,
                }),
            )
            .unwrap()
            .unwrap_err();
        assert_eq!(
            owner_remove_err.code,
            ErrorCode::OwnerProtected,
            "deactivating owner via `me` must hit OwnerProtected, not parse error ({engine:?})"
        );
        office
            .submit_org(
                CREATOR,
                OrgCommand::MemberRemove(org_proto::org::MemberRemoveParams {
                    command_id: cmd_id(710),
                    member_id: "@bob".into(),
                    expected_version: 1,
                }),
            )
            .unwrap()
            .unwrap();
        let bob = office.load_employee(&person_bob).unwrap().unwrap();
        assert_eq!(
            bob.status,
            org_office::organization_family::records::EmployeeStatus::Inactive,
            "{engine:?}"
        );
    }
}
