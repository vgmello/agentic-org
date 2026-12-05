//! TASK-285 throughput checks through the production Store read and write operations.

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use org_office::delivery::ports::DeliveryRead;
use org_office::messaging::ports::{MessagingRead, SnoozeWakeQuery};
use org_office::project_docs::ports::ProjectDocsRead;
use org_office::reviews::ports::ReviewsRead;
use org_office::search::ports::SearchRead;
use org_office::testkit_support::store_open::messaging_ops::{
    ClaimMailboxReadOp, LocalTransitionInput, MailboxCheckNotifyOp, MailboxDeferOp,
    OpenOwnerInboxRead, PeekUnreadRead,
};
use org_office::{parse_rfc3339_ms, OfficeEngine, StoreOp};
use org_proto::chat::{
    ChatConversationsParams, ChatInboxParams, ChatMarkReadParams, ChatMessagesParams,
};
use org_proto::msg::{MessageLifecycleState, NotifyReason};
use org_proto::org::Position;
use org_store::{Ack, Change};
use rusqlite::{params, Connection, Transaction};

use super::messaging::seed_org_with_two_people;
use super::*;

const NOW: &str = "2026-11-30T12:00:00Z";
const CHANNEL_ID: u64 = 100;
const FIRST_MESSAGE_ID: u64 = 10_000;
const MESSAGE_COUNT: u64 = 10_000;

fn seed_history(db: &mut Connection, owner: &Id, sender: &Id) {
    let here = identity();
    let org = here.organization_id.as_str();
    let office = here.office_id.as_str();
    let tx = db.transaction().unwrap();
    tx.execute(
        "INSERT OR IGNORE INTO messaging_organizations VALUES (?1)",
        [org],
    )
    .unwrap();
    tx.execute(
        "INSERT OR IGNORE INTO messaging_offices VALUES (?1, ?2)",
        [org, office],
    )
    .unwrap();
    for person in [owner, sender] {
        tx.execute(
            "INSERT OR IGNORE INTO messaging_employees VALUES (?1, ?2)",
            params![org, person.as_str()],
        )
        .unwrap();
    }
    for channel in CHANNEL_ID..CHANNEL_ID + 20 {
        let name = format!("bench-{channel}");
        let conversation = id(channel);
        tx.execute(
            "INSERT INTO conversations (organization_id,id,kind,name,created_at)
             VALUES (?1,?2,'channel',?3,?4)",
            params![org, conversation.as_str(), name, NOW],
        )
        .unwrap();
        for person in [owner, sender] {
            tx.execute(
                "INSERT INTO conversation_memberships (organization_id,conversation_id,employee_id,joined_at)
                 VALUES (?1,?2,?3,?4)",
                params![org, conversation.as_str(), person.as_str(), NOW],
            ).unwrap();
        }
    }
    let mut insert = tx.prepare(
        "INSERT INTO messages (organization_id,id,conversation_id,sender_kind,sender_employee_id,
            sender_display_name,kind,body_markdown,created_at,origin_office_id,origin_incarnation,
            origin_sequence,org_epoch,org_sequence,content_sha256)
         VALUES (?1,?2,?3,'employee',?4,'Sender',?8,'Test message',?5,?6,
            'bench',?7,1,1,printf('%064d',0))",
    ).unwrap();
    for sequence in 1..=MESSAGE_COUNT {
        let conversation = id(CHANNEL_ID + sequence % 20);
        let message = id(FIRST_MESSAGE_ID + sequence);
        let kind = if sequence > MESSAGE_COUNT - 40 {
            "handoff"
        } else if sequence % 4 == 0 {
            "request"
        } else {
            "msg"
        };
        let created_at = format!(
            "2026-11-29T{:02}:{:02}:{:02}Z",
            9 + sequence / 3600,
            sequence / 60 % 60,
            sequence % 60
        );
        insert
            .execute(params![
                org,
                message.as_str(),
                conversation.as_str(),
                sender.as_str(),
                created_at,
                office,
                i64::try_from(sequence).unwrap(),
                kind,
            ])
            .unwrap();
    }
    drop(insert);
    tx.execute(
        "INSERT INTO messaging_local_meta (organization_id,message_id,local_seq)
         SELECT organization_id,id,origin_sequence FROM messages WHERE organization_id=?1",
        [org],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO message_recipient_states (organization_id,message_id,conversation_id,employee_id,
            state,updated_at,owner_office_id,origin_incarnation,origin_sequence,org_epoch,org_sequence)
         SELECT organization_id,id,conversation_id,
                CASE WHEN kind = 'request' AND origin_sequence % 8 = 4 THEN ?6 ELSE ?2 END,
                CASE WHEN origin_sequence > ?5-40 THEN 'unread'
                     WHEN origin_sequence % 2 = 0 THEN 'read' ELSE 'done' END,
                ?3,?4,'bench',origin_sequence,1,1 FROM messages WHERE organization_id=?1",
        params![org, owner.as_str(), NOW, office, i64::try_from(MESSAGE_COUNT).unwrap(), sender.as_str()],
    ).unwrap();
    seed_closed_asks(&tx, org, owner);
    tx.commit().unwrap();
    db.execute_batch("ANALYZE; PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
}

