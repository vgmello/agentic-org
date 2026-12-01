use org_office::testkit_support::store_open::{OfficeEngine, StoreOp};
use org_office::TestOffice;
use org_proto::{ErrorCode, Request, Subscribe, SubscribeParams};
use org_store::{testkit::id, Ack, Actor, Change, Operation, Sha256, Store, StoreError, Stream};

use super::*;

/// A durable receipt produced by the previous replicated-file implementation: the
/// generation is allocated, but its reply does not contain that generation.
struct HistoricalApply;

impl StoreOp for HistoricalApply {
    type Out = Result<(), StoreError>;

    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        store
            .submit(
                Some(Operation {
                    id: id(9000),
                    kind: "organization.apply_replicated_files",
                    actor: Actor::System,
                    fingerprint: Sha256::of(b"historical-replay-fixture"),
                }),
                true,
                |uow| {
                    uow.next(Stream::Organization)?;
                    Ok(Change::new(Ack::Durable))
                },
            )
            .map(|_| ())
    }
}

#[test]
fn a_real_office_feed_requires_resnapshot_for_ambiguous_history_and_preserves_app_authority() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let feed = OfficeOrgFeed::new(Arc::clone(&office), Arc::new(FeedWake::new()));
    let before = feed.head().unwrap();
    assert_eq!(before, office.org_snapshot().unwrap().position);
    assert!(feed.can_resume_from(before).unwrap());
    office.store_for_test().run(HistoricalApply).unwrap();
    let head = feed.head().unwrap();
    assert_eq!(head.seq, before.seq + 1);
    let request = Request::new::<Subscribe>(
        1,
        &SubscribeParams {
            from_position: Some(before),
            ..SubscribeParams::default()
        },
    )
    .unwrap();
    let refusal = crate::follow::begin(&request, &feed, true, false).unwrap_err();
    assert_eq!(refusal.code, ErrorCode::SnapshotRequired);
    let unauthorized = crate::follow::begin(&request, &feed, false, false).unwrap_err();
    assert_eq!(unauthorized.code, ErrorCode::NotAuthorized);
    let resumed = Request::new::<Subscribe>(
        2,
        &SubscribeParams {
            from_position: Some(head),
            ..SubscribeParams::default()
        },
    )
    .unwrap();
    assert_eq!(
        crate::follow::begin(&resumed, &feed, true, false).unwrap(),
        head
    );
    assert!(feed.changes_after(head, 1).unwrap().is_empty());
    assert_eq!(head.epoch, org_proto::org::ORG_FEED_EPOCH);
    // A legacy cursor can collide even with the current head.
    let legacy = Position {
        epoch: 1,
        seq: head.seq,
    };
    let request = Request::new::<Subscribe>(
        3,
        &SubscribeParams {
            from_position: Some(legacy),
            ..SubscribeParams::default()
        },
    )
    .unwrap();
    assert_eq!(
        crate::follow::begin(&request, &feed, true, false)
            .unwrap_err()
            .code,
        ErrorCode::SnapshotRequired
    );
    assert!(feed.changes_after(legacy, 1).is_err());
}
