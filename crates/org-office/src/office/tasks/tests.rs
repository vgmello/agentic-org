use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use org_proto::{
    tasks::{TasksCommentParams, TasksWatchParams},
    ErrorCode,
};
use org_store::{
    testkit::id, Ack, Actor, Change, DurablePath, Id, Outcome, Store, StoreError, Stream,
};
use serde_json::json;

use crate::error::OfficeError;
use crate::office::{testkit::TestOffice, Office};
use crate::organization::{
    features::offices::RegisterSatelliteOffice,
    records::{
        self, By, Employee, EmployeeKind, EmployeeStatus, HireProposal, HireRequest, HireState,
        Meta,
    },
    testkit::{creation_command, CREATION_AT},
};
use crate::store::open::{
    task_ops::ResolveHqTaskCommentTarget, OfficeEngine, ReceiptById, RegisterSatelliteOfficeOp,
    StoreOp,
};

struct TestOrganizationFiles(Vec<(DurablePath, Vec<u8>)>);

impl StoreOp for TestOrganizationFiles {
    type Out = Result<org_store::Reply, StoreError>;

    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        store.submit(None, false, move |uow| {
            uow.next(Stream::Organization)?;
            Ok(self
                .0
                .iter()
                .fold(Change::new(Ack::Committed), |change, (path, body)| {
                    change.put(path.clone(), body.clone())
                }))
        })
    }
}

fn register(office: &Office, operation_id: Id, office_id: Id, name: &str) {
    let reply = office
        .store
        .run(RegisterSatelliteOfficeOp {
            operation_id,
            here: office.identity.clone(),
            owner: office.owner.clone(),
            by: Actor::Employee(office.owner.clone()),
            command: RegisterSatelliteOffice {
                office_id,
                office_name: name.to_owned(),
            },
        })
        .unwrap();
    assert_eq!(reply.outcome, Outcome::Completed);
}