fn seed_closed_asks(tx: &Transaction<'_>, scope: &str, owner: &Id) {
    let card = serde_json::json!({
        "card": { "questions": [], "wait_ms": 60_000, "wait_until": NOW }
    });
    tx.execute(
        "UPDATE messages SET metadata_json = ?2 WHERE organization_id = ?1 AND kind = 'request'",
        params![scope, card.to_string()],
    )
    .unwrap();
    let closed = serde_json::json!({
        "kind": "withdrawal",
        "record": { "by": owner.as_str(), "at": NOW }
    });
    tx.execute(
        "INSERT INTO messaging_answers
            (organization_id,conversation_id,message_id,employee_id,revision,reason,answer_json)
         SELECT organization_id,conversation_id,id,?2,1,'origin-close',?3
          FROM messages WHERE organization_id = ?1 AND kind = 'request'",
        params![scope, owner.as_str(), closed.to_string()],
    )
    .unwrap();
}

struct HoldHistoryRead {
    caller: Id,
    started: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

impl ReadOp for HoldHistoryRead {
    type Out = ();

    fn read<S: TasksRead + ProjectDocsRead + DeliveryRead + ReviewsRead + SearchRead>(
        self,
        snapshot: &S,
    ) -> Result<Self::Out, StoreError> {
        let history = ChatMessagesRead {
            owner: self.caller.clone(),
            caller: self.caller,
            params: ChatMessagesParams {
                conversation: Some(id(CHANNEL_ID).as_str().to_owned()),
                limit: Some(20),
                ..Default::default()
            },
            now_utc: NOW.to_owned(),
        }
        .read(snapshot)?
        .unwrap();
        assert_eq!(history.messages.len(), 20);
        self.started.send(()).unwrap();
        self.release.recv_timeout(Duration::from_secs(10)).unwrap();
        Ok(())
    }
}

fn passive_checkpoint(db: &Connection) -> (i64, i64, i64) {
    db.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })
    .unwrap()
}

