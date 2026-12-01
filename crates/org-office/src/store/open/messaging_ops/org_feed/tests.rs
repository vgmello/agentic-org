use org_store::{
    testkit::{engine_suite::cursor, id, MemoryEngine, MemorySnapshot},
    Ack, Actor, CorePort, Engine, Outcome, Receipt, Sha256, Timestamp,
};

use super::*;

mod hydration;

fn receipt(ordinal: u64, generation: Option<u64>, kind: &str) -> Receipt {
    Receipt {
        id: id(ordinal),
        kind: kind.into(),
        actor: Actor::Employee(id(900)),
        fingerprint: Sha256::of(&ordinal.to_le_bytes()),
        outcome: Outcome::Completed,
        ack: Ack::Durable,
        ordinal,
        at: Timestamp(ordinal),
        reply: generation
            .map_or_else(Vec::new, |generation| {
                serde_json::to_vec(&serde_json::json!({"generation": generation})).unwrap()
            })
            .into(),
    }
}

fn view(receipts: &[Receipt], head: u64) -> MemorySnapshot {
    let engine = MemoryEngine::new();
    let mut tx = engine.begin().unwrap();
    for receipt in receipts {
        tx.put_receipt(receipt).unwrap();
    }
    let mut committed = cursor(receipts.iter().map(|r| r.ordinal).max().unwrap_or(0));
    committed.high_waters.organization = head;
    engine.commit(tx, &committed).unwrap();
    engine.snapshot().unwrap()
}

fn can_resume(read: &MemorySnapshot, seq: u64) -> bool {
    OrgReplayCanResumeRead {
        after: snapshot::position(seq),
    }
    .read(read)
    .unwrap()
}

#[test]
fn one_event_pages_use_generations_and_skip_creation_without_losing_progress() {
    let mut rejected = receipt(5, None, "organization.update_team");
    rejected.outcome = Outcome::Rejected;
    let read = view(
        &[
            receipt(1, Some(1), "organization.create"),
            receipt(2, None, "tasks.update"),
            receipt(4, Some(2), "organization.future_kind"),
            rejected,
            receipt(8, Some(3), "organization.future_kind"),
            receipt(11, Some(4), "organization.future_kind"),
        ],
        4,
    );
    let mut after = 0;
    let mut positions = Vec::new();
    loop {
        let page = OrgChangesAfterRead {
            owner: id(900),
            after_seq: after,
            limit: 1,
        }
        .read(&read)
        .unwrap()
        .unwrap();
        if page.is_empty() {
            break;
        }
        assert_eq!(page.len(), 1);
        assert!(page[0].changes.is_empty());
        assert_eq!(page[0].actor.as_ref().unwrap().member, id(900).to_string());
        after = page[0].position.seq;
        positions.push(after);
    }
    assert_eq!(positions, [2, 3, 4]);
    assert!(can_resume(&read, 0));
    assert!(can_resume(&read, 4));
    assert!(!can_resume(&read, 5));
    assert!(!can_resume(&read, u64::MAX));
    assert!(!OrgReplayCanResumeRead {
        after: Position { epoch: 1, seq: 4 }
    }
    .read(&read)
    .unwrap());
}

#[test]
fn import_is_an_event_and_zero_limit_does_not_read_a_page() {
    let read = view(&[receipt(7, Some(1), "organization.import")], 1);
    let page = OrgChangesAfterRead {
        owner: id(900),
        after_seq: 0,
        limit: 1,
    }
    .read(&read)
    .unwrap()
    .unwrap();
    assert_eq!(page[0].position.seq, 1);
    assert!(OrgChangesAfterRead {
        owner: id(900),
        after_seq: u64::MAX,
        limit: 0
    }
    .read(&read)
    .unwrap()
    .unwrap()
    .is_empty());
    let creation = view(&[receipt(1, Some(1), "organization.create")], 1);
    assert!(can_resume(&creation, 0));
    assert!(checked_page(&creation, 0, 1).unwrap().unwrap().is_empty());
}

