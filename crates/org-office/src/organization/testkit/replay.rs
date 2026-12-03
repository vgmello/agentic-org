//! Semantic organization replay adapter over memory fixtures. Production query bounds
//! are enforced by the indexed SQLite adapter and its statement-work tests.

use org_store::{Id, Receipt};

use crate::organization::{
    records::HireState,
    replay::{receipt_generation, ReplayState, MAX_REPLAY_PAGE},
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
    let first = receipts
        .filter_map(|receipt| receipt_generation(receipt).map(|seq| (seq, receipt)))
        .min_by_key(|(seq, r)| (*seq, r.ordinal, &r.id));
    ReplayState {
        head,
        floor: first.map_or(head, |(seq, _)| seq.saturating_sub(1)),
        has_creation: first.is_some_and(|(seq, r)| seq == 1 && r.kind == "organization.create"),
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
