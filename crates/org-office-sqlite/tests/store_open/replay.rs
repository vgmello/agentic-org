use org_office::replication::state_files::ApplyReplicatedFiles;
use org_proto::org::{OrgChange, OrgChangedData};
use org_store::{Ack, Change, Operation, Sha256, Stream};

use super::*;

struct WorkReceipt(u64);

impl StoreOp for WorkReceipt {
    type Out = Result<Reply, StoreError>;

    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        store.submit(
            Some(Operation {
                id: id(self.0),
                kind: "test.work",
                actor: Actor::System,
                fingerprint: Sha256::of(&self.0.to_le_bytes()),
            }),
            true,
            |uow| {
                uow.next(Stream::Work)?;
                Ok(Change::new(Ack::Durable))
            },
        )
    }
}

fn replay(store: &OfficeStore, limit: usize) -> Vec<OrgChangedData> {
    let mut after_seq = 0;
    let mut out = Vec::new();
    loop {
        let (page, _) = store
            .read(OrgChangesAfterRead {
                owner: id(CREATOR),
                after_seq,
                limit,
            })
            .unwrap();
        let page = page.expect("a complete replay window");
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= limit);
        let next = page.last().unwrap().position.seq;
        assert!(next > after_seq);
        after_seq = next;
        out.extend(page);
    }
    out
}

#[test]
fn production_replay_pages_interleaved_journal_entries_and_survives_reopen_on_both_engines() {
    for engine in engines() {
        let place = Place::new();
        let store = place.create(engine.clone());
        create_organization(&store, 1).unwrap();
        for n in 0..20 {
            store.run(WorkReceipt(1000 + n)).unwrap();
            assert_eq!(
                create_team(&store, 2000 + n, 3000 + n).unwrap().outcome,
                Outcome::Completed
            );
            // A rejected retry-shaped command occupies the journal, but no organization generation.
            assert_eq!(
                create_team(&store, 4000 + n, 3000 + n).unwrap().outcome,
                Outcome::Rejected
            );
        }
        let before_apply = store.read(DirectoryGeneration).unwrap().0;
        let applied = store
            .run(ApplyReplicatedFilesOp {
                operation_id: id(5000),
                actor: Actor::System,
                command: ApplyReplicatedFiles {
                    files: Vec::new(),
                    rehome_tasks: false,
                    task_revisions: BTreeMap::new(),
                },
            })
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&applied.bytes).unwrap();
        assert_eq!(reply["generation"].as_u64(), Some(before_apply + 1));
        let snapshot = store
            .read(DirectorySnapshot { owner: id(CREATOR) })
            .unwrap()
            .0;
        let expected = replay(&store, 1);
        assert_eq!(
            expected
                .iter()
                .map(|event| event.position.seq)
                .collect::<Vec<_>>(),
            (2..=snapshot.position.seq).collect::<Vec<_>>()
        );
        for event in &expected {
            for change in &event.changes {
                if let OrgChange::TeamUpserted { team } = change {
                    assert_eq!(
                        snapshot.teams.iter().find(|row| row.id == team.id),
                        Some(team)
                    );
                }
            }
        }
        assert_eq!(replay(&store, 7), expected);
        assert_eq!(replay(&store, usize::MAX), expected);
        store.sync().unwrap();
        drop(store);
        let reopened = place.reopen(engine);
        assert_eq!(replay(&reopened, 3), expected);
    }
}
