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
    // History from creation, then history retained only after generation 2, whose
    // earlier cursors need a snapshot.
    let fixtures = [
        (
            vec![
                receipt(1, Some(1), "organization.create"),
                receipt(5, Some(2), "organization.change"),
                receipt(9, Some(3), "organization.change"),
            ],
            ReplayState {
                head: 3,
                floor: 0,
                has_creation: true,
            },
        ),
        (
            vec![
                receipt(5, Some(3), "organization.change"),
                receipt(9, Some(4), "organization.change"),
            ],
            ReplayState {
                head: 4,
                floor: 2,
                has_creation: false,
            },
        ),
    ];
    for (rows, expected) in fixtures {
        let (engine, dir) = engine();
        let mut committed = cursor(9);
        committed.high_waters.organization = expected.head;
        let mut tx = engine.begin().unwrap();
        for row in &rows {
            tx.put_receipt(row).unwrap();
        }
        engine.commit(tx, &committed).unwrap();
        assert_eq!(
            engine.snapshot().unwrap().org_replay_state().unwrap(),
            expected
        );
        drop(engine);
        let engine = SqliteEngine::open(&dir.path().join("office.db")).unwrap();
        assert_eq!(
            engine.snapshot().unwrap().org_replay_state().unwrap(),
            expected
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
        assert_eq!(read.org_replay_state().unwrap(), expected);
        assert_eq!(
            read.org_receipts_after(expected.head - 1, 1).unwrap(),
            rows[rows.len() - 1..]
        );
        assert!(read.org_receipts_after(u64::MAX, 1).unwrap().is_empty());
        assert!(read.org_receipts_after(0, 0).unwrap().is_empty());
    }
}