#[test]
fn missing_generation_is_a_resnapshot_boundary_and_later_pages_resume() {
    let known = receipt(1, Some(1), "organization.create");
    let old_apply = receipt(20, None, "organization.apply_replicated_files");
    let read = view(&[known.clone(), old_apply.clone()], 2);
    assert_eq!(read.org_replay_state().unwrap().floor, 2);
    assert!(!can_resume(&read, 1));
    assert!(can_resume(&read, 2));
    assert!(OrgChangesAfterRead {
        owner: id(900),
        after_seq: 1,
        limit: 5
    }
    .read(&read)
    .unwrap()
    .is_err());
    let read = view(
        &[
            known,
            old_apply,
            receipt(24, Some(3), "organization.change"),
        ],
        3,
    );
    assert_eq!(read.org_replay_state().unwrap().floor, 2);
    assert!(!can_resume(&read, 1));
    assert!(can_resume(&read, 2));
    assert_eq!(checked_page(&read, 2, 1).unwrap().unwrap()[0].ordinal, 24);
}

#[test]
fn gaps_and_duplicate_positions_including_lookahead_are_refused() {
    for rows in [
        vec![
            receipt(1, Some(1), "organization.create"),
            receipt(5, Some(3), "organization.change"),
        ],
        vec![
            receipt(1, Some(1), "organization.create"),
            receipt(5, Some(2), "organization.change"),
            receipt(6, Some(2), "organization.change"),
        ],
        vec![receipt(1, Some(1), "organization.create")],
    ] {
        let read = view(&rows, 3);
        assert!(!can_resume(&read, 1), "rows: {rows:?}");
        assert!(checked_page(&read, 1, 1).unwrap().is_none());
        // Taking a complete snapshot at head remains a valid recovery.
        assert!(can_resume(&read, 3));
    }
}

#[test]
fn missing_prefix_and_receipts_above_head_are_not_silently_skipped() {
    let read = view(&[receipt(10, Some(4), "organization.change")], 4);
    assert!(!can_resume(&read, 0));
    assert!(can_resume(&read, 3));
    let read = view(
        &[
            receipt(1, Some(1), "organization.create"),
            receipt(5, Some(4), "organization.change"),
        ],
        2,
    );
    assert!(!can_resume(&read, 1));
}

#[test]
fn resume_checks_the_delivery_page_not_only_its_first_two_receipts() {
    for (last, head) in [(5, 5), (3, 3)] {
        let read = view(
            &[
                receipt(1, Some(1), "organization.create"),
                receipt(2, Some(2), "organization.change"),
                receipt(3, Some(3), "organization.change"),
                receipt(4, Some(last), "organization.change"),
            ],
            head,
        );
        // A two-row admission probe would pass while the normal delivery page fails.
        assert!(checked_page(&read, 1, 1).unwrap().is_some());
        assert!(checked_page(&read, 1, 100).unwrap().is_none());
        assert!(
            !can_resume(&read, 1),
            "must require a snapshot, not accept and close forever"
        );
    }
}

#[test]
fn malformed_generation_values_are_unsafe_but_other_receipt_families_are_not() {
    for value in [
        serde_json::json!(-1),
        serde_json::json!(0),
        serde_json::json!("2"),
        serde_json::json!(u64::MAX),
    ] {
        let mut bad = receipt(8, None, "organization.change");
        bad.reply = serde_json::to_vec(&serde_json::json!({"generation":value}))
            .unwrap()
            .into();
        let read = view(&[receipt(1, Some(1), "organization.create"), bad], 2);
        assert_eq!(read.org_replay_state().unwrap().floor, 2);
        assert!(!can_resume(&read, 1));
    }
}

#[test]
fn legacy_ordinal_collision_requires_snapshot_even_inside_the_generation_range() {
    let read = view(
        &[
            receipt(1, Some(1), "organization.create"),
            receipt(3, None, "organization.apply_replicated_files"),
            receipt(4, Some(3), "organization.change"),
            receipt(5, Some(4), "organization.change"),
        ],
        4,
    );
    // The old receipt exposed ordinal 3, not generation 2. Generation 3 is
    // otherwise a valid resume position, so range checks alone cannot reject it.
    assert!(can_resume(&read, 3));
    for seq in [3, 4] {
        assert!(!OrgReplayCanResumeRead {
            after: Position { epoch: 1, seq },
        }
        .read(&read)
        .unwrap());
    }
    let page = OrgChangesAfterRead {
        owner: id(900),
        after_seq: 3,
        limit: 1,
    }
    .read(&read)
    .unwrap()
    .unwrap();
    assert_eq!(page[0].position, snapshot::position(4));
    assert!(can_resume(&read, 4));
}
