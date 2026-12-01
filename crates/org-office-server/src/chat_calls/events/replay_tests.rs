use std::sync::Arc;

use org_office::{
    organization_family::records::{ModelProfile, ProviderConnection},
    testkit_support::store_open::{OfficeEngine, StoreOp},
    Office, TestOffice,
};
use org_proto::chat::ChatEventsPollParams;
use org_store::{testkit::id, Ack, Actor, Change, Operation, Sha256, Store, StoreError, Stream};

use super::*;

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
                    fingerprint: Sha256::of(b"historical-poll-fixture"),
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

struct NoRuntime;

impl crate::watcher::WatcherRuntimeProvider for NoRuntime {
    fn runtime_for_profile(
        &self,
        _: &ModelProfile,
        _: Option<&ProviderConnection>,
    ) -> Option<Arc<dyn org_copilot::CopilotRuntime>> {
        None
    }
}

fn service(office: Arc<Office>) -> ChatService {
    let live = Arc::new(crate::live::LiveEvents::for_owner(
        Box::new(|| {}),
        office.owner_member_id().into(),
    ));
    let mailbox = Arc::new(org_mailbox::Mailbox::new(
        Arc::new(crate::mailbox_store::OfficeMailboxStore::new(Arc::clone(
            &office,
        ))),
        Arc::new(crate::directory::OfficeDirectory::of(Arc::clone(&office))),
        org_mailbox::OfficeIdentity {
            office_id: office.info().office_id.clone(),
            incarnation: office.journal_incarnation().to_owned(),
            is_hq: true,
        },
        Arc::new(org_mailbox::SystemClock),
        Arc::clone(&live) as Arc<dyn org_mailbox::MessageEvents>,
    ));
    let watcher = Arc::new(crate::watcher::ChannelWatcher::new(
        Arc::clone(&office),
        None,
        Arc::new(NoRuntime),
        crate::watcher::WatcherConfig::default(),
    ));
    ChatService::with_watcher(office, live, mailbox, None, watcher)
}

#[test]
fn owner_poll_requests_resnapshot_for_unsafe_history_and_nonowners_get_no_org_replay() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let before = office.org_position().unwrap().seq;
    office.store_for_test().run(HistoricalApply).unwrap();
    let service = service(Arc::clone(&office));
    let params = ChatEventsPollParams {
        after_org_seq: Some(before),
        after_org_epoch: Some(org_proto::org::ORG_FEED_EPOCH),
        after_live_seq: Some(0),
        after_presence_seq: Some(0),
        wait_ms: None,
    };
    let request = Request::new::<ChatEventsPoll>(1, &params).unwrap();
    let stopping = AtomicBool::new(false);
    let owner = service
        .handle_events_poll(office.owner_member_id(), true, &stopping, &request)
        .into_result::<ChatEventsPoll>()
        .unwrap();
    assert!(owner.snapshot_required);
    assert_eq!(owner.org_head_seq, before + 1);
    assert!(owner.org_changes.is_empty());

    let member = service
        .handle_events_poll(office.owner_member_id(), false, &stopping, &request)
        .into_result::<ChatEventsPoll>()
        .unwrap();
    assert!(!member.snapshot_required);
    assert!(member.org_changes.is_empty());

    let fresh = Request::new::<ChatEventsPoll>(
        2,
        &ChatEventsPollParams {
            after_org_seq: Some(before + 1),
            ..params
        },
    )
    .unwrap();
    let resumed = service
        .handle_events_poll(office.owner_member_id(), true, &stopping, &fresh)
        .into_result::<ChatEventsPoll>()
        .unwrap();
    assert!(!resumed.snapshot_required);
    assert!(resumed.org_changes.is_empty());
}

#[test]
fn owner_poll_rejects_unversioned_and_epoch_one_cursors_at_the_current_head() {
    let _spawn = crate::transfer::tests::without_process_spawn();
    let office = Arc::new(Office::for_test(TestOffice::default()));
    let position = office.org_position().unwrap();
    let service = service(Arc::clone(&office));
    let stopping = AtomicBool::new(false);
    for epoch in [None, Some(1), Some(position.epoch)] {
        let request = Request::new::<ChatEventsPoll>(
            1,
            &ChatEventsPollParams {
                after_org_seq: Some(position.seq),
                after_org_epoch: epoch,
                ..ChatEventsPollParams::default()
            },
        )
        .unwrap();
        let reply = service
            .handle_events_poll(office.owner_member_id(), true, &stopping, &request)
            .into_result::<ChatEventsPoll>()
            .unwrap();
        assert_eq!(reply.snapshot_required, epoch != Some(position.epoch));
        assert!(reply.org_changes.is_empty());
    }
}
