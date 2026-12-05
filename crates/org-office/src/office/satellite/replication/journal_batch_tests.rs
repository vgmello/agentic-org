use std::{
    fs,
    num::NonZeroUsize,
    path::{Path, PathBuf},
    time::Duration,
};

use org_store::{Ack, Actor, Change, Id, Operation, Outcome, Sha256, Store, StoreError};

use super::{
    sync_org_journal_batch_locked_up_to, sync_org_journal_locked_up_to,
    sync_satellite_work_outbox_locked, JournalBatchBudget, JOURNAL_BATCH_BUDGET,
};
use crate::{
    office::Office,
    organization::features::CreateTeam,
    store::open::{CreateTeamOp, OfficeEngine, StoreOp},
    TestOffice, TestSatellite,
};

const HQ_CONSUMER: &str = "org-sync-hq";
const WORK_CONSUMER: &str = "org-sync-work-outbox";

struct AppendReceipt(Id);

impl StoreOp for AppendReceipt {
    type Out = Result<org_store::Reply, StoreError>;

    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        store.submit(
            Some(Operation {
                id: self.0,
                kind: "test.catchup",
                actor: Actor::System,
                fingerprint: Sha256::of(b"test.catchup"),
            }),
            true,
            |_| Ok(Change::new(Ack::Durable)),
        )
    }
}

fn append_receipts(office: &Office, count: usize) {
    for _ in 0..count {
        let id = office.mint_id();
        let reply = office.store.run(AppendReceipt(id)).unwrap();
        assert_eq!(reply.outcome, Outcome::Completed);
    }
    office.store.sync().unwrap();
}

fn append_team(office: &Office) -> String {
    let team_id = office.mint_id();
    let reply = office
        .store
        .run(CreateTeamOp {
            operation_id: office.mint_id(),
            here: office.identity.clone(),
            owner: office.owner.clone(),
            by: Actor::Employee(office.owner.clone()),
            command: CreateTeam {
                id: team_id.clone(),
                slug: None,
                name: format!("Batch {team_id}"),
                parent: None,
            },
        })
        .unwrap();
    assert_eq!(reply.outcome, Outcome::Completed);
    office.store.sync().unwrap();
    team_id.to_string()
}

fn hq() -> Office {
    let office = Office::for_test(TestOffice::default());
    office.register_replication_consumer(HQ_CONSUMER).unwrap();
    office.store.sync().unwrap();
    let target = office.store.status().confirmed;
    sync_org_journal_locked_up_to(&office, target).unwrap();
    office
}

fn watermark(office: &Office, consumer: &str) -> u64 {
    office.store.consumer_watermark(consumer).unwrap()
}

#[test]
fn filtered_hq_pages_advance_and_later_ticks_publish_the_following_event() {
    let office = hq();
    let start = watermark(&office, HQ_CONSUMER);
    let before = office.replication.org_checkpoint().unwrap().position;
    let count = JOURNAL_BATCH_BUDGET.entries.get() * 2 + 1;
    append_receipts(&office, count);
    append_team(&office);
    let target = office.store.status().confirmed;

    assert!(office.has_pending_replication_publication());
    assert_eq!(office.sync_org_journal_to_replication().unwrap(), 0);
    assert!(office.has_pending_replication_publication());
    let first = watermark(&office, HQ_CONSUMER);
    assert!(first > start);
    assert!(first - start <= JOURNAL_BATCH_BUDGET.entries.get() as u64);
    assert!(first < target);

    let mut published = 0;
    for _ in 0..=count {
        if watermark(&office, HQ_CONSUMER) == target {
            break;
        }
        published += office.sync_org_journal_to_replication().unwrap();
    }
    assert_eq!(watermark(&office, HQ_CONSUMER), target);
    assert!(!office.has_pending_replication_publication());
    assert_eq!(published, 1);
    let events = office
        .replication
        .org_events_after(before.epoch.get(), before.seq)
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].position.seq, before.seq + 1);
    assert_eq!(office.sync_org_journal_to_replication().unwrap(), 0);
}

#[test]
fn hq_publication_honors_byte_and_cooperative_time_budgets() {
    let office = hq();
    let start = watermark(&office, HQ_CONSUMER);
    append_receipts(&office, 3);
    let target = office.store.status().confirmed;
    for budget in [
        JournalBatchBudget {
            bytes: NonZeroUsize::new(1).unwrap(),
            elapsed: Duration::from_secs(60),
            ..JOURNAL_BATCH_BUDGET
        },
        JournalBatchBudget {
            elapsed: Duration::ZERO,
            ..JOURNAL_BATCH_BUDGET
        },
    ] {
        let before = watermark(&office, HQ_CONSUMER);
        let progress = sync_org_journal_batch_locked_up_to(&office, target, budget).unwrap();
        assert_eq!(progress.from, before);
        assert_eq!(progress.through, before + 1);
        assert_eq!(progress.published, 0);
    }
    assert_eq!(watermark(&office, HQ_CONSUMER), start + 2);
    sync_org_journal_locked_up_to(&office, target).unwrap();
    assert_eq!(watermark(&office, HQ_CONSUMER), target);
}

