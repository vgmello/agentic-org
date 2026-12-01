use org_office::organization_family::ports::OrganizationRead;
use org_store::{
    testkit::{engine_suite::cursor, id},
    Ack, Actor, CorePort, Engine, Outcome, Receipt, Sha256, Timestamp,
};
use rusqlite::StatementStatus;

use super::*;
use crate::SqliteEngine;

mod lookups;

fn receipt(ordinal: u64, generation: Option<u64>, kind: &str) -> Receipt {
    Receipt {
        id: id(ordinal),
        kind: kind.into(),
        actor: Actor::System,
        fingerprint: Sha256::of(&ordinal.to_le_bytes()),
        outcome: Outcome::Completed,
        ack: Ack::Durable,
        ordinal,
        at: Timestamp(ordinal),
        reply: generation
            .map_or_else(Vec::new, |generation| {
                serde_json::to_vec(&serde_json::json!({"generation":generation})).unwrap()
            })
            .into(),
    }
}

fn engine() -> (SqliteEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let engine = SqliteEngine::open(&dir.path().join("office.db")).unwrap();
    (engine, dir)
}

#[test]
fn replay_seeks_the_generation_index_with_work_independent_of_retained_history() {
    let mut costs = Vec::new();
    for count in [100_u64, 1_000, 10_000] {
        let (engine, _dir) = engine();
        let mut tx = engine.begin().unwrap();
        for generation in 1..=count {
            tx.put_receipt(&receipt(
                generation * 3,
                Some(generation),
                "organization.change",
            ))
            .unwrap();
            tx.put_receipt(&receipt(generation * 3 + 1, None, "tasks.change"))
                .unwrap();
            let mut rejected = receipt(generation * 3 + 2, None, "organization.change");
            rejected.outcome = Outcome::Rejected;
            tx.put_receipt(&rejected).unwrap();
        }
        for after in [0, count / 2, count - 16] {
            let mut query = tx.db().prepare(PAGE_SQL).unwrap();
            let selected = query
                .query_map(
                    params![i64::try_from(after).unwrap(), 16],
                    receipts::receipt_row,
                )
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(selected.len(), 16);
            assert_eq!(query.get_status(StatementStatus::FullscanStep), 0);
            assert_eq!(query.get_status(StatementStatus::Sort), 0);
            costs.push(query.get_status(StatementStatus::VmStep));
            let page = tx.org_receipts_after(after, 16).unwrap();
            assert_eq!(page.first().unwrap().ordinal, (after + 1) * 3);
            assert_eq!(page.last().unwrap().ordinal, (after + 16) * 3);
        }
    }
    let minimum = *costs.iter().min().unwrap();
    let maximum = *costs.iter().max().unwrap();
    assert!(
        maximum <= minimum + 10,
        "fixed page query work grew: {costs:?}"
    );
    eprintln!("organization replay, page=16, histories=100/1000/10000, VM steps={costs:?}");
}

#[test]
fn replay_floor_and_receipts_survive_restart_and_projection_rebuild() {
    let (engine, dir) = engine();
    let rows = [
        receipt(1, Some(1), "organization.create"),
        receipt(5, None, "organization.apply_replicated_files"),
        receipt(9, Some(3), "organization.change"),
    ];
    let mut committed = cursor(9);
    committed.high_waters.organization = 3;
    let mut tx = engine.begin().unwrap();
    for row in &rows {
        tx.put_receipt(row).unwrap();
    }
    engine.commit(tx, &committed).unwrap();
    let before = engine.snapshot().unwrap().org_replay_state().unwrap();
    assert_eq!(
        before,
        ReplayState {
            head: 3,
            floor: 2,
            has_creation: true
        }
    );
    drop(engine);
    let engine = SqliteEngine::open(&dir.path().join("office.db")).unwrap();
    assert_eq!(
        engine.snapshot().unwrap().org_replay_state().unwrap(),
        before
    );
    engine
        .replace(&mut |tx| {
            for row in &rows {
                tx.put_receipt(row)?;
            }
            Ok(committed.clone())
        })
        .unwrap();
    let read = engine.snapshot().unwrap();
    assert_eq!(read.org_replay_state().unwrap(), before);
    assert_eq!(read.org_receipts_after(2, 1).unwrap(), [rows[2].clone()]);
    assert!(read.org_receipts_after(u64::MAX, 1).unwrap().is_empty());
    assert!(read.org_receipts_after(0, 0).unwrap().is_empty());
}
