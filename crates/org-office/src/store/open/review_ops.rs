//! Engine-independent `ReadOp` and `StoreOp` wrappers for universal reviews (`TASK-92.1`).

use org_proto::attachments::AttachmentTargetKind;
use org_proto::reviews::{
    ReviewCloseParams, ReviewFindingParams, ReviewFindingResult, ReviewInspectParams,
    ReviewInspectResult, ReviewListParams, ReviewListResult, ReviewMergeParams, ReviewMergeResult,
    ReviewMutationResult, ReviewRequestParams, ReviewResubmitParams, ReviewRoundResult,
    ReviewRouteParams, ReviewRouteResult, ReviewVerdictParams, ReviewVerdictResult,
};
use org_proto::{ApiError, ErrorCode};
use org_store::{
    Actor, Change, EngineError, Id, Operation, Outcome, Refusal, Sha256, Store, StoreError,
    UnitOfWork,
};
use serde::de::DeserializeOwned;

use crate::organization::records::{Employee, EmployeeKind, EmployeeStatus, TeamStatus};
use crate::projects::records::Project;
use crate::reviews::features::{
    check_merge_authorization, decide_close, decide_finding, decide_merged, decide_request,
    decide_resubmit, decide_route, decide_verdict_with_session, decode_refusal, inspect_review,
    list_events, list_reviews, ReviewInspectSections,
};
use crate::reviews::ports::{
    ReviewActorInfo, ReviewAttachmentInfo, ReviewContextRead, ReviewListQuery, ReviewProjectInfo,
    ReviewTaskInfo, ReviewsRead,
};
use crate::reviews::records::{
    OfficeReviewCounterRecord, ResolvedCodePin, ReviewEventRecord, ReviewFindingRecord,
    ReviewFindingReplyRecord, ReviewRecord, ReviewReviewerRecord, ReviewRoundRecord,
};
use crate::tasks::features::TransitionTask;
use crate::tasks::ops::TaskWriteAuthority;
use crate::tasks::ports::TasksRead;
use org_proto::tasks::{TaskStatus, TasksTransitionParams};

use super::{OfficeEngine, ReadOp, StoreOp};

type Answer<T> = Result<Result<T, ApiError>, StoreError>;

fn to_actor(e: Employee, owner: Option<&Id>) -> ReviewActorInfo {
    let is_person = e.kind == EmployeeKind::Person;
    let active = e.status == EmployeeStatus::Active;
    ReviewActorInfo {
        is_owner: is_person && active && owner == Some(&e.id),
        id: e.id,
        is_person,
        active,
        home_team_id: e.home_team_id,
        is_builtin: e.builtin_key.is_some(),
    }
}

fn to_project(p: Project) -> ReviewProjectInfo {
    ReviewProjectInfo {
        id: p.id,
        owner_team_id: p.owner_team_id,
        contributing_team_ids: p.contributing_team_ids,
        repository_ids: p
            .repositories
            .into_iter()
            .map(|r| r.repository_id)
            .collect(),
        archived: p.archived,
    }
}

struct ReviewView<'a, S: ?Sized>(&'a S, Option<&'a Id>);

impl<'a, S: ?Sized> ReviewView<'a, S> {
    fn new(inner: &'a S) -> Self {
        Self(inner, None)
    }

    fn with_owner(inner: &'a S, owner: &'a Id) -> Self {
        Self(inner, Some(owner))
    }
}

macro_rules! fwd_reviews_read {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)+) => {
        impl<S: ReviewsRead + ?Sized> ReviewsRead for ReviewView<'_, S> {
            $(fn $name(&self $(, $arg: $ty)*) -> Result<$ret, EngineError> {
                self.0.$name($($arg),*)
            })+
        }
    };
}

fwd_reviews_read! {
    review(id: &Id) -> Option<ReviewRecord>;
    review_by_key(c: &str, n: u64) -> Option<ReviewRecord>;
    list_reviews(q: &ReviewListQuery) -> Vec<ReviewRecord>;
    max_review_number(c: &str) -> u64;
    office_review_counter(c: &str) -> Option<OfficeReviewCounterRecord>;
    office_review_counters() -> Vec<OfficeReviewCounterRecord>;
    review_rounds(id: &Id) -> Vec<ReviewRoundRecord>;
    review_reviewers(id: &Id) -> Vec<ReviewReviewerRecord>;
    review_findings(id: &Id) -> Vec<ReviewFindingRecord>;
    review_finding_by_id(id: &Id) -> Option<ReviewFindingRecord>;
    review_finding_replies(id: &Id) -> Vec<ReviewFindingReplyRecord>;
    review_finding_reply_by_id(id: &Id) -> Option<ReviewFindingReplyRecord>;
    review_events(id: &Id) -> Vec<ReviewEventRecord>;
    review_child_parent_ids() -> Vec<Id>;
}

