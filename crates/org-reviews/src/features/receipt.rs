//! Durable submission and fingerprinting for review commands.

use super::decode_refusal;
use org_proto::{reviews::ReviewMergeParams, ApiError, ErrorCode};
use org_store::{
    Actor, Change, Engine, Id, Operation, Outcome, Refusal, Sha256, Store, StoreError, UnitOfWork,
};
use serde::de::DeserializeOwned;

pub fn run_write<E: Engine, T: DeserializeOwned>(
    store: &Store<E>,
    kind: &'static str,
    cmd: &str,
    caller: &str,
    fp: &[u8],
    decide: impl FnMut(&mut UnitOfWork<'_, E>) -> Result<Change, Refusal> + Send + 'static,
) -> Result<Result<T, ApiError>, StoreError> {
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

/// Canonical receipt fingerprint for `review.merge` (keyed on caller params only so an idempotent
/// replay matches even though `git commit-tree` produces a timestamp-dependent commit SHA).
pub fn review_merge_fingerprint(p: &ReviewMergeParams) -> Sha256 {
    let fp = serde_json::to_vec(p).expect("review params encode");
    Sha256::of_parts(&[b"review.merge", b"\0", &fp])
}
