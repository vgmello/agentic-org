//! Engine-independent `StoreOp` and `ReadOp` wrappers for the unified tasks family (`TASK-49`, `TASK-77`).

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::Instant;

use org_proto::attachments::{AttachmentMeta, AttachmentView};
use org_proto::tasks::{
    TaskCommentReceipt, TaskCommentTaskReference, TaskDependenciesResult, TaskInspectResult,
    TasksAddDependencyParams, TasksAssignParams, TasksChecklistAddParams,
    TasksChecklistCheckParams, TasksChecklistEditParams, TasksChecklistMoveParams,
    TasksChecklistRemoveParams, TasksChecklistResult, TasksCommentParams, TasksCommentResult,
    TasksCommentsResult, TasksCreateParams, TasksFinalSummaryParams, TasksHistoryParams,
    TasksHistoryResult, TasksLabelsParams, TasksLabelsResult, TasksListParams, TasksListResult,
    TasksRemoveDependencyParams, TasksTransitionParams, TasksUnwatchParams, TasksUpdateParams,
    TasksWatchParams,
};
use org_proto::{ApiError, ErrorCode};
use org_store::{
    Ack, Actor, Change, Id, OfficeIdentity, Operation, Outcome, Refusal, Reply, Sha256, Store,
    StoreError,
};
use serde::{Deserialize, Serialize};

use crate::attachments::records::{AttachmentRecord, MetaPatch};
use crate::error::{api_refusal, parse_uuid_v7_refusal};
use crate::organization::ports::OrganizationRead;
use crate::organization::records::{EmployeeKind, EmployeeStatus, Office, OfficeRole};
use crate::tasks::features::{
    self, build_task_view, comment_to_wire, decode_refusal, step_to_wire, AddDependency,
    AssignTask, AttachToTask, ChecklistAdd, ChecklistCheck, ChecklistEdit, ChecklistMove,
    ChecklistRemove, CommentTask, CreateTask, PreparedTaskFiles, RemoveDependency, SetFinalSummary,
    TaskNumbering, TaskWriteOutcome, TransitionTask, UnwatchTask, UpdateTask,
    UpdateTaskAttachmentMeta, WatchTask,
};
use crate::tasks::ops::TaskWriteAuthority;
use crate::tasks::ports::TasksRead;
use crate::tasks::query::TaskCommentWakeContext;
use crate::tasks::records::{OfficeTaskCounterRecord, TaskCommentRecord};

use super::{OfficeEngine, ReadOp, StoreOp};

