use org_office::organization_family::{
    ports::{OrganizationEngine, OrganizationWrite},
    records::{By, HireState, Meta, Office, OfficeRole},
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
}

#[test]
fn targeted_hq_and_placement_queries_match_memory_and_sqlite_semantics() {
    verify_lookups(&MemoryEngine::new());
    let (engine, _dir) = engine();
    verify_lookups(&engine.for_organization(&id(1)));
}

#[test]
fn unrelated_agents_do_not_increase_placement_lookup_work() {
    let mut costs = Vec::new();
    for agents in [10, 100, 1_000] {
        let (engine, _dir) = engine();
        let engine = engine.for_organization(&id(1));
        let mut tx = engine.begin().unwrap();
        seed_lookups::<SqliteEngine>(&mut tx, agents);
        let scope = id(1).to_string();
        let employee = id(5).to_string();
        let mut query = tx.db().prepare(HIRED_OFFICE_SQL).unwrap();
        let rows = query
            .query_map(params![scope, employee], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(query.get_status(StatementStatus::FullscanStep), 0);
        assert_eq!(query.get_status(StatementStatus::Sort), 0);
        costs.push(query.get_status(StatementStatus::VmStep));
    }
    assert!(
        costs.windows(2).all(|pair| pair[0] == pair[1]),
        "lookup work grew: {costs:?}"
    );
    eprintln!("placement lookup VM steps at 10/100/1000 unrelated agents: {costs:?}");
}
