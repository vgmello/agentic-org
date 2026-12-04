use crate::organization::{
    ports::OrganizationWrite,
    records::{
        AgentExecutionConfig, By, Employee, HireProposal, HireRequest, HireState, Meta, Office,
        OfficeRole, PermissionPreset, Team, TeamStatus, DEFAULT_MAX_MEMBERS,
    },
};
use crate::projects::{ports::ProjectsWrite, records::Project};

use super::*;

fn meta() -> Meta {
    Meta::created(&By::Employee(id(100)), Timestamp(1_700_000_000_000))
}

fn employee(n: u64, kind: EmployeeKind, status: EmployeeStatus) -> Employee {
    Employee {
        id: id(n),
        handle: format!("member-{n}"),
        kind,
        name: format!("Member {n}"),
        home_team_id: id(10),
        role_id: None,
        reports_to_employee_id: Some(id(100)),
        status,
        contact: None,
        title: None,
        focus: None,
        role_text: None,
        title_in_team: None,
        offboarded_at: None,
        may_hire: false,
        builtin_key: None,
        meta: meta(),
        body: String::new(),
    }
}

fn hire(n: u64, office: u64) -> HireRequest {
    HireRequest {
        id: id(n + 1000),
        revision: 1,
        state: HireState::Hired,
        requested_by_employee_id: id(100),
        home_team_id: id(10),
        role_id: None,
        proposal: HireProposal {
            office_id: Some(id(office).to_string()),
            ..HireProposal::default()
        },
        reason: String::new(),
        confirmed_at: meta().created_at.clone(),
        closed_reason: None,
        employee_id: Some(id(n)),
        failed_step: None,
        created_at: meta().created_at.clone().unwrap(),
        updated_at: meta().created_at.unwrap(),
    }
}

#[test]
fn page_entities_match_snapshot_fields_and_preserve_deletions_owner_and_placement() {
    let engine = MemoryEngine::new();
    let mut tx = engine.begin().unwrap();
    for (n, status) in [(10, TeamStatus::Active), (11, TeamStatus::Archived)] {
        tx.put_team(&Team {
            id: id(n),
            slug: format!("sample-team-{n}"),
            name: format!("Team {n}"),
            number: n,
            parent_team_id: None,
            lead_employee_id: Some(id(100)),
            status,
            max_members: DEFAULT_MAX_MEMBERS,
            meta: meta(),
        })
        .unwrap();
    }
    for (n, role) in [(20, OfficeRole::Hq), (21, OfficeRole::Satellite)] {
        tx.put_office(&Office {
            id: id(n),
            slug: format!("office-{n}"),
            name: format!("Office {n}"),
            role,
            meta: meta(),
        })
        .unwrap();
    }
    for (n, kind, status) in [
        (100, EmployeeKind::Person, EmployeeStatus::Active),
        (101, EmployeeKind::Person, EmployeeStatus::Active),
        (102, EmployeeKind::Agent, EmployeeStatus::Paused),
        (103, EmployeeKind::Agent, EmployeeStatus::Active),
        (104, EmployeeKind::Agent, EmployeeStatus::Inactive),
    ] {
        tx.put_employee(&employee(n, kind, status)).unwrap();
    }
    tx.put_hire_request(&hire(102, 21)).unwrap();
    tx.put_hire_request(&hire(103, 999)).unwrap();
    tx.put_agent_execution(&AgentExecutionConfig {
        employee_id: id(102),
        model_profile_id: id(300),
        model_id: "test-model".into(),
        tools_config: Vec::new(),
        permission_preset: PermissionPreset::SafeAsk,
        effort: None,
        enabled: true,
        meta: meta(),
        system_prompt_markdown: String::new(),
    })
    .unwrap();
    tx.put_project(&Project {
        id: id(30),
        number: 7,
        slug: "sample-project".into(),
        name: "Sample project".into(),
        owner_team_id: id(10),
        archived: true,
        development_process_id: None,
        contributing_team_ids: Vec::new(),
        repositories: Vec::new(),
        default_dod: None,
        meta: meta(),
    })
    .unwrap();
    // These records belong to the snapshot but are unrelated to the requested replay page.
    for n in 500..1500 {
        tx.put_employee(&employee(n, EmployeeKind::Agent, EmployeeStatus::Active))
            .unwrap();
    }
    let entities = [
        ("organization.update_team", 10),
        ("organization.update_team", 11),
        ("organization.update_person", 100),
        ("organization.update_person", 101),
        ("organization.update_agent", 102),
        ("organization.update_agent", 103),
        ("organization.update_agent", 104),
        ("organization.create_project", 30),
    ];
    for (index, (kind, entity)) in entities.iter().enumerate() {
        let seq = u64::try_from(index + 1).unwrap();
        let mut row = receipt(seq * 3, Some(seq), kind);
        row.reply = serde_json::to_vec(
            &serde_json::json!({"generation":seq, "id":id(*entity).to_string()}),
        )
        .unwrap()
        .into();
        tx.put_receipt(&row).unwrap();
    }
    let mut committed = cursor(24);
    committed.high_waters.organization = 8;
    engine.commit(tx, &committed).unwrap();
    let read = engine.snapshot().unwrap();
    let full = snapshot::project(&read, &id(100)).unwrap();
    let changes = OrgChangesAfterRead {
        owner: id(100),
        after_seq: 0,
        limit: 20,
    }
    .read(&read)
    .unwrap()
    .unwrap();
    assert_eq!(changes.len(), entities.len());
    for event in &changes {
        match &event.changes[0] {
            OrgChange::TeamUpserted { team } => {
                assert_eq!(full.teams.iter().find(|t| t.id == team.id), Some(team))
            }
            OrgChange::MemberUpserted { member } => assert_eq!(
                full.members.iter().find(|m| m.id == member.id),
                Some(member.as_ref())
            ),
            OrgChange::ProjectUpserted { project } => assert_eq!(
                full.projects.iter().find(|p| p.id == project.id),
                Some(project)
            ),
            OrgChange::TeamDeleted { team_id } => assert_eq!(*team_id, id(11).to_string()),
            OrgChange::MemberRemoved { member_id } => assert_eq!(*member_id, id(104).to_string()),
            other => panic!("unexpected change {other:?}"),
        }
    }
    let OrgChange::MemberUpserted { member } = &changes[2].changes[0] else {
        panic!("owner")
    };
    assert!(member.owner);
    let OrgChange::MemberUpserted { member } = &changes[3].changes[0] else {
        panic!("person")
    };
    assert_eq!(member.reports_to_member_id, None);
    let OrgChange::MemberUpserted { member } = &changes[4].changes[0] else {
        panic!("agent")
    };
    assert_eq!(member.office_id, Some(id(21).to_string()));
    assert_eq!(
        member.agent.as_ref().unwrap().model.as_deref(),
        Some("test-model")
    );
    let OrgChange::MemberUpserted { member } = &changes[5].changes[0] else {
        panic!("fallback")
    };
    assert_eq!(member.office_id, Some(id(20).to_string()));
}