#[derive(Serialize, Deserialize)]
struct TaskCommitReply {
    task_id: String,
    #[serde(default)]
    newly_assigned_agent: Option<String>,
    #[serde(default)]
    mutated_step_ids: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct CommentCommitReply {
    task_id: String,
    comment: TaskCommentRecord,
    #[serde(default)]
    attachments: Vec<AttachmentMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    task_reference: Option<TaskCommentTaskReference>,
}

fn task_op<P: Serialize>(
    kind: &'static str,
    command_id: &str,
    actor: &str,
    params: &P,
) -> Option<Operation> {
    let id = Id::parse(command_id).ok()?;
    let actor_val = Id::parse(actor)
        .map(Actor::Employee)
        .unwrap_or(Actor::System);
    let fields = serde_json::to_vec(params).unwrap_or_default();
    Some(Operation {
        id,
        kind,
        actor: actor_val,
        fingerprint: Sha256::of_parts(&[kind.as_bytes(), b"\0", &fields]),
    })
}

fn with_reply<T: Serialize>(mut change: Change, payload: &T) -> Change {
    change.reply = serde_json::to_vec(payload).unwrap_or_default().into();
    change
}

fn commit_reply(
    change: Change,
    id: &Id,
    newly_assigned_agent: Option<Id>,
    mutated_step_ids: Vec<String>,
) -> Change {
    with_reply(
        change,
        &TaskCommitReply {
            task_id: id.as_str().to_owned(),
            newly_assigned_agent: newly_assigned_agent.map(|a| a.as_str().to_owned()),
            mutated_step_ids,
        },
    )
}

fn submit_task<E: OfficeEngine>(
    store: &Store<E>,
    op: Option<Operation>,
    decide: impl FnMut(&mut org_store::UnitOfWork<'_, E>) -> Result<Change, Refusal> + Send + 'static,
) -> Result<Result<(Reply, bool), ApiError>, StoreError> {
    submit_task_with_admission(store, op, None::<fn(&E::Tx) -> Result<(), Refusal>>, decide)
}

fn submit_task_with_admission<E: OfficeEngine>(
    store: &Store<E>,
    op: Option<Operation>,
    admit: Option<impl Fn(&E::Tx) -> Result<(), Refusal> + Send + 'static>,
    decide: impl FnMut(&mut org_store::UnitOfWork<'_, E>) -> Result<Change, Refusal> + Send + 'static,
) -> Result<Result<(Reply, bool), ApiError>, StoreError> {
    let executed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&executed);
    let mut decide = decide;
    let decide = move |uow: &mut org_store::UnitOfWork<'_, E>| {
        flag.store(true, Ordering::Relaxed);
        decide(uow)
    };
    let result = match admit {
        Some(admit) => {
            let op =
                op.ok_or_else(|| StoreError::invalid("routed task comment has no operation ID"))?;
            store.submit_with_admission(op, false, admit, decide)
        }
        None => store.submit(op, false, decide),
    };
    match result {
        Ok(reply) => Ok(Ok((reply, !executed.load(Ordering::Relaxed)))),
        Err(StoreError::Conflict) => Ok(Err(ApiError::new(
            ErrorCode::OperationReused,
            "command_id reused with different request",
        ))),
        Err(other) => Err(other),
    }
}

fn finish_view<E: OfficeEngine>(
    store: &Store<E>,
    reply: Reply,
    replayed: bool,
) -> Result<Result<TaskWriteOutcome, ApiError>, StoreError> {
    if reply.outcome == Outcome::Rejected {
        return Ok(Err(decode_refusal(&Refusal::Rejected(reply.bytes))));
    }
    let committed: TaskCommitReply = serde_json::from_slice(&reply.bytes)
        .map_err(|_| StoreError::invalid("corrupt task commit reply"))?;
    let task_id = Id::parse(&committed.task_id)
        .map_err(|_| StoreError::invalid("invalid committed task id"))?;
    let agent = (!replayed)
        .then_some(committed.newly_assigned_agent.as_deref())
        .flatten()
        .and_then(|s| Id::parse(s).ok());
    let (out, _) = store.read(|snap| {
        let Some(t) = snap.task(&task_id)? else {
            return Ok(Err(ApiError::new(
                ErrorCode::StorageError,
                "committed task missing from projection",
            )));
        };
        match build_task_view(snap, &t) {
            Ok(task) => Ok(Ok(TaskWriteOutcome {
                task,
                newly_assigned_agent: agent,
                replayed,
            })),
            Err(r) => Ok(Err(decode_refusal(&r))),
        }
    })?;
    Ok(out)
}

fn finish_checklist<E: OfficeEngine>(
    store: &Store<E>,
    reply: Reply,
    replayed: bool,
) -> Result<Result<(TasksChecklistResult, bool), ApiError>, StoreError> {
    if reply.outcome == Outcome::Rejected {
        return Ok(Err(decode_refusal(&Refusal::Rejected(reply.bytes))));
    }
    let committed: TaskCommitReply = serde_json::from_slice(&reply.bytes)
        .map_err(|_| StoreError::invalid("corrupt checklist commit reply"))?;
    let task_id = Id::parse(&committed.task_id)
        .map_err(|_| StoreError::invalid("invalid committed task id"))?;
    let (out, _) = store.read(|snap| {
        let Some(t) = snap.task(&task_id)? else {
            return Ok(Err(ApiError::new(
                ErrorCode::StorageError,
                "committed task missing from projection",
            )));
        };
        let task = match build_task_view(snap, &t) {
            Ok(v) => v,
            Err(r) => return Ok(Err(decode_refusal(&r))),
        };
        let checklist = snap
            .checklist_steps(&task_id)?
            .iter()
            .map(step_to_wire)
            .collect();
        Ok(Ok((
            TasksChecklistResult {
                task,
                checklist,
                mutated_step_ids: committed.mutated_step_ids,
            },
            replayed,
        )))
    })?;
    Ok(out)
}

fn finish_attachment(
    reply: Reply,
    label: &str,
) -> Result<Result<AttachmentView, ApiError>, StoreError> {
    if reply.outcome == Outcome::Rejected {
        return Ok(Err(decode_refusal(&Refusal::Rejected(reply.bytes))));
    }
    serde_json::from_slice::<AttachmentView>(&reply.bytes)
        .map(Ok)
        .map_err(|e| StoreError::Invalid(format!("corrupt {label} reply: {e}")))
}

pub struct TaskCreateOp {
    pub actor: String,
    pub here: OfficeIdentity,
    pub params: TasksCreateParams,
    pub numbering: Arc<TaskNumbering>,
    pub prepared_files: PreparedTaskFiles,
}

impl StoreOp for TaskCreateOp {
    type Out = Result<Result<TaskWriteOutcome, ApiError>, StoreError>;
    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        let op = task_op(
            "tasks.create",
            &self.params.command_id,
            &self.actor,
            &self.params,
        );
        let numbering = Arc::clone(&self.numbering);
        let issued: Arc<Mutex<Option<(OfficeTaskCounterRecord, bool)>>> = Arc::default();
        let decided = Arc::clone(&issued);
        let cmd = CreateTask {
            actor_member_id: self.actor,
            params: self.params,
            numbering: self.numbering,
            prepared_files: self.prepared_files,
        };
        let (reply, replayed) = match submit_task(store, op, move |uow| {
            let created = cmd.decide(uow, &self.here)?;
            let durable = created.change.ack == Ack::Durable;
            *decided.lock().unwrap_or_else(|p| p.into_inner()) = Some((created.counter, durable));
            Ok(commit_reply(
                created.change,
                &created.task_id,
                created.assigned_agent,
                Vec::new(),
            ))
        })? {
            Ok(pair) => pair,
            Err(api_err) => return Ok(Err(api_err)),
        };
        if !replayed && reply.outcome == Outcome::Completed {
            if let Some((counter, true)) = issued.lock().unwrap_or_else(|p| p.into_inner()).take() {
                numbering.flushed(&counter);
            }
        }
        finish_view(store, reply, replayed)
    }
}