#[test]
fn satellite_filtered_pages_remain_live_without_publishing_a_work_record() {
    let sat = TestSatellite::new();
    let office = &sat.office;
    office.register_replication_consumer(WORK_CONSUMER).unwrap();
    let start = watermark(office, WORK_CONSUMER);
    append_receipts(office, 5);
    let target = office.store.status().confirmed;
    let budget = JournalBatchBudget {
        entries: NonZeroUsize::new(2).unwrap(),
        elapsed: Duration::from_secs(60),
        ..JOURNAL_BATCH_BUDGET
    };
    let mut after = start;
    while after < target {
        assert!(office.has_pending_replication_publication());
        let progress = sync_satellite_work_outbox_locked(office, budget).unwrap();
        assert_eq!(progress.from, after);
        assert!(progress.through > after && progress.through - after <= 2);
        assert_eq!(progress.published, 0);
        after = progress.through;
    }
    assert!(!office.has_pending_replication_publication());
    assert_eq!(office.sync_satellite_work_outbox().unwrap(), 0);
    assert_eq!(
        office
            .replication
            .load_work_outbox()
            .unwrap()
            .pending()
            .len(),
        0
    );
}

/// A deterministic storage failure without relying on process UID or filesystem permissions.
/// Only temporary office files are replaced, and the original file is restored on drop.
struct BlockedFile {
    path: PathBuf,
    saved: PathBuf,
}

impl BlockedFile {
    fn new(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_owned();
        let saved = path.with_extension("w08-saved");
        fs::rename(&path, &saved).unwrap();
        fs::create_dir(&path).unwrap();
        Self { path, saved }
    }
}

impl Drop for BlockedFile {
    fn drop(&mut self) {
        fs::remove_dir(&self.path).unwrap();
        fs::rename(&self.saved, &self.path).unwrap();
    }
}

#[test]
fn failed_replication_persistence_does_not_advance_the_source_watermark() {
    let office = hq();
    let start = watermark(&office, HQ_CONSUMER);
    let before = office.replication.org_checkpoint().unwrap().position;
    append_team(&office);
    let state = office.durable_root().join(format!(
        "local/offices/{}/replication/state.v1.json",
        office.identity.office_id
    ));
    let blocked = BlockedFile::new(state);
    assert!(office.sync_org_journal_to_replication().is_err());
    assert_eq!(watermark(&office, HQ_CONSUMER), start);
    assert!(office.has_pending_replication_publication());
    assert_eq!(
        office.replication.org_checkpoint().unwrap().position,
        before
    );
    drop(blocked);
    assert_eq!(office.sync_org_journal_to_replication().unwrap(), 1);
    assert_eq!(
        watermark(&office, HQ_CONSUMER),
        office.store.status().confirmed
    );
    assert_eq!(
        office
            .replication
            .org_events_after(before.epoch.get(), before.seq)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn retry_after_persisted_publication_and_failed_watermark_has_no_duplicate_event() {
    let office = hq();
    let start = watermark(&office, HQ_CONSUMER);
    let before = office.replication.org_checkpoint().unwrap().position;
    append_team(&office);
    let consumer = org_store::journal_dir(office.durable_root(), &office.identity)
        .join("consumers")
        .join(format!("{HQ_CONSUMER}.json"));
    let blocked = BlockedFile::new(consumer);
    assert!(office.sync_org_journal_to_replication().is_err());
    assert_eq!(watermark(&office, HQ_CONSUMER), start);
    assert_eq!(
        office.replication.org_checkpoint().unwrap().position.seq,
        before.seq + 1
    );
    drop(blocked);
    assert_eq!(office.sync_org_journal_to_replication().unwrap(), 0);
    assert_eq!(
        watermark(&office, HQ_CONSUMER),
        office.store.status().confirmed
    );
    assert_eq!(
        office
            .replication
            .org_events_after(before.epoch.get(), before.seq)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn snapshot_drains_all_pages_to_its_fixed_boundary_even_when_pages_publish_nothing() {
    let office = hq();
    let before = office.replication.org_checkpoint().unwrap().position;
    append_receipts(&office, JOURNAL_BATCH_BUDGET.entries.get() + 1);
    let team = append_team(&office);
    let target = office.store.status().confirmed;
    let snapshot = office
        .collect_authoritative_state_snapshot_consistent()
        .unwrap();
    assert_eq!(watermark(&office, HQ_CONSUMER), target);
    assert_eq!(snapshot.checkpoint.position.seq, before.seq + 1);
    assert!(snapshot.files.iter().any(|(path, _)| path.contains(&team)));

    append_team(&office);
    let later = office.store.status().confirmed;
    assert!(later > target);
    assert_eq!(sync_org_journal_locked_up_to(&office, target).unwrap(), 0);
    assert_eq!(watermark(&office, HQ_CONSUMER), target);
    assert_eq!(office.sync_org_journal_to_replication().unwrap(), 1);
    let tail = office
        .replication
        .org_events_after(
            snapshot.checkpoint.position.epoch.get(),
            snapshot.checkpoint.position.seq,
        )
        .unwrap();
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0].position.seq, snapshot.checkpoint.position.seq + 1);
}

#[test]
fn work_outbox_distinguishes_permanent_capacity_from_backpressure() {
    use super::WorkOutboxRoom;
    use org_sync::work::{MAX_PENDING, MAX_PENDING_BYTES};
    use std::sync::Arc;

    let empty = WorkOutboxRoom { items: 0, bytes: 0 };
    let full = WorkOutboxRoom {
        items: MAX_PENDING,
        bytes: 0,
    };
    let payload: Arc<[u8]> = Arc::from([1_u8]);
    assert!(empty.admits(std::slice::from_ref(&payload)));
    assert!(!full.admits(std::slice::from_ref(&payload)));
    assert!(empty.admits(&vec![payload.clone(); MAX_PENDING]));
    assert!(!empty.admits(&vec![payload; MAX_PENDING + 1]));

    let chunk: Arc<[u8]> = Arc::from(vec![0; org_sync::organization::MAX_PAYLOAD_BYTES]);
    let count = MAX_PENDING_BYTES / chunk.len();
    assert!(empty.admits(&vec![chunk.clone(); count]));
    assert!(!empty.admits(&vec![chunk; count + 1]));
}
