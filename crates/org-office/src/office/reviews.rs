//! High-level universal reviews facade on [`Office`] (`TASK-92.1`, `ADR-0026`, `ADR-0028`).

use org_proto::reviews::{
    ReviewCloseParams, ReviewFindingParams, ReviewFindingResult, ReviewInspectParams,
    ReviewInspectResult, ReviewListParams, ReviewListResult, ReviewMergeParams, ReviewMergeResult,
    ReviewMutationResult, ReviewRequestParams, ReviewResubmitParams, ReviewRoundResult,
    ReviewRouteParams, ReviewRouteResult, ReviewVerdictParams, ReviewVerdictResult,
};
use org_proto::{ApiError, ErrorCode};
use org_reviews::features::receipt::review_merge_fingerprint;
use org_store::{Actor, Id, Outcome, Refusal};

use crate::error::OfficeError;
use crate::reviews::features::{decode_refusal, ReviewInspectSections};
use crate::reviews::records::{ResolvedCodePin, ReviewEventRecord, ReviewReviewerRecord};
use crate::store::open::review_ops::{
    ReviewCloseOp, ReviewEventsRead, ReviewFindingOpCmd, ReviewInspectRead, ReviewListRead,
    ReviewMergeAuthorizeRead, ReviewMergeOp, ReviewRequestOp, ReviewResubmitOp,
    ReviewReviewerRecordsRead, ReviewRouteOp, ReviewVerdictOp,
};
use crate::store::open::{ReadOp, ReceiptById, StoreOp};

use super::{storage, Office};

type Answer<T> = Result<Result<T, ApiError>, OfficeError>;

impl Office {
    fn r_read<R: ReadOp<Out = Result<T, ApiError>>, T>(&self, op: R) -> Answer<T> {
        Ok(self.store.read(op).map_err(storage)?.0)
    }
    fn r_run<O: StoreOp<Out = Result<Result<T, ApiError>, org_store::StoreError>>, T>(
        &self,
        op: O,
    ) -> Answer<T> {
        self.store.run(op).map_err(storage)
    }