pub struct TaskUpdateOp {
    pub actor: String,
    pub params: TasksUpdateParams,
    pub prepared_files: PreparedTaskFiles,
    pub authority: TaskWriteAuthority,
}

impl StoreOp for TaskUpdateOp {
    type Out = Result<Result<TaskWriteOutcome, ApiError>, StoreError>;
    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        let op = task_op(
            "tasks.update",
            &self.params.command_id,
            &self.actor,
            &self.params,
        );
        let cmd = UpdateTask {
            actor_member_id: self.actor,
            params: self.params,
            prepared_files: self.prepared_files,
            authority: self.authority,
        };
        let (reply, replayed) = match submit_task(store, op, move |uow| {
            let (change, id) = cmd.decide(uow)?;
            Ok(commit_reply(change, &id, None, Vec::new()))
        })? {
            Ok(pair) => pair,
            Err(api_err) => return Ok(Err(api_err)),
        };
        finish_view(store, reply, replayed)
    }
}

pub struct TaskAssignOp {
    pub actor: String,
    pub params: TasksAssignParams,
    pub authority: TaskWriteAuthority,
}

impl StoreOp for TaskAssignOp {
    type Out = Result<Result<TaskWriteOutcome, ApiError>, StoreError>;
    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        let op = task_op(
            "tasks.assign",
            &self.params.command_id,
            &self.actor,
            &self.params,
        );
        let cmd = AssignTask {
            actor_member_id: self.actor,
            params: self.params,
            authority: self.authority,
        };
        let (reply, replayed) = match submit_task(store, op, move |uow| {
            let (change, id, agent) = cmd.decide(uow)?;
            Ok(commit_reply(change, &id, agent, Vec::new()))
        })? {
            Ok(pair) => pair,
            Err(api_err) => return Ok(Err(api_err)),
        };
        finish_view(store, reply, replayed)
    }
}