impl<S: TasksRead + ?Sized> ReviewContextRead for ReviewView<'_, S> {
    fn organization_id(&self) -> Result<Option<Id>, EngineError> {
        Ok(self.0.organization()?.map(|o| o.id))
    }
    fn active_office_code(&self, id: &Id) -> Result<Option<String>, EngineError> {
        Ok(self.0.office_code(id)?.map(|c| c.code))
    }
    fn employee_info(&self, id: &Id) -> Result<Option<ReviewActorInfo>, EngineError> {
        Ok(self.0.employee(id)?.map(|e| to_actor(e, self.1)))
    }
    fn all_employees(&self) -> Result<Vec<ReviewActorInfo>, EngineError> {
        Ok(self
            .0
            .employees()?
            .into_iter()
            .map(|e| to_actor(e, self.1))
            .collect())
    }
    fn team_exists_active(&self, id: &Id) -> Result<bool, EngineError> {
        Ok(self
            .0
            .team(id)?
            .is_some_and(|t| t.status == TeamStatus::Active))
    }
    fn leads_team(&self) -> Result<Option<(Id, Option<Id>)>, EngineError> {
        let mut leads = self
            .0
            .teams()?
            .into_iter()
            .filter(|t| t.is_active() && t.name.trim().eq_ignore_ascii_case("leads"));
        Ok(match (leads.next(), leads.next()) {
            (Some(t), None) => Some((t.id, t.lead_employee_id)),
            _ => None,
        })
    }
    fn team_lead(&self, id: &Id) -> Result<Option<Id>, EngineError> {
        Ok(self.0.team(id)?.and_then(|t| t.lead_employee_id))
    }
    fn team_chain(&self, id: &Id) -> Result<Option<Vec<Id>>, EngineError> {
        self.0.team_chain(id)
    }
    fn resolve_project_info(&self, r: &str) -> Result<Option<ReviewProjectInfo>, EngineError> {
        Ok(self.0.resolve_project(r)?.map(to_project))
    }
    fn project_info(&self, id: &Id) -> Result<Option<ReviewProjectInfo>, EngineError> {
        Ok(self.0.project(id)?.map(to_project))
    }
    fn resolve_task_info(&self, r: &str) -> Result<Option<ReviewTaskInfo>, EngineError> {
        Ok(self.0.resolve_task(r)?.map(|t| ReviewTaskInfo {
            id: t.id,
            project_id: t.project_id,
        }))
    }
    fn repository_exists(&self, id: &Id) -> Result<bool, EngineError> {
        Ok(self.0.repositories()?.iter().any(|r| r.id == *id))
    }
    fn repository_project_ids(&self, id: &Id) -> Result<Vec<Id>, EngineError> {
        let has = |p: &Project| p.repositories.iter().any(|r| r.repository_id == *id);
        Ok(self
            .0
            .projects()?
            .into_iter()
            .filter(has)
            .map(|p| p.id)
            .collect())
    }
    fn attachment_info(&self, id: &Id) -> Result<Option<ReviewAttachmentInfo>, EngineError> {
        let Some(a) = self.0.attachment(id)? else {
            return Ok(None);
        };
        let target_id = match (a.target_kind, a.target_id) {
            (AttachmentTargetKind::TaskComment, Some(c)) => {
                self.0.task_comment_by_id(&c)?.map(|x| x.task_id)
            }
            (_, tid) => tid,
        };
        Ok(Some(ReviewAttachmentInfo {
            target_kind: a.target_kind,
            target_id,
        }))
    }
}