    pub fn review_request(&self, c: &str, p: ReviewRequestParams) -> Answer<ReviewRoundResult> {
        self.review_request_with_pin(c, p, None)
    }
    pub fn review_request_with_pin(
        &self,
        c: &str,
        p: ReviewRequestParams,
        pin: Option<ResolvedCodePin>,
    ) -> Answer<ReviewRoundResult> {
        self.r_run(ReviewRequestOp(
            self.identity.office_id.clone(),
            self.effective_owner_for_ops(),
            c.into(),
            p,
            pin,
        ))
    }
    pub fn review_list(&self, c: &str, p: ReviewListParams) -> Answer<ReviewListResult> {
        self.r_read(ReviewListRead(c.into(), p))
    }
    pub fn review_inspect(&self, c: &str, p: ReviewInspectParams) -> Answer<ReviewInspectResult> {
        self.review_inspect_sections(c, p, ReviewInspectSections::ALL)
    }
    pub fn review_inspect_sections(
        &self,
        c: &str,
        p: ReviewInspectParams,
        s: ReviewInspectSections,
    ) -> Answer<ReviewInspectResult> {
        self.r_read(ReviewInspectRead(c.into(), p, s))
    }
    pub fn review_events(&self, c: &str, review: &str) -> Answer<Vec<ReviewEventRecord>> {
        self.r_read(ReviewEventsRead(c.into(), review.into()))
    }
    pub fn review_reviewer_records(&self, review_id: &str) -> Answer<Vec<ReviewReviewerRecord>> {
        let Ok(id) = org_store::Id::parse(review_id) else {
            return Ok(Err(ApiError::new(
                org_proto::ErrorCode::InvalidRequest,
                "invalid review_id",
            )));
        };
        self.r_read(ReviewReviewerRecordsRead(id))
    }
    pub fn review_route(&self, c: &str, p: ReviewRouteParams) -> Answer<ReviewRouteResult> {
        self.r_run(ReviewRouteOp(self.effective_owner_for_ops(), c.into(), p))
    }
    pub fn review_finding(&self, c: &str, p: ReviewFindingParams) -> Answer<ReviewFindingResult> {
        self.r_run(ReviewFindingOpCmd(c.into(), p))
    }
    pub fn review_verdict(&self, c: &str, p: ReviewVerdictParams) -> Answer<ReviewVerdictResult> {
        self.review_verdict_with_session(c, p, None, None)
    }
    pub fn review_verdict_checked(
        &self,
        c: &str,
        p: ReviewVerdictParams,
        rev: Option<u64>,
    ) -> Answer<ReviewVerdictResult> {
        self.review_verdict_with_session(c, p, rev, None)
    }
    pub fn review_verdict_with_session(
        &self,
        c: &str,
        p: ReviewVerdictParams,
        rev: Option<u64>,
        runtime_session_id: Option<String>,
    ) -> Answer<ReviewVerdictResult> {
        self.r_run(ReviewVerdictOp(c.into(), p, rev, runtime_session_id))
    }
    pub fn review_resubmit(&self, c: &str, p: ReviewResubmitParams) -> Answer<ReviewRoundResult> {
        self.review_resubmit_with_pin(c, p, None)
    }
    pub fn review_resubmit_with_pin(
        &self,
        c: &str,
        p: ReviewResubmitParams,
        pin: Option<ResolvedCodePin>,
    ) -> Answer<ReviewRoundResult> {
        self.r_run(ReviewResubmitOp(c.into(), p, pin))
    }
    pub fn review_close(&self, c: &str, p: ReviewCloseParams) -> Answer<ReviewMutationResult> {
        self.r_run(ReviewCloseOp(c.into(), p))
    }
    /// Checks whether `c` is authorized to merge reviews (owner or single active `Leads` team).
    pub fn review_merge_authorize(&self, c: &str) -> Answer<()> {
        self.r_read(ReviewMergeAuthorizeRead {
            caller: c.into(),
            owner: self.effective_owner_for_ops(),
        })
    }
    /// Pre-checks the durable operation receipt for an idempotent `review.merge` replay before
    /// running any Git work. Returns `Ok(Ok(Some(res)))` on a matching accepted receipt,
    /// `Ok(Err(OperationReused))` on a mismatched receipt, and `Ok(Ok(None))` when unseen.
    pub fn review_merge_replay(
        &self,
        c: &str,
        p: &ReviewMergeParams,
    ) -> Answer<Option<ReviewMergeResult>> {
        let Some(id) = org_proto::is_uuid_v7(&p.command_id)
            .then(|| Id::parse(&p.command_id).ok())
            .flatten()
        else {
            return Ok(Err(ApiError::new(
                ErrorCode::InvalidRequest,
                "command_id: a lowercase UUIDv7",
            )));
        };
        let Some(receipt) = self.store.read(ReceiptById(id)).map_err(storage)?.0 else {
            return Ok(Ok(None));
        };
        let actor = Id::parse(c).map_or(Actor::System, Actor::Employee);
        if receipt.kind != "review.merge"
            || receipt.actor != actor
            || receipt.fingerprint != review_merge_fingerprint(p)
        {
            return Ok(Err(ApiError::new(
                ErrorCode::OperationReused,
                "command_id reused with a different request",
            )));
        }
        if receipt.outcome == Outcome::Rejected {
            return Ok(Err(decode_refusal(&Refusal::Rejected(receipt.reply))));
        }
        serde_json::from_slice(&receipt.reply)
            .map(|res| Ok(Some(res)))
            .map_err(|_| OfficeError::Invalid("corrupt review.merge receipt"))
    }
    /// Closes the approved review as merged at `merge_sha` and marks its task done atomically.
    /// With `check_only`, decides against the live view and commits nothing.
    pub fn review_merge(
        &self,
        c: &str,
        p: ReviewMergeParams,
        head_oid: &str,
        merge_sha: &str,
        integration_branch: &str,
        check_only: bool,
    ) -> Answer<ReviewMergeResult> {
        self.r_run(ReviewMergeOp {
            caller: c.into(),
            owner: self.effective_owner_for_ops(),
            params: p,
            head_oid: head_oid.into(),
            merge_sha: merge_sha.into(),
            integration_branch: integration_branch.into(),
            authority: self.task_write_authority()?,
            check_only,
        })
    }
}
