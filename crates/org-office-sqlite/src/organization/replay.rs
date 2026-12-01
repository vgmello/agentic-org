//! Indexed organization replay and the targeted directory facts needed to hydrate it.

use org_office::organization_family::{
    records::Office,
    replay::{ReplayState, MAX_REPLAY_PAGE},
};
use org_store::{EngineError, Id, Receipt, MAX_POSITION};
use rusqlite::{params, Connection, OptionalExtension};

use super::{all, id, number, one, rows::office_row, select, text, OFFICE};
use crate::{failed, receipts};

const PAGE_SQL: &str = "SELECT operation_id, kind, actor_kind, actor_id, fingerprint, \
    outcome, ack, ordinal, at, reply FROM store_receipts \
    WHERE org_seq > ?1 AND kind <> 'organization.create' \
    ORDER BY org_seq, ordinal, operation_id LIMIT ?2";

pub(super) const SOLE_PERSON_SQL: &str = "SELECT id FROM employees WHERE organization_id = ?1 \
    AND kind = 'person' AND status = 'active' ORDER BY id LIMIT 2";

pub(super) const HIRED_OFFICE_SQL: &str = "SELECT o.id FROM hire_requests h JOIN offices o \
    ON o.organization_id = h.organization_id \
    AND o.id = json_extract(h.proposal_json, '$.office_id') \
    WHERE h.organization_id = ?1 AND h.employee_id = ?2 AND h.state = 'hired' \
    ORDER BY h.id DESC LIMIT 1";

pub(super) fn page(
    db: &Connection,
    after_seq: u64,
    limit: usize,
) -> Result<Vec<Receipt>, EngineError> {
    if limit == 0 || after_seq > MAX_POSITION {
        return Ok(Vec::new());
    }
    let rows = db
        .prepare_cached(PAGE_SQL)
        .and_then(|mut read| {
            read.query_map(
                params![
                    i64::try_from(after_seq).expect("bounded by MAX_POSITION"),
                    i64::try_from(limit.min(MAX_REPLAY_PAGE + 1)).expect("bounded replay page")
                ],
                receipts::receipt_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .map_err(|error| failed(db, "reading organization replay page", &error))?;
    rows.into_iter().map(receipts::decode_receipt_row).collect()
}

pub(super) fn state(db: &Connection, head: u64) -> Result<ReplayState, EngineError> {
    let query = || -> rusqlite::Result<ReplayState> {
        let first = db
            .prepare_cached(
                "SELECT org_seq, kind FROM store_receipts WHERE org_seq IS NOT NULL \
                 ORDER BY org_seq, ordinal, operation_id LIMIT 1",
            )?
            .query_row([], |row| Ok((number(row, 0)?, row.get::<_, String>(1)?)))
            .optional()?;
        let mut floor = first
            .as_ref()
            .map_or(head, |(seq, _)| seq.saturating_sub(1));
        let last_unknown = db
            .prepare_cached(
                "SELECT ordinal FROM store_receipts WHERE org_replay_unknown = 1 \
                 ORDER BY ordinal DESC LIMIT 1",
            )?
            .query_row([], |row| row.get::<_, i64>(0))
            .optional()?;
        if let Some(ordinal) = last_unknown {
            let next = db
                .prepare_cached(
                    "SELECT org_seq FROM store_receipts WHERE org_seq IS NOT NULL \
                     AND ordinal > ?1 ORDER BY ordinal LIMIT 1",
                )?
                .query_row([ordinal], |row| number(row, 0))
                .optional()?;
            floor = floor.max(next.map_or(head, |seq| seq.saturating_sub(1)));
        }
        Ok(ReplayState {
            head,
            floor,
            has_creation: first
                .is_some_and(|(seq, kind)| seq == 1 && kind == "organization.create"),
        })
    };
    query().map_err(|error| failed(db, "reading organization replay boundary", &error))
}

pub(super) fn hq_office(db: &Connection, scope: &str) -> Result<Option<Office>, EngineError> {
    let sql = select(OFFICE, "offices", " AND role = 'hq'", "id LIMIT 1");
    one(db, &sql, vec![text(scope)], office_row)
}

pub(super) fn sole_active_person_id(
    db: &Connection,
    scope: &str,
) -> Result<Option<Id>, EngineError> {
    let people = all(db, SOLE_PERSON_SQL, vec![text(scope)], |row| id(row, 0))?;
    Ok((people.len() == 1).then(|| people[0].clone()))
}

pub(super) fn hired_agent_office(
    db: &Connection,
    scope: &str,
    employee: &Id,
) -> Result<Option<Id>, EngineError> {
    one(
        db,
        HIRED_OFFICE_SQL,
        vec![text(scope), text(employee.as_str())],
        |row| id(row, 0),
    )
}

#[cfg(test)]
mod tests;