fn run_write<E: OfficeEngine, T: DeserializeOwned>(
    store: &Store<E>,
    kind: &'static str,
    cmd: &str,
    caller: &str,
    fp: &[u8],
    decide: impl FnMut(&mut UnitOfWork<'_, E>) -> Result<Change, Refusal> + Send + 'static,
) -> Answer<T> {
    let Some(id) = org_proto::is_uuid_v7(cmd)
        .then(|| Id::parse(cmd).ok())
        .flatten()
    else {
        return Ok(Err(ApiError::new(
            ErrorCode::InvalidRequest,
            "command_id: a lowercase UUIDv7",
        )));
    };
    let op = Operation {
        id,
        kind,
        actor: Id::parse(caller).map_or(Actor::System, Actor::Employee),
        fingerprint: Sha256::of_parts(&[kind.as_bytes(), b"\0", fp]),
    };
    let reply = match store.submit(Some(op), false, decide) {
        Ok(r) => r,
        Err(StoreError::Conflict) => {
            return Ok(Err(ApiError::new(
                ErrorCode::OperationReused,
                "command_id reused with a different request",
            )));
        }
        Err(e) => return Err(e),
    };
    if reply.outcome == Outcome::Rejected {
        return Ok(Err(decode_refusal(&Refusal::Rejected(reply.bytes))));
    }
    serde_json::from_slice(&reply.bytes)
        .map(Ok)
        .map_err(|e| StoreError::Invalid(format!("corrupt review reply: {e}")))
}

macro_rules! review_ops {
    (
        reads { $($rname:ident($($rf:ident: $rty:ty),+) -> $rout:ty => |$snap:ident| $rbody:expr;)+ }
        writes { $($wname:ident($($wf:ident: $wty:ty),+) -> $wout:ty, $kind:literal, $cmd:expr, $actor:expr, $fp:expr => |$uow:ident| $wbody:expr;)+ }
    ) => {
        $(
            pub struct $rname($(pub $rty),+);
            impl ReadOp for $rname {
                type Out = Result<$rout, ApiError>;
                fn read<S: TasksRead + ReviewsRead>(self, $snap: &S) -> Answer<$rout> {
                    let Self($($rf),+) = self;
                    Ok($rbody.map_err(|r| decode_refusal(&r)))
                }
            }
        )+
        $(
            pub struct $wname($(pub $wty),+);
            impl StoreOp for $wname {
                type Out = Answer<$wout>;
                fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
                    let Self($($wf),+) = self;
                    let (cmd, actor, fp) = (($cmd).to_owned(), ($actor).to_owned(), serde_json::to_vec(&($fp)).expect("review params encode"));
                    run_write(store, $kind, &cmd, &actor, &fp, move |$uow| $wbody)
                }
            }
        )+
    };
}

review_ops! {
    reads {
        ReviewListRead(c: String, p: ReviewListParams) -> ReviewListResult => |s| list_reviews(&ReviewView::new(s), &c, &p);
        ReviewInspectRead(c: String, p: ReviewInspectParams, sec: ReviewInspectSections) -> ReviewInspectResult => |s| inspect_review(&ReviewView::new(s), &c, &p, sec);
        ReviewEventsRead(c: String, r: String) -> Vec<ReviewEventRecord> => |s| list_events(&ReviewView::new(s), &c, &r);
    }
    writes {
        ReviewRequestOp(oid: Id, c: String, p: ReviewRequestParams, pin: Option<ResolvedCodePin>) -> ReviewRoundResult, "review.request", p.command_id, &c, (&p, &pin) => |u| decide_request(&ReviewView::new(u.view()), &oid, u.now().0, &c, &p, pin.as_ref());
        ReviewRouteOp(c: String, p: ReviewRouteParams) -> ReviewRouteResult, "review.route", p.command_id, &c, &p => |u| decide_route(&ReviewView::new(u.view()), u.now().0, &c, &p);
        ReviewFindingOpCmd(c: String, p: ReviewFindingParams) -> ReviewFindingResult, "review.finding", p.command_id, &c, &p => |u| decide_finding(&ReviewView::new(u.view()), u.now().0, &c, &p);
        ReviewVerdictOp(c: String, p: ReviewVerdictParams, rev: Option<u64>, sid: Option<String>) -> ReviewVerdictResult, "review.verdict", p.command_id, &c, (&p, rev) => |u| decide_verdict_with_session(&ReviewView::new(u.view()), u.now().0, &c, &p, rev, sid.as_deref());
        ReviewResubmitOp(c: String, p: ReviewResubmitParams, pin: Option<ResolvedCodePin>) -> ReviewRoundResult, "review.resubmit", p.command_id, &c, (&p, &pin) => |u| decide_resubmit(&ReviewView::new(u.view()), u.now().0, &c, &p, pin.as_ref());
        ReviewCloseOp(c: String, p: ReviewCloseParams) -> ReviewMutationResult, "review.close", p.command_id, &c, &p => |u| decide_close(&ReviewView::new(u.view()), u.now().0, &c, &p);
    }
}