#[test]
fn routed_comment_checks_current_agent_placement_and_deadline_before_receipts() {
    let hq = Office::for_test(TestOffice::default());
    let hq_id = hq.identity.office_id.clone();
    let home = creation_command().team_id;
    let origin = id(0x71);
    let other = id(0x72);
    register(&hq, id(0x81), origin.clone(), "Origin");
    register(&hq, id(0x82), other.clone(), "Other");

    let mut agent = Employee {
        id: id(0x91),
        handle: "writer-agent".to_owned(),
        name: "Writer Agent".to_owned(),
        kind: EmployeeKind::Agent,
        home_team_id: home.clone(),
        role_id: None,
        reports_to_employee_id: Some(hq.owner.clone()),
        status: EmployeeStatus::Active,
        contact: None,
        title: None,
        focus: None,
        role_text: None,
        title_in_team: None,
        offboarded_at: None,
        may_hire: false,
        builtin_key: None,
        meta: Meta::created(&By::Employee(hq.owner.clone()), CREATION_AT),
        body: String::new(),
    };
    let occurred = records::time_text(CREATION_AT);
    let hire = HireRequest {
        id: id(0x92),
        revision: 2,
        state: HireState::Hired,
        requested_by_employee_id: hq.owner.clone(),
        home_team_id: home.clone(),
        role_id: None,
        proposal: HireProposal {
            name: agent.name.clone(),
            handle: agent.handle.clone(),
            office_id: Some(origin.to_string()),
            ..HireProposal::default()
        },
        reason: "Test assignment".to_owned(),
        confirmed_at: Some(occurred.clone()),
        closed_reason: None,
        employee_id: Some(agent.id.clone()),
        failed_step: None,
        created_at: occurred.clone(),
        updated_at: occurred.clone(),
    };
    let chain = [home];
    let agent_path = records::employee_path(&chain, agent.kind, &agent.id).unwrap();
    let hire_path = records::hire_request_path(&chain, &hire.id).unwrap();
    hq.store
        .run(TestOrganizationFiles(vec![
            (agent_path.clone(), records::encode_employee(&agent)),
            (hire_path, records::encode_hire_request(&hire)),
        ]))
        .unwrap();

    let task = hq
        .task_create(
            hq.owner.as_str(),
            serde_json::from_value(json!({
                "command_id": id(0xa1),
                "task_id": id(0xa2),
                "team_id": chain[0],
                "title": "HQ task",
                "assignee_id": agent.id,
                "labels": ["effort:high"],
            }))
            .unwrap(),
        )
        .unwrap()
        .unwrap()
        .task;
    assert_eq!(
        hq.store
            .read(ResolveHqTaskCommentTarget {
                local_office_id: origin.clone(),
                reference: task.key.clone(),
            })
            .unwrap()
            .0
            .unwrap()
            .as_deref(),
        Some(task.id.as_str()),
    );
    assert_eq!(
        hq.store
            .read(ResolveHqTaskCommentTarget {
                local_office_id: hq_id,
                reference: task.id.clone(),
            })
            .unwrap()
            .0
            .unwrap_err()
            .code,
        ErrorCode::Unavailable,
    );

    let command = id(0xa3);
    let params = TasksCommentParams {
        command_id: command.to_string(),
        task: task.id.clone(),
        comment_id: id(0xa4).to_string(),
        body_markdown: "One public comment".to_owned(),
        attachment_ids: vec![],
    };
    let deadline = || Instant::now() + Duration::from_secs(30);
    let shutdown = Arc::new(AtomicBool::new(false));
    let send = |peer: &Id, author: &Id, params, deadline| {
        hq.task_comment_from_satellite(
            peer.as_str(),
            author.as_str(),
            params,
            deadline,
            Arc::clone(&shutdown),
        )
        .unwrap()
    };
    assert_eq!(
        send(&other, &agent.id, params.clone(), deadline())
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized,
    );
    assert_eq!(
        send(&origin, &hq.owner, params.clone(), deadline())
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized,
    );
    assert_eq!(
        send(&origin, &agent.id, params.clone(), Instant::now())
            .unwrap_err()
            .code,
        ErrorCode::Unavailable,
    );
    assert!(hq
        .store
        .read(ReceiptById(command.clone()))
        .unwrap()
        .0
        .is_none());

    hq.store.fail_next_comment_read();
    let failed = hq
        .task_comment_from_satellite(
            origin.as_str(),
            agent.id.as_str(),
            params.clone(),
            deadline(),
            Arc::clone(&shutdown),
        )
        .unwrap_err();
    assert!(!failed.is_outcome_unknown());
    assert!(hq
        .store
        .read(ReceiptById(command.clone()))
        .unwrap()
        .0
        .is_none());

    hq.store.fail_next_snapshot();
    let (fresh, replayed) = send(&origin, &agent.id, params.clone(), deadline()).unwrap();
    // The writer accepted the comment and returned its receipt without opening a snapshot.
    assert!(hq.task_comments(&task.id).is_err());
    assert!(!replayed);
    assert_eq!(fresh.task.id, task.id);
    assert_eq!(fresh.task.key, task.key);
    assert_eq!(fresh.task.revision, task.revision + 1);
    assert_eq!(fresh.comment.author_id, agent.id.as_str());
    assert_eq!(fresh.comment.id, params.comment_id);
    assert_eq!(fresh.comment.body_markdown, params.body_markdown);
    let watch = hq
        .task_watch(
            hq.owner.as_str(),
            TasksWatchParams {
                command_id: id(0xa9).to_string(),
                task: task.id.clone(),
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(watch.task.revision, fresh.task.revision + 1);
    hq.store.fail_next_comment_read();
    let wake = hq.task_comment_wake_context(&task.id).unwrap().unwrap();
    assert_eq!(
        wake.candidate_ids,
        BTreeSet::from([agent.id.to_string(), hq.owner.to_string()])
    );
    assert_eq!(wake.labels, ["effort:high"]);
    assert_eq!(
        hq.task_comments(&task.id).unwrap().unwrap_err().code,
        ErrorCode::StorageError,
        "the wake read must leave the injected comment read failure untouched"
    );
    assert_eq!(
        send(&origin, &agent.id, params.clone(), deadline()).unwrap(),
        (fresh.clone(), true),
    );
    assert_eq!(
        send(
            &origin,
            &agent.id,
            TasksCommentParams {
                body_markdown: "Changed input".to_owned(),
                ..params.clone()
            },
            deadline()
        )
        .unwrap_err()
        .code,
        ErrorCode::OperationReused,
    );
    assert_eq!(
        send(&other, &agent.id, params.clone(), deadline())
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized,
    );
    assert_eq!(
        send(&origin, &agent.id, params.clone(), Instant::now())
            .unwrap_err()
            .code,
        ErrorCode::Unavailable,
    );
    shutdown.store(true, Ordering::Release);
    assert_eq!(
        send(&origin, &agent.id, params.clone(), deadline())
            .unwrap_err()
            .code,
        ErrorCode::Unavailable,
    );
    let cancelled_command = id(0xa7);
    let cancelled = TasksCommentParams {
        command_id: cancelled_command.to_string(),
        comment_id: id(0xa8).to_string(),
        ..params.clone()
    };
    assert_eq!(
        send(&origin, &agent.id, cancelled, deadline())
            .unwrap_err()
            .code,
        ErrorCode::Unavailable,
    );
    assert!(hq
        .store
        .read(ReceiptById(cancelled_command))
        .unwrap()
        .0
        .is_none());
    shutdown.store(false, Ordering::Release);
    let receipt = hq.store.read(ReceiptById(command)).unwrap().0.unwrap();
    assert_eq!(receipt.actor, Actor::Employee(agent.id.clone()));

    let existing = TasksCommentParams {
        command_id: id(0xaa).to_string(),
        comment_id: id(0xab).to_string(),
        body_markdown: "Comment with the existing local receipt format".to_owned(),
        ..params.clone()
    };
    let (existing_reply, _) = hq
        .task_comment(agent.id.as_str(), existing.clone())
        .unwrap()
        .unwrap();
    hq.store.fail_next_snapshot();
    assert_eq!(
        send(&origin, &agent.id, existing.clone(), deadline())
            .unwrap_err()
            .code,
        ErrorCode::Timeout
    );
    let (existing_replay, replayed) = send(&origin, &agent.id, existing, deadline()).unwrap();
    assert!(replayed);
    assert_eq!(existing_replay.task.revision, existing_reply.task.revision);
    assert_eq!(existing_replay.comment, existing_reply.comment);

    agent.status = EmployeeStatus::Inactive;
    agent.offboarded_at = Some(occurred);
    agent.meta.revision += 1;
    hq.store
        .run(TestOrganizationFiles(vec![(
            agent_path,
            records::encode_employee(&agent),
        )]))
        .unwrap();
    assert_eq!(
        send(&origin, &agent.id, params, deadline())
            .unwrap_err()
            .code,
        ErrorCode::NotAuthorized,
    );
    assert_eq!(
        hq.task_comments(&task.id).unwrap().unwrap().comments,
        vec![fresh.comment, existing_reply.comment]
    );

    let local = TasksCommentParams {
        command_id: id(0xa5).to_string(),
        task: task.key,
        comment_id: id(0xa6).to_string(),
        body_markdown: "Local person comment".to_owned(),
        attachment_ids: vec![],
    };
    let (written, replayed) = hq
        .task_comment(hq.owner.as_str(), local.clone())
        .unwrap()
        .unwrap();
    assert!(!replayed);
    assert_eq!(written.comment.author_id, hq.owner.as_str());
    assert_eq!(written.task.title, task.title);
    assert_eq!(
        hq.task_comment(hq.owner.as_str(), local).unwrap().unwrap(),
        (written, true)
    );
}

#[test]
fn office_keeps_the_typed_unknown_outcome_after_append() {
    let unknown = OfficeError::storage(StoreError::OutcomeUnknown {
        reason: "projection did not commit".to_owned(),
    });
    assert!(unknown.is_outcome_unknown());
    assert!(OfficeError::storage(StoreError::Stopped {
        path: None,
        reason: "the store stopped before answering".to_owned(),
    })
    .is_outcome_unknown());
    assert!(
        !OfficeError::storage(StoreError::Append("append failed".to_owned())).is_outcome_unknown()
    );
}
