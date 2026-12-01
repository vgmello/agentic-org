use org_office::organization_family::{
    ports::{OrganizationEngine, OrganizationWrite},
    records::{By, EmployeeKind, EmployeeStatus, HireState, Meta, Office, OfficeRole},
};
use org_store::testkit::MemoryEngine;

use super::*;
use crate::organization::tests::{base_hire, seed_org};

fn seed_lookups<E: OrganizationEngine>(tx: &mut E::Tx, agents: u64) {
    seed_org::<E>(tx);
    for (n, role) in [(6, OfficeRole::Hq), (7, OfficeRole::Satellite)] {
        tx.put_office(&Office {
            id: id(n),
            slug: format!("office-{n}"),
            name: format!("Office {n}"),
            role,
            meta: Meta::created(&By::System, Timestamp(1)),
        })
        .unwrap();
    }
    let template = tx.employee(&id(5)).unwrap().unwrap();
    for n in 100..agents + 100 {
        let mut employee = template.clone();
        employee.id = id(n);
        employee.handle = format!("bot-{n}");
        tx.put_employee(&employee).unwrap();
    }
    let mut hire = base_hire(10, HireState::Hired);
    hire.proposal.office_id = Some(id(7).to_string());
    tx.put_hire_request(&hire).unwrap();
}

fn verify_lookups<E: OrganizationEngine>(engine: &E) {
    let mut tx = engine.begin().unwrap();
    seed_lookups::<E>(&mut tx, 20);
    assert_eq!(tx.hq_office().unwrap().unwrap().id, id(6));
    assert_eq!(tx.sole_active_person_id().unwrap(), Some(id(4)));
    assert_eq!(tx.hired_agent_office(&id(5)).unwrap(), Some(id(7)));
    assert_eq!(tx.hired_agent_office(&id(100)).unwrap(), None);

    let mut hire = base_hire(11, HireState::Hired);
    hire.employee_id = Some(id(100));
    hire.proposal.office_id = Some(id(9999).to_string());
    tx.put_hire_request(&hire).unwrap();
    assert_eq!(
        tx.hired_agent_office(&id(100)).unwrap(),
        None,
        "unenrolled office must not be exposed"
    );

    let mut other = tx.employee(&id(101)).unwrap().unwrap();
    other.id = id(5000);
    other.handle = "other-person".into();
    other.kind = EmployeeKind::Person;
    other.status = EmployeeStatus::Inactive;
    tx.put_employee(&other).unwrap();
    assert_eq!(tx.sole_active_person_id().unwrap(), Some(id(4)));
    other.id = id(5001);
    other.handle = "another-person".into();
    other.status = EmployeeStatus::Active;
    tx.put_employee(&other).unwrap();
    assert_eq!(
        tx.sole_active_person_id().unwrap(),
        None,
        "ambiguous owner fallback must fail closed"
    );
}

#[test]
fn targeted_placement_and_owner_queries_match_memory_and_sqlite_semantics() {
    verify_lookups(&MemoryEngine::new());
    let (engine, _dir) = engine();
    verify_lookups(&engine.for_organization(&id(1)));
}

#[test]
fn unrelated_agents_do_not_increase_owner_or_placement_lookup_work() {
    let mut costs = Vec::new();
    for agents in [10, 100, 1_000] {
        let (engine, _dir) = engine();
        let engine = engine.for_organization(&id(1));
        let mut tx = engine.begin().unwrap();
        seed_lookups::<SqliteEngine>(&mut tx, agents);
        let scope = id(1).to_string();
        let employee = id(5).to_string();
        let mut page_cost = Vec::new();
        for (sql, params) in [
            (SOLE_PERSON_SQL, vec![scope.as_str()]),
            (HIRED_OFFICE_SQL, vec![scope.as_str(), employee.as_str()]),
        ] {
            let mut query = tx.db().prepare(sql).unwrap();
            let rows = query
                .query_map(rusqlite::params_from_iter(params), |row| {
                    row.get::<_, String>(0)
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(query.get_status(StatementStatus::FullscanStep), 0);
            assert_eq!(query.get_status(StatementStatus::Sort), 0);
            page_cost.push(query.get_status(StatementStatus::VmStep));
        }
        costs.push(page_cost);
    }
    assert!(
        costs.windows(2).all(|pair| pair[0] == pair[1]),
        "lookup work grew: {costs:?}"
    );
    eprintln!("owner/placement lookup VM steps at10/100/1000 unrelated agents: {costs:?}");
}