pub struct TaskCommentOp {
    pub actor: String,
    pub params: TasksCommentParams,
    pub prepared_files: PreparedTaskFiles,
    pub authority: TaskWriteAuthority,
}

impl StoreOp for TaskCommentOp {
    type Out = Result<Result<(TasksCommentResult, bool), ApiError>, StoreError>;
    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        let (committed, replayed) = match self.commit(store, None)? {
            Ok(pair) => pair,
            Err(error) => return Ok(Err(error)),
        };
        let task_id = Id::parse(&committed.task_id)
            .map_err(|_| StoreError::invalid("invalid committed task id"))?;
        let (out, _) = store.read(|snap| {
            let Some(task) = snap.task(&task_id)? else {
                return Ok(Err(ApiError::new(
                    ErrorCode::StorageError,
                    "committed task missing from projection",
                )));
            };
            Ok(build_task_view(snap, &task)
                .map(|task| {
                    let comment = comment_to_wire(&committed.comment, committed.attachments);
                    (TasksCommentResult { task, comment }, replayed)
                })
                .map_err(|r| decode_refusal(&r)))
        })?;
        Ok(out)
    }
}

impl TaskCommentOp {
    fn commit<E: OfficeEngine>(
        self,
        store: &Store<E>,
        admit: Option<TaskCommentAdmission>,
    ) -> Result<Result<(CommentCommitReply, bool), ApiError>, StoreError> {
        let op = task_op(
            "tasks.comment",
            &self.params.command_id,
            &self.actor,
            &self.params,
        );
        let cmd = CommentTask {
            actor_member_id: self.actor,
            params: self.params,
            prepared_files: self.prepared_files,
            authority: self.authority,
        };
        let forwarded = admit.is_some();
        let admit = admit.map(|admit| move |tx: &E::Tx| admit.check(tx));
        let (reply, replayed) = match submit_task_with_admission(store, op, admit, move |uow| {
            let (change, task, comment, attachments) = cmd.decide(uow).map_err(|refusal| {
                if forwarded && matches!(refusal, Refusal::Rejected(_)) {
                    let error = decode_refusal(&refusal);
                    if error.code == ErrorCode::StorageError {
                        // This failure happened before append. Leave the key free for retry.
                        return StoreError::Internal(error.message).into();
                    }
                }
                refusal
            })?;
            let meta: Vec<AttachmentMeta> =
                attachments.iter().map(AttachmentRecord::to_meta).collect();
            Ok(with_reply(
                change,
                &CommentCommitReply {
                    task_id: task.id.clone(),
                    comment,
                    attachments: meta,
                    task_reference: forwarded.then_some(task),
                },
            ))
        })? {
            Ok(pair) => pair,
            Err(api_err) => return Ok(Err(api_err)),
        };
        if reply.outcome == Outcome::Rejected {
            return Ok(Err(decode_refusal(&Refusal::Rejected(reply.bytes))));
        }
        match serde_json::from_slice(&reply.bytes) {
            Ok(committed) => Ok(Ok((committed, replayed))),
            Err(_) if forwarded => Ok(Err(comment_confirmation_unknown())),
            Err(_) => Err(StoreError::invalid("corrupt comment commit reply")),
        }
    }
}

