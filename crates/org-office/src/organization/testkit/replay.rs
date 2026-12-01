//! Semantic organization replay adapter over memory fixtures. Production query bounds
//! are enforced by the indexed SQLite adapter and its statement-work tests.

use org_store::{Id, Receipt};

use crate::organization::{
    records::{EmployeeKind, EmployeeStatus, HireState},
    replay::{is_organization_receipt, receipt_generation, ReplayState, MAX_REPLAY_PAGE},
};

use super::OrganizationTables;

pub(super) fn page<'a>(
    receipts: impl Iterator<Item = &'a Receipt>,
    after_seq: u64,
    limit: usize,
) -> Vec<Receipt> {
    let mut selected: Vec<_> = receipts
        .filter_map(|receipt| receipt_generation(receipt).map(|seq| (seq, receipt)))
        .filter(|(seq, receipt)| *seq > after_seq && receipt.kind != "organization.create")
        .collect();
    selected.sort_by(|(seq_a, a), (seq_b, b)| {
        (seq_a, a.ordinal, &a.id).cmp(&(seq_b, b.ordinal, &b.id))
    });
    selected
        .into_iter()
        .take(limit.min(MAX_REPLAY_PAGE + 1))
        .map(|(_, receipt)| receipt.clone())
        .collect()
}

pub(super) fn state<'a>(receipts: impl Iterator<Item = &'a Receipt>, head: u64) -> ReplayState {
    let receipts: Vec<_> = receipts.filter(|r| is_organization_receipt(r)).collect();
    let valid: Vec<_> = receipts
        .iter()
        .filter_map(|receipt| receipt_generation(receipt).map(|seq| (seq, *receipt)))
        .collect();
    let first = valid.iter().min_by_key(|(seq, r)| (*seq, r.ordinal, &r.id));
    let mut floor = first.map_or(head, |(seq, _)| seq.saturating_sub(1));
    let last_unknown = receipts
        .iter()
        .filter(|r| receipt_generation(r).is_none())
        .map(|r| r.ordinal)
        .max();
    if let Some(ordinal) = last_unknown {
        let next = valid
            .iter()
            .filter(|(_, receipt)| receipt.ordinal > ordinal)
            .min_by_key(|(_, receipt)| receipt.ordinal);
        floor = floor.max(next.map_or(head, |(seq, _)| seq.saturating_sub(1)));
    }
    ReplayState {
        head,
        floor,
        has_creation: first.is_some_and(|(seq, r)| *seq == 1 && r.kind == "organization.create"),
    }
}

pub(super) fn sole_active_person_id(tables: &OrganizationTables) -> Option<Id> {
    let mut people = tables.employees.values().filter(|employee| {
        employee.kind == EmployeeKind::Person && employee.status == EmployeeStatus::Active
    });
    match (people.next(), people.next()) {
        (Some(person), None) => Some(person.id.clone()),
        _ => None,
    }
}

pub(super) fn hired_agent_office(tables: &OrganizationTables, employee: &Id) -> Option<Id> {
    tables
        .hire_requests
        .values()
        .rev()
        .filter(|request| {
            request.state == HireState::Hired && request.employee_id.as_ref() == Some(employee)
        })
        .filter_map(|request| request.proposal.office_id.as_deref())
        .filter_map(|office| Id::parse(office).ok())
        .find(|office| tables.offices.contains_key(office))
}