pub struct ReviewReviewerRecordsRead(pub Id);

impl ReadOp for ReviewReviewerRecordsRead {
    type Out = Result<Vec<ReviewReviewerRecord>, ApiError>;

    fn read<S: TasksRead + ReviewsRead>(self, snap: &S) -> Answer<Vec<ReviewReviewerRecord>> {
        Ok(Ok(snap.review_reviewers(&self.0)?))
    }
}

/// Checks whether `caller` is authorized to merge reviews (owner or single active `Leads` team).
pub struct ReviewMergeAuthorizeRead {
    pub caller: String,
    pub owner: Id,
}

impl ReadOp for ReviewMergeAuthorizeRead {
    type Out = Result<(), ApiError>;

    fn read<S: TasksRead + ReviewsRead>(self, snap: &S) -> Answer<()> {
        let view = ReviewView::with_owner(snap, &self.owner);
        Ok(check_merge_authorization(&view, &self.caller)
            .map(|_| ())
            .map_err(|r| decode_refusal(&r)))
    }
}

/// Canonical receipt fingerprint for `review.merge` (keyed on caller params only so an idempotent
/// replay matches even though `git commit-tree` produces a timestamp-dependent commit SHA).
pub(crate) fn review_merge_fingerprint(p: &ReviewMergeParams) -> Sha256 {
    let fp = serde_json::to_vec(p).expect("review params encode");
    Sha256::of_parts(&[b"review.merge", b"\0", &fp])
}

/// `review.merge` commit: closes the review as merged and, when it names one, marks its task
/// done in the same unit of work so the two never disagree.
pub struct ReviewMergeOp {
    pub caller: String,
    pub owner: Id,
    pub params: ReviewMergeParams,
    pub head_oid: String,
    pub merge_sha: String,
    pub integration_branch: String,
    pub authority: TaskWriteAuthority,
    /// Dry run: decide against the live view and commit nothing (pre-flight before any push).
    pub check_only: bool,
}

impl StoreOp for ReviewMergeOp {
    type Out = Answer<ReviewMergeResult>;
    fn run<E: OfficeEngine>(self, store: &Store<E>) -> Self::Out {
        let Self {
            caller,
            owner,
            params: p,
            head_oid,
            merge_sha,
            integration_branch,
            authority,
            check_only,
        } = self;
        let fp = serde_json::to_vec(&p).expect("review params encode");
        let (cmd, actor) = (p.command_id.clone(), caller.clone());
        let decide = move |u: &mut UnitOfWork<'_, E>| {
            let mut change = decide_merged(
                &ReviewView::with_owner(u.view(), &owner),
                u.now().0,
                &caller,
                &p,
                &head_oid,
                &merge_sha,
                &integration_branch,
            )?;
            let reply: ReviewMergeResult = serde_json::from_slice(&change.reply)
                .map_err(|e| Refusal::Invalid(StoreError::invalid(format!("merge reply: {e}"))))?;
            let task = match reply.review.task_id.as_deref() {
                Some(t) => u.view().resolve_task(t)?,
                None => None,
            };
            if let Some(task) = task.filter(|t| !t.status.is_closed()) {
                let transition = TransitionTask {
                    actor_member_id: caller.clone(),
                    params: TasksTransitionParams {
                        command_id: p.command_id.clone(),
                        task: task.id.to_string(),
                        expected_revision: task.meta.revision,
                        status: TaskStatus::Done,
                        reason: None,
                        blocked_reason: None,
                        waiting_on_owner: None,
                        resolution: None,
                        note: None,
                        done_anyway_reason: None,
                        final_summary: Some(format!(
                            "Merged review {} as {}",
                            reply.review.key, reply.merge_commit
                        )),
                    },
                    authority: authority.clone(),
                };
                change.files.extend(transition.decide(u)?.0.files);
            }
            Ok(change)
        };
        if !check_only {
            return run_write(store, "review.merge", &cmd, &actor, &fp, decide);
        }
        let reply = store.check(decide)?;
        if reply.outcome == Outcome::Rejected {
            return Ok(Err(decode_refusal(&Refusal::Rejected(reply.bytes))));
        }
        serde_json::from_slice(&reply.bytes)
            .map(Ok)
            .map_err(|e| StoreError::Invalid(format!("corrupt review reply: {e}")))
    }
}