pub(crate) struct TaskCommentFromSatelliteOp {
    params: TasksCommentParams,
    admission: TaskCommentAdmission,
}

impl TaskCommentFromSatelliteOp {
    pub(crate) fn new(
        hq_office_id: Id,
        origin_office_id: &str,
        actor: &str,
        params: TasksCommentParams,
        deadline: Instant,
        shutdown: Arc<AtomicBool>,
    ) -> Result<Self, ApiError> {
        if !params.attachment_ids.is_empty() {
            return Err(ApiError::new(
                ErrorCode::Unavailable,
                "attaching files to a forwarded comment requires submitting it directly to HQ",
            ));
        }
        let parse = |value, field| {
            parse_uuid_v7_refusal(value, field).map_err(|refusal| decode_refusal(&refusal))
        };
        parse(&params.command_id, "command_id")?;
        parse(&params.comment_id, "comment_id")?;
        let admission = TaskCommentAdmission {
            hq_office_id,
            origin_office_id: parse(origin_office_id, "origin_office_id")?,
            actor: parse(actor, "actor")?,
            task: parse(&params.task, "task")?,
            deadline,
            shutdown,
        };
        Ok(Self { params, admission })
    }
}

struct TaskCommentAdmission {
    hq_office_id: Id,
    origin_office_id: Id,
    actor: Id,
    task: Id,
    deadline: Instant,
    shutdown: Arc<AtomicBool>,
}

impl StoreOp for TaskCommentFromSatelliteOp {
    type Out = Result<Result<(TaskCommentReceipt, bool), ApiError>, StoreError>;

    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        let command_id = self.params.command_id.clone();
        let task_id = self.admission.task.clone();
        let result = TaskCommentOp {
            actor: self.admission.actor.as_str().to_owned(),
            params: self.params,
            prepared_files: PreparedTaskFiles::none(),
            authority: TaskWriteAuthority::Local {
                office_id: self.admission.hq_office_id.clone(),
                role: OfficeRole::Hq,
                // Admission restricts this route to codes issued to HQ itself.
                removed_offices: Default::default(),
            },
        }
        .commit(store, Some(self.admission))?;
        let (committed, replayed) = match result {
            Ok(pair) => pair,
            Err(error) => return Ok(Err(error)),
        };
        let task = match committed.task_reference {
            Some(reference) => reference,
            None => {
                match read_comment_reference(store, &task_id, &command_id, &committed.comment.id) {
                    Ok(Some(reference)) => reference,
                    _ => return Ok(Err(comment_confirmation_unknown())),
                }
            }
        };
        let comment = comment_to_wire(&committed.comment, committed.attachments);
        Ok(Ok((TaskCommentReceipt { task, comment }, replayed)))
    }
}

// Existing receipts carry the recorded comment without the task reference.
// The task key is stable, and the original revision comes from its immutable event.
fn read_comment_reference<E: OfficeEngine>(
    store: &Store<E>,
    task_id: &Id,
    command_id: &str,
    comment_id: &Id,
) -> Result<Option<TaskCommentTaskReference>, StoreError> {
    let (reference, _) = store.read(|view| {
        let Some(task) = view.task(task_id)? else {
            return Ok(None);
        };
        let revision = view.task_comment_event_revision(task_id, command_id, comment_id)?;
        Ok(revision.map(|revision| TaskCommentTaskReference {
            id: task_id.to_string(),
            key: task.key(),
            revision,
        }))
    })?;
    Ok(reference)
}

fn comment_confirmation_unknown() -> ApiError {
    ApiError::new(
        ErrorCode::Timeout,
        "HQ accepted the task comment but could not read its confirmation",
    )
}