fn mark_read_with_wal_contention(store: &OfficeStore, owner: &Id, db: &Connection) -> Duration {
    let (started, holding) = mpsc::channel();
    let (release, wait_for_release) = mpsc::channel();
    let (elapsed, pinned) = thread::scope(|scope| {
        let reader = scope.spawn(move || {
            store.read(HoldHistoryRead {
                caller: owner.clone(),
                started,
                release: wait_for_release,
            })
        });
        holding.recv_timeout(Duration::from_secs(10)).unwrap();

        let elapsed = p95(|sample| {
            let message = id(FIRST_MESSAGE_ID + (sample + 1) * 20);
            let result = store
                .run(ChatMarkReadOp {
                    here: identity(),
                    owner: owner.clone(),
                    caller: owner.clone(),
                    params: ChatMarkReadParams {
                        conversation_id: id(CHANNEL_ID).as_str().to_owned(),
                        last_read_message_id: Some(message.as_str().to_owned()),
                        dry_run: false,
                    },
                    now_utc: NOW.to_owned(),
                })
                .unwrap()
                .unwrap();
            assert!(result.advanced);
        });
        let pinned = passive_checkpoint(db);
        release.send(()).unwrap();
        reader.join().unwrap().unwrap();
        (elapsed, pinned)
    });

    let (busy, frames, checkpointed) = pinned;
    assert_eq!(busy, 0, "PASSIVE reported a separate checkpoint busy");
    assert!(
        frames > checkpointed && checkpointed >= 0,
        "the overlapping history reader should pin WAL frames: {checkpointed}/{frames}"
    );
    let (busy, frames, checkpointed) = passive_checkpoint(db);
    assert_eq!(busy, 0, "PASSIVE could not drain after the reader exited");
    assert!(
        frames >= 0 && frames == checkpointed,
        "WAL backlog remained after the reader exited"
    );
    elapsed
}

fn p95(mut operation: impl FnMut(u64)) -> Duration {
    let mut samples = Vec::with_capacity(64);
    for sample in 0..72 {
        let started = Instant::now();
        operation(sample);
        if sample >= 8 {
            samples.push(started.elapsed());
        }
    }
    samples.sort_unstable();
    samples[60]
}