impl TaskCommentAdmission {
    fn check(&self, tx: &impl TasksRead) -> Result<(), Refusal> {
        self.check_admission_window()?;
        let denied = || {
            api_refusal(
                ErrorCode::NotAuthorized,
                "only an active agent placed in the originating satellite may forward a comment",
            )
        };
        if !has_office_role(tx, &self.origin_office_id, OfficeRole::Satellite)?
            || !tx.employee(&self.actor)?.is_some_and(|actor| {
                actor.kind == EmployeeKind::Agent && actor.status == EmployeeStatus::Active
            })
        {
            return Err(denied());
        }
        let hire = tx.hire_request_for_employee(&self.actor)?;
        if !hire
            .as_ref()
            .and_then(|hire| hire.hired_placement())
            .is_some_and(|(employee, office)| {
                employee == &self.actor && office == self.origin_office_id.as_str()
            })
        {
            return Err(denied());
        }
        let task = tx
            .task(&self.task)?
            .ok_or_else(|| api_refusal(ErrorCode::NotFound, "task not found at HQ"))?;
        let owner = task_code_office(tx, &task.office_code)?;
        if !owner.is_some_and(|owner| owner.id == self.hq_office_id && owner.role == OfficeRole::Hq)
        {
            return Err(api_refusal(
                ErrorCode::NotAuthorized,
                "the task has no known HQ write authority",
            ));
        }
        self.check_admission_window()
    }

    fn check_admission_window(&self) -> Result<(), Refusal> {
        if self.shutdown.load(Ordering::Acquire) {
            return Err(api_refusal(ErrorCode::Unavailable, "HQ office is stopping"));
        }
        if Instant::now() >= self.deadline {
            return Err(api_refusal(
                ErrorCode::Unavailable,
                "HQ could not admit the task comment before its deadline",
            ));
        }
        Ok(())
    }
}

pub(crate) struct TaskCommentWakeRead(pub(crate) Id);

impl ReadOp for TaskCommentWakeRead {
    type Out = Option<TaskCommentWakeContext>;

    fn read<S: TasksRead>(self, view: &S) -> Result<Self::Out, StoreError> {
        let Some(task) = view.task(&self.0)? else {
            return Ok(None);
        };
        let candidate_ids = view
            .task_watchers(&self.0)?
            .into_iter()
            .filter(|watcher| watcher.watcher_kind == "employee")
            .filter_map(|watcher| watcher.watcher_id)
            .chain(task.assignee_id)
            .map(|id| id.to_string())
            .collect();
        Ok(Some(TaskCommentWakeContext {
            candidate_ids,
            labels: task.labels,
        }))
    }
}

pub(crate) struct ResolveHqTaskCommentTarget {
    pub(crate) local_office_id: Id,
    pub(crate) reference: String,
}

impl ReadOp for ResolveHqTaskCommentTarget {
    type Out = Result<Option<String>, ApiError>;

    fn read<S: TasksRead>(self, snapshot: &S) -> Result<Self::Out, StoreError> {
        let Some(task) = snapshot.resolve_task(&self.reference)? else {
            return Ok(Err(ApiError::new(ErrorCode::NotFound, "task not found")));
        };
        if !has_office_role(snapshot, &self.local_office_id, OfficeRole::Satellite)? {
            return Ok(Err(ApiError::new(
                ErrorCode::Unavailable,
                "local task writer topology is unavailable",
            )));
        }
        let owner = task_code_office(snapshot, &task.office_code)?;
        Ok(match owner {
            Some(owner) if owner.id == self.local_office_id => Ok(None),
            Some(owner) if owner.role == OfficeRole::Hq => Ok(Some(task.id.as_str().to_owned())),
            Some(_) => Err(ApiError::new(
                ErrorCode::NotAuthorized,
                "submit comments on this task to its owning office",
            )),
            None => Err(ApiError::new(
                ErrorCode::Unavailable,
                "task writer topology is unavailable",
            )),
        })
    }
}

fn has_office_role(
    view: &impl OrganizationRead,
    office_id: &Id,
    role: OfficeRole,
) -> Result<bool, org_store::EngineError> {
    Ok(view
        .office(office_id)?
        .is_some_and(|office| office.role == role))
}

fn task_code_office(
    view: &impl OrganizationRead,
    code: &str,
) -> Result<Option<Office>, org_store::EngineError> {
    let Some(code) = view.office_code_by_code(code)? else {
        return Ok(None);
    };
    view.office(&code.office_id)
}

fn run_attachment_op<E: OfficeEngine>(
    store: &Store<E>,
    op: Operation,
    label: &str,
    decide: impl FnMut(&mut org_store::UnitOfWork<'_, E>) -> Result<(Change, AttachmentView), Refusal>
        + Send
        + 'static,
) -> Result<Result<AttachmentView, ApiError>, StoreError> {
    let mut decide = decide;
    let (reply, _) = match submit_task(store, Some(op), move |uow| {
        let (change, view) = decide(uow)?;
        Ok(with_reply(change, &view))
    })? {
        Ok(pair) => pair,
        Err(api_err) => return Ok(Err(api_err)),
    };
    finish_attachment(reply, label)
}

pub struct TaskAttachOp {
    pub operation: Operation,
    pub actor: String,
    pub command_id: String,
    pub record: AttachmentRecord,
    pub authority: TaskWriteAuthority,
}

impl StoreOp for TaskAttachOp {
    type Out = Result<Result<AttachmentView, ApiError>, StoreError>;
    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        let cmd = AttachToTask {
            actor_member_id: self.actor,
            command_id: self.command_id,
            record: self.record,
            authority: self.authority,
        };
        run_attachment_op(store, self.operation, "task attach", move |uow| {
            cmd.decide(uow)
        })
    }
}

pub struct TaskUpdateAttachmentMetaOp {
    pub operation: Operation,
    pub actor: String,
    pub command_id: String,
    pub attachment_id: Id,
    pub patch: MetaPatch,
    pub authority: TaskWriteAuthority,
}

impl StoreOp for TaskUpdateAttachmentMetaOp {
    type Out = Result<Result<AttachmentView, ApiError>, StoreError>;
    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        let cmd = UpdateTaskAttachmentMeta {
            actor_member_id: self.actor,
            command_id: self.command_id,
            attachment_id: self.attachment_id,
            patch: self.patch,
            authority: self.authority,
        };
        run_attachment_op(store, self.operation, "task attach meta", move |uow| {
            cmd.decide(uow)
        })
    }
}

macro_rules! simple_task_write_op {
    ($op_name:ident, $method:literal, $params_ty:ty, $cmd_ty:ident) => {
        pub struct $op_name {
            pub actor: String,
            pub params: $params_ty,
            pub authority: TaskWriteAuthority,
        }
        impl StoreOp for $op_name {
            type Out = Result<Result<TaskWriteOutcome, ApiError>, StoreError>;
            fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
                let op = task_op($method, &self.params.command_id, &self.actor, &self.params);
                let cmd = $cmd_ty {
                    actor_member_id: self.actor,
                    params: self.params,
                    authority: self.authority,
                };
                let (reply, replayed) = match submit_task(store, op, move |uow| {
                    let (change, id) = cmd.decide(uow)?;
                    Ok(commit_reply(change, &id, None, Vec::new()))
                })? {
                    Ok(pair) => pair,
                    Err(api_err) => return Ok(Err(api_err)),
                };
                finish_view(store, reply, replayed)
            }
        }
    };
}