fn read_timings(store: &OfficeStore, owner: &Id) -> [(&'static str, Duration); 5] {
    [
        (
            "list_conversations",
            p95(|_| {
                let (result, _) = store
                    .read(ListConversationsRead {
                        viewer: owner.clone(),
                        owner: owner.clone(),
                        params: ChatConversationsParams::default(),
                        now_utc: NOW.to_owned(),
                    })
                    .unwrap();
                assert!(result.conversations.len() >= 20);
            }),
        ),
        (
            "list_chat_messages",
            p95(|_| {
                let (result, _) = store
                    .read(ChatMessagesRead {
                        owner: owner.clone(),
                        caller: owner.clone(),
                        params: ChatMessagesParams {
                            conversation: Some(id(CHANNEL_ID).as_str().to_owned()),
                            limit: Some(20),
                            ..Default::default()
                        },
                        now_utc: NOW.to_owned(),
                    })
                    .unwrap();
                assert_eq!(result.unwrap().messages.len(), 20);
            }),
        ),
        (
            "list_chat_inbox",
            p95(|_| {
                let (result, _) = store
                    .read(ChatInboxRead {
                        owner: owner.clone(),
                        caller: owner.clone(),
                        params: ChatInboxParams {
                            limit: Some(20),
                            ..Default::default()
                        },
                    })
                    .unwrap();
                assert_eq!(result.unwrap().items.len(), 20);
            }),
        ),
        (
            "OpenOwnerInboxRead",
            p95(|_| {
                let (result, _) = store
                    .read(OpenOwnerInboxRead {
                        owner: owner.clone(),
                        limit: 20,
                    })
                    .unwrap();
                assert_eq!(result.len(), 20);
            }),
        ),
        (
            "PeekUnreadRead",
            p95(|_| {
                let (result, _) = store
                    .read(PeekUnreadRead {
                        to_member_id: owner.clone(),
                        owner: owner.clone(),
                        from_member_id: None,
                        urgent_only: false,
                        after_seq: None,
                        now_utc: NOW.to_owned(),
                    })
                    .unwrap();
                assert!(result.message.is_some());
            }),
        ),
    ]
}

#[test]
#[ignore = "Run explicitly with --release on an unloaded host for the 2 ms target"]
fn messaging_store_operations_p95_at_ten_thousand_messages_and_wal_checkpoint() {
    let place = Place::new();
    let (store, owner, sender) = seed_org_with_two_people(&place, sqlite_engine());
    let projection = place
        .config(sqlite_engine(), Opening::Existing)
        .projection_path();
    let mut db =
        Connection::open(projection.parent().unwrap().join("protected/messaging.db")).unwrap();
    db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    seed_history(&mut db, &owner, &sender);
    store.close().unwrap();
    let store = place.reopen(sqlite_engine());

    let mut timings = read_timings(&store, &owner).to_vec();
    timings.push((
        "mark_read",
        mark_read_with_wal_contention(&store, &owner, &db),
    ));
    timings.push((
        "MailboxCheckNotifyOp",
        p95(|_| {
            let result = store
                .run(MailboxCheckNotifyOp {
                    here: identity(),
                    to_member_id: owner.clone(),
                    after_task: true,
                    urgent_only: false,
                    sweep_before_utc: NOW.to_owned(),
                    now_utc: NOW.to_owned(),
                })
                .unwrap()
                .unwrap();
            assert_eq!(result.len(), 40);
        }),
    ));
    for (operation, elapsed) in &timings {
        eprintln!("{operation} p95 {elapsed:?}");
    }
    assert!(
        timings
            .iter()
            .all(|(_, elapsed)| *elapsed < Duration::from_millis(2)),
        "{timings:?}"
    );
    store.close().unwrap();
}

#[test]
#[ignore = "Run explicitly to compare notification sweeps under future snooze load"]
fn mailbox_notify_p95_with_future_snoozes_and_wide_messages() {
    let place = Place::new();
    let (store, owner, sender) = seed_org_with_two_people(&place, sqlite_engine());
    let projection = place
        .config(sqlite_engine(), Opening::Existing)
        .projection_path();
    let mut db =
        Connection::open(projection.parent().unwrap().join("protected/messaging.db")).unwrap();
    db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    seed_history(&mut db, &owner, &sender);
    store.close().unwrap();

    let measure = |store: &OfficeStore| {
        p95(|_| {
            let candidates = store
                .run(MailboxCheckNotifyOp {
                    here: identity(),
                    to_member_id: owner.clone(),
                    after_task: true,
                    urgent_only: false,
                    sweep_before_utc: NOW.to_owned(),
                    now_utc: NOW.to_owned(),
                })
                .unwrap()
                .unwrap();
            assert_eq!(candidates.len(), 40);
            assert!(candidates.iter().all(|row| row.reason == NotifyReason::New));
        })
    };

    let store = place.reopen(sqlite_engine());
    let before = measure(&store);
    store.close().unwrap();
    let future_count = db
        .execute(
            "UPDATE message_recipient_states
             SET state = 'snoozed', snoozed_until = '2026-12-01T12:00:00.000Z'
             WHERE organization_id = ?1 AND employee_id = ?2 AND state IN ('done', 'read')",
            params![identity().organization_id.as_str(), owner.as_str()],
        )
        .unwrap();
    assert!(future_count > 8_000);
    db.execute(
        "UPDATE messages
         SET body_markdown = printf('%.*c', 4096, 'x')
         WHERE organization_id = ?1 AND id IN (
             SELECT message_id FROM message_recipient_states
             WHERE organization_id = ?1 AND employee_id = ?2 AND state = 'snoozed'
         )",
        params![identity().organization_id.as_str(), owner.as_str()],
    )
    .unwrap();

    // Raw fixture writes bypass the store transaction that classifies snooze deadlines.
    let classified = db
        .execute(
            "UPDATE messaging_snoozed_order
             SET deadline_ms = 1000 * unixepoch(deadline_text), pending = 0
             WHERE organization_id = ?1 AND employee_id = ?2 AND pending = 1",
            params![identity().organization_id.as_str(), owner.as_str()],
        )
        .unwrap();
    assert_eq!(classified, future_count);
    let indexed: i64 = db
        .query_row(
            "SELECT count(*) FROM messaging_snoozed_order
             WHERE organization_id = ?1 AND employee_id = ?2 AND pending = 0
               AND deadline_ms > 1000 * unixepoch(?3)",
            params![identity().organization_id.as_str(), owner.as_str(), NOW],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(indexed, i64::try_from(future_count).unwrap());

    let store = place.reopen(sqlite_engine());
    let after = measure(&store);
    store.close().unwrap();
    eprintln!("MailboxCheckNotifyOp p95 without future snoozes: {before:?}; with {future_count}: {after:?}");
}

fn defer_benchmark_delivery(store: &OfficeStore, recipient: &Id, message: &str) {
    let here = identity();
    let snoozed = store
        .run(MailboxDeferOp {
            here: here.clone(),
            input: LocalTransitionInput {
                id: message.to_owned(),
                to_member_id: recipient.clone(),
                state: MessageLifecycleState::Snoozed,
                snoozed_until: Some(NOW.to_owned()),
                snooze_after_task: false,
                reason: None,
                now_utc: "2026-11-30T11:59:00Z".to_owned(),
                owner_office_id: here.office_id.clone(),
                origin_incarnation: here.journal_incarnation.as_str().to_owned(),
                org_position: Position { epoch: 1, seq: 1 },
                expired_waiting_person: false,
            },
        })
        .unwrap()
        .unwrap();
    assert_eq!(snoozed.state, MessageLifecycleState::Snoozed);
}

fn measure_due_wake(store: &OfficeStore, recipient: &Id, message: &str) -> Duration {
    let op = MailboxCheckNotifyOp {
        here: identity(),
        to_member_id: recipient.clone(),
        after_task: false,
        urgent_only: false,
        sweep_before_utc: NOW.to_owned(),
        now_utc: NOW.to_owned(),
    };
    let started = Instant::now();
    let candidates = store.run(op).unwrap().unwrap();
    let wake = started.elapsed();
    assert!(candidates.iter().any(|candidate| {
        candidate.header.id == message
            && candidate.reason == NotifyReason::Due
            && candidate.header.state == MessageLifecycleState::Unread
    }));
    wake
}

struct MeasureDueWriterSelection {
    recipient: Id,
    message: Id,
}

impl StoreOp for MeasureDueWriterSelection {
    type Out = Duration;

    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Duration {
        let snoozes = SnoozeWakeQuery {
            after_task: false,
            now_ms: parse_rfc3339_ms(NOW),
        };
        let (send, receive) = mpsc::channel();
        store
            .check(move |uow| {
                let mut found = false;
                let started = Instant::now();
                let selected = uow.view().visit_notification_deliveries(
                    &self.recipient,
                    snoozes,
                    false,
                    NOW,
                    &mut |row| {
                        found |= row.message.id == self.message.as_str()
                            && snoozes.reason(
                                row.delivery.snoozed_until.as_deref(),
                                row.delivery.snooze_after_task,
                            ) == Some(NotifyReason::Due);
                    },
                );
                send.send((started.elapsed(), found, selected)).unwrap();
                Ok(Change::new(Ack::Committed))
            })
            .unwrap();
        let (elapsed, found, selected) = receive.try_iter().last().unwrap();
        selected.unwrap();
        assert!(found, "due delivery must be selected inside the writer");
        elapsed
    }
}

#[test]
#[ignore = "Run explicitly with --release on an unloaded host for the 2 ms target"]
fn mailbox_notify_due_write_p95_at_ten_thousand_messages() {
    let place = Place::new();
    let (store, owner, recipient) = seed_org_with_two_people(&place, sqlite_engine());
    let projection = place
        .config(sqlite_engine(), Opening::Existing)
        .projection_path();
    let mut db =
        Connection::open(projection.parent().unwrap().join("protected/messaging.db")).unwrap();
    db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    seed_history(&mut db, &owner, &recipient);
    store.close().unwrap();

    // This recipient has historical deliveries elsewhere. The target conversation has one
    // delivery for them, so the real wake measures a one-row canonical snapshot.
    let here = identity();
    let org = here.organization_id.as_str();
    let message = id(FIRST_MESSAGE_ID + MESSAGE_COUNT - 19);
    let conversation = id(CHANNEL_ID + 1);
    let tx = db.transaction().unwrap();
    assert_eq!(
        tx.execute(
            "UPDATE messages SET sender_employee_id = ?3 WHERE organization_id = ?1 AND id = ?2",
            params![org, message.as_str(), owner.as_str()],
        )
        .unwrap(),
        1
    );
    assert_eq!(
        tx.execute(
            "UPDATE message_recipient_states SET employee_id = ?3
              WHERE organization_id = ?1 AND message_id = ?2 AND employee_id = ?4",
            params![org, message.as_str(), recipient.as_str(), owner.as_str()],
        )
        .unwrap(),
        1
    );
    tx.execute(
        "UPDATE messaging_local_meta SET local_seq = local_seq
           WHERE organization_id = ?1 AND message_id = ?2",
        params![org, message.as_str()],
    )
    .unwrap();
    let target_deliveries: i64 = tx
        .query_row(
            "SELECT count(*) FROM message_recipient_states
               WHERE organization_id = ?1 AND conversation_id = ?2 AND employee_id = ?3",
            params![org, conversation.as_str(), recipient.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(target_deliveries, 1);
    tx.commit().unwrap();

    let store = place.reopen(sqlite_engine());
    let mut wakes = Vec::with_capacity(64);
    for sample in 0..72 {
        defer_benchmark_delivery(&store, &recipient, message.as_str());
        let wake = measure_due_wake(&store, &recipient, message.as_str());
        if sample >= 8 {
            wakes.push(wake);
        }
    }

    // Run the query probe after the committed samples so it cannot prewarm their data.
    defer_benchmark_delivery(&store, &recipient, message.as_str());
    let mut selections = Vec::with_capacity(64);
    for sample in 0..72 {
        let selection = store.run(MeasureDueWriterSelection {
            recipient: recipient.clone(),
            message: message.clone(),
        });
        if sample >= 8 {
            selections.push(selection);
        }
    }
    store.close().unwrap();
    wakes.sort_unstable();
    selections.sort_unstable();
    let (wake_p95, selection_p95) = (wakes[60], selections[60]);
    eprintln!(
        "MailboxCheckNotifyOp committed wake p95 {wake_p95:?}, writer selection p95 {selection_p95:?}"
    );
    assert!(wake_p95 < Duration::from_millis(2), "{wake_p95:?}");
}

#[test]
#[ignore = "Run explicitly with --release to measure recipient snapshot writes"]
fn mailbox_claim_and_due_snooze_p95_with_recipient_history() {
    let place = Place::new();
    let (store, owner, sender) = seed_org_with_two_people(&place, sqlite_engine());
    let projection = place
        .config(sqlite_engine(), Opening::Existing)
        .projection_path();
    let mut db =
        Connection::open(projection.parent().unwrap().join("protected/messaging.db")).unwrap();
    db.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    seed_history(&mut db, &owner, &sender);
    store.close().unwrap();
    let store = place.reopen(sqlite_engine());
    let here = identity();
    let message = id(FIRST_MESSAGE_ID + MESSAGE_COUNT).as_str().to_owned();
    let mut wakes = Vec::with_capacity(64);
    let mut claims = Vec::with_capacity(64);
    for sample in 0..72 {
        defer_benchmark_delivery(&store, &owner, &message);
        let wake = measure_due_wake(&store, &owner, &message);

        let started = Instant::now();
        let claimed = store
            .run(ClaimMailboxReadOp {
                here: here.clone(),
                owner: owner.clone(),
                to_member_id: owner.clone(),
                id: Some(message.clone()),
                now_utc: NOW.to_owned(),
            })
            .unwrap()
            .unwrap()
            .unwrap();
        let claim = started.elapsed();
        assert_eq!(claimed.message.header.state, MessageLifecycleState::Read);
        if sample >= 8 {
            wakes.push(wake);
            claims.push(claim);
        }
    }
    wakes.sort_unstable();
    claims.sort_unstable();
    eprintln!("due snooze p95 {:?}", wakes[60]);
    eprintln!("mailbox claim p95 {:?}", claims[60]);
    store.close().unwrap();
}