simple_task_write_op!(
    TaskTransitionOp,
    "tasks.transition",
    TasksTransitionParams,
    TransitionTask
);
simple_task_write_op!(TaskWatchOp, "tasks.watch", TasksWatchParams, WatchTask);
simple_task_write_op!(
    TaskFinalSummaryOp,
    "tasks.final_summary",
    TasksFinalSummaryParams,
    SetFinalSummary
);
simple_task_write_op!(
    TaskUnwatchOp,
    "tasks.unwatch",
    TasksUnwatchParams,
    UnwatchTask
);
simple_task_write_op!(
    TaskAddDependencyOp,
    "tasks.add_dependency",
    TasksAddDependencyParams,
    AddDependency
);
simple_task_write_op!(
    TaskRemoveDependencyOp,
    "tasks.remove_dependency",
    TasksRemoveDependencyParams,
    RemoveDependency
);

macro_rules! checklist_write_op {
    ($op_name:ident, $method:literal, $params_ty:ty, $cmd_ty:ident) => {
        pub struct $op_name {
            pub actor: String,
            pub params: $params_ty,
            pub authority: TaskWriteAuthority,
        }
        impl StoreOp for $op_name {
            type Out = Result<Result<(TasksChecklistResult, bool), ApiError>, StoreError>;
            fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
                let op = task_op($method, &self.params.command_id, &self.actor, &self.params);
                let cmd = $cmd_ty {
                    actor_member_id: self.actor,
                    params: self.params,
                    authority: self.authority,
                };
                let (reply, replayed) = match submit_task(store, op, move |uow| {
                    let (change, id, steps) = cmd.decide(uow)?;
                    Ok(commit_reply(change, &id, None, steps))
                })? {
                    Ok(pair) => pair,
                    Err(api_err) => return Ok(Err(api_err)),
                };
                finish_checklist(store, reply, replayed)
            }
        }
    };
}

checklist_write_op!(
    TaskChecklistAddOp,
    "tasks.checklist.add",
    TasksChecklistAddParams,
    ChecklistAdd
);
checklist_write_op!(
    TaskChecklistCheckOp,
    "tasks.checklist.check",
    TasksChecklistCheckParams,
    ChecklistCheck
);
checklist_write_op!(
    TaskChecklistEditOp,
    "tasks.checklist.edit",
    TasksChecklistEditParams,
    ChecklistEdit
);
checklist_write_op!(
    TaskChecklistRemoveOp,
    "tasks.checklist.remove",
    TasksChecklistRemoveParams,
    ChecklistRemove
);
checklist_write_op!(
    TaskChecklistMoveOp,
    "tasks.checklist.move",
    TasksChecklistMoveParams,
    ChecklistMove
);

macro_rules! task_read_op {
    ($name:ident { $($f:ident : $t:ty),+ $(,)? } => $out:ty : |$this:ident, $snap:ident| $body:expr) => {
        pub struct $name { $(pub $f: $t),+ }
        impl ReadOp for $name {
            type Out = Result<$out, ApiError>;
            fn read<S: TasksRead>(self, $snap: &S) -> Result<Self::Out, StoreError> {
                let $this = self;
                Ok(($body).map_err(|r| decode_refusal(&r)))
            }
        }
    };
}

task_read_op!(TaskListRead { params: TasksListParams } => TasksListResult : |this, s| features::list_tasks(s, &this.params));
task_read_op!(TaskInspectRead { task: String, fields: Option<Vec<String>> } => TaskInspectResult : |this, s| features::inspect_task_with_fields(s, &this.task, this.fields.as_deref()));
task_read_op!(TaskDependenciesRead { task: String } => TaskDependenciesResult : |this, s| features::task_dependencies(s, &this.task));
task_read_op!(TaskCommentsRead { task: String } => TasksCommentsResult : |this, s| features::list_comments(s, &this.task));
task_read_op!(TaskHistoryRead { params: TasksHistoryParams } => TasksHistoryResult : |this, s| features::list_history_filtered(s, &this.params));
task_read_op!(TaskLabelsRead { params: TasksLabelsParams } => TasksLabelsResult : |this, s| features::list_labels(s, &this.params));
