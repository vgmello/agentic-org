//! Preparing and executing agent-session and provider-connection calls against the HQ office.

use super::super::hq_context::{resolve_hq_office, revalidate_and_resolve_hq};
use super::super::{failure, invalid, result, unavailable, Call, CallerAuth, SessionApi};
use super::{
    decode_mut, missing_command_id, prepare_mut, read_call, valid_org_id, ApprovalBody,
    CommandOnlyBody, EnrollStartBody, EnrollSubmitBody, ProviderCommandBody, SessionCall,
    SessionRoute, StartBody, SteerBody, StopBody,
};
use crate::host::Failure;
use crate::office::OfficeFailure;
use crate::service::{ApiReply, PreparedCall};
use org_proto::sessions::{
    MemberSessionApprovalDecide, MemberSessionApprovalDecideParams, MemberSessionClearStall,
    MemberSessionClearStallParams, MemberSessionGrants, MemberSessionGrantsParams,
    MemberSessionInspect, MemberSessionInspectParams, MemberSessionInterrupt,
    MemberSessionInterruptParams, MemberSessionList, MemberSessionStart, MemberSessionStartParams,
    MemberSessionSteer, MemberSessionSteerParams, MemberSessionStop, MemberSessionStopParams,
    MemberSessionTranscript, ProviderCredentialRevoke, ProviderCredentialRevokeParams,
    ProviderCredentialStatus, ProviderCredentialStatusParams, ProviderEnrollmentCancel,
    ProviderEnrollmentCancelParams, ProviderEnrollmentStart, ProviderEnrollmentStartParams,
    ProviderEnrollmentStatus, ProviderEnrollmentStatusParams, ProviderEnrollmentSubmit,
    ProviderEnrollmentSubmitParams, MAX_STEER_TEXT_BYTES,
};

pub(in crate::api) fn prepare(
    route: SessionRoute,
    bytes: &[u8],
) -> Result<PreparedCall<Call>, ApiReply> {
    match route {
        SessionRoute::Inspect(c, o, id) => read_call(SessionCall::Inspect(c, o, id), bytes),
        SessionRoute::ListSessions(c, o, p) => read_call(SessionCall::ListSessions(c, o, p), bytes),
        SessionRoute::Transcript(c, o, p) => read_call(SessionCall::Transcript(c, o, p), bytes),
        SessionRoute::Grants(c, o, id) => read_call(SessionCall::Grants(c, o, id), bytes),
        SessionRoute::EnrollStatus(c, o, connection_id, login_id, office_id) => read_call(
            SessionCall::EnrollStatus(
                c,
                o,
                ProviderEnrollmentStatusParams {
                    connection_id,
                    login_id,
                    office_id,
                },
            ),
            bytes,
        ),
        SessionRoute::CredentialStatus(c, o, connection_id, office_id) => read_call(
            SessionCall::CredentialStatus(
                c,
                o,
                ProviderCredentialStatusParams {
                    connection_id,
                    office_id,
                },
            ),
            bytes,
        ),
        SessionRoute::Start(..)
        | SessionRoute::Stop(..)
        | SessionRoute::Approval(..)
        | SessionRoute::ClearStall(..) => prepare_agent_mut(route, bytes),
        SessionRoute::Interrupt(..) | SessionRoute::Steer(..) => prepare_turn_control(route, bytes),
        _ => prepare_provider_mut(route, bytes),
    }
}

pub(super) fn prepare_agent_mut(
    route: SessionRoute,
    bytes: &[u8],
) -> Result<PreparedCall<Call>, ApiReply> {
    match route {
        SessionRoute::Start(c, o, id) => decode_mut(
            bytes,
            |b: &StartBody| &b.command_id,
            |b| {
                SessionCall::Start(
                    c,
                    o,
                    MemberSessionStartParams {
                        command_id: b.command_id,
                        employee_id: id,
                        instruction: b.instruction,
                        workspace: b.workspace,
                        resume_runtime_session_id: None,
                        fresh: false,
                        model: b.model,
                        effort: b.effort,
                    },
                )
            },
        ),
        SessionRoute::Stop(c, o, id) => decode_mut(
            bytes,
            |b: &StopBody| &b.command_id,
            |b| {
                SessionCall::Stop(
                    c,
                    o,
                    MemberSessionStopParams {
                        command_id: b.command_id,
                        employee_id: id,
                        reason: b.reason,
                    },
                )
            },
        ),
        SessionRoute::Approval(c, o, id) => decode_mut(
            bytes,
            |b: &ApprovalBody| &b.command_id,
            |b| {
                SessionCall::Approval(
                    c,
                    o,
                    MemberSessionApprovalDecideParams {
                        command_id: b.command_id,
                        employee_id: id,
                        approval_id: b.approval_id,
                        decision: b.decision,
                        reason: b.reason,
                    },
                )
            },
        ),
        SessionRoute::ClearStall(c, o, id) => decode_mut(
            bytes,
            |b: &CommandOnlyBody| &b.command_id,
            |b| {
                SessionCall::ClearStall(
                    c,
                    o,
                    MemberSessionClearStallParams {
                        command_id: b.command_id,
                        employee_id: id,
                    },
                )
            },
        ),
        _ => unreachable!(),
    }
}

/// A person's live turn controls (`TASK-103`): `interrupt` takes only a `command_id`; `steer`
/// takes one non-blank `text` of at most [`MAX_STEER_TEXT_BYTES`], refused here before the
/// office is asked (which checks it again).
pub(super) fn prepare_turn_control(
    route: SessionRoute,
    bytes: &[u8],
) -> Result<PreparedCall<Call>, ApiReply> {
    match route {
        SessionRoute::Interrupt(c, o, id) => decode_mut(
            bytes,
            |b: &CommandOnlyBody| &b.command_id,
            |b| {
                SessionCall::Interrupt(
                    c,
                    o,
                    MemberSessionInterruptParams {
                        command_id: b.command_id,
                        employee_id: id,
                    },
                )
            },
        ),
        SessionRoute::Steer(c, o, id) => {
            let body: SteerBody = serde_json::from_slice(bytes).map_err(|_| invalid())?;
            if body.text.trim().is_empty() || body.text.len() > MAX_STEER_TEXT_BYTES {
                return Err(invalid());
            }
            prepare_mut(
                body,
                bytes.len(),
                |b: &SteerBody| &b.command_id,
                |b| {
                    SessionCall::Steer(
                        c,
                        o,
                        MemberSessionSteerParams {
                            command_id: b.command_id,
                            employee_id: id,
                            text: b.text,
                        },
                    )
                },
            )
        }
        _ => unreachable!(),
    }
}

fn merge_office_id(
    query_office_id: Option<String>,
    body_office_id: Option<String>,
) -> Result<Option<String>, ApiReply> {
    if let Some(ref id) = body_office_id {
        valid_org_id(id)?;
    }
    match (query_office_id, body_office_id) {
        (Some(q), Some(b)) if q != b => Err(invalid()),
        (Some(q), _) => Ok(Some(q)),
        (None, b) => Ok(b),
    }
}

pub(super) fn prepare_provider_mut(
    route: SessionRoute,
    bytes: &[u8],
) -> Result<PreparedCall<Call>, ApiReply> {
    match route {
        SessionRoute::EnrollStart(c, o, id, query_office_id) => {
            let body: EnrollStartBody =
                serde_json::from_slice(bytes).map_err(|_| missing_command_id(bytes))?;
            let office_id = merge_office_id(query_office_id, body.office_id)?;
            prepare_mut(
                (body.command_id, body.provider, office_id),
                bytes.len(),
                |(cid, _, _)| cid.as_str(),
                |(command_id, provider, office_id)| {
                    SessionCall::EnrollStart(
                        c,
                        o,
                        ProviderEnrollmentStartParams {
                            command_id,
                            connection_id: id,
                            provider,
                            office_id,
                        },
                    )
                },
            )
        }
        SessionRoute::EnrollSubmit(c, o, id, login_id, query_office_id) => {
            let body: EnrollSubmitBody =
                serde_json::from_slice(bytes).map_err(|_| missing_command_id(bytes))?;
            let office_id = merge_office_id(query_office_id, body.office_id)?;
            prepare_mut(
                (body.command_id, body.code, office_id),
                bytes.len(),
                |(cid, _, _)| cid.as_str(),
                |(command_id, code, office_id)| {
                    SessionCall::EnrollSubmit(
                        c,
                        o,
                        ProviderEnrollmentSubmitParams {
                            command_id,
                            connection_id: id,
                            login_id,
                            code,
                            office_id,
                        },
                    )
                },
            )
        }
        SessionRoute::EnrollCancel(c, o, id, login_id, query_office_id) => {
            let body: ProviderCommandBody =
                serde_json::from_slice(bytes).map_err(|_| missing_command_id(bytes))?;
            let office_id = merge_office_id(query_office_id, body.office_id)?;
            prepare_mut(
                (body.command_id, office_id),
                bytes.len(),
                |(cid, _)| cid.as_str(),
                |(command_id, office_id)| {
                    SessionCall::EnrollCancel(
                        c,
                        o,
                        ProviderEnrollmentCancelParams {
                            command_id,
                            connection_id: id,
                            login_id,
                            office_id,
                        },
                    )
                },
            )
        }
        SessionRoute::CredentialRevoke(c, o, id, query_office_id) => {
            let body: ProviderCommandBody =
                serde_json::from_slice(bytes).map_err(|_| missing_command_id(bytes))?;
            let office_id = merge_office_id(query_office_id, body.office_id)?;
            prepare_mut(
                (body.command_id, office_id),
                bytes.len(),
                |(cid, _)| cid.as_str(),
                |(command_id, office_id)| {
                    SessionCall::CredentialRevoke(
                        c,
                        o,
                        ProviderCredentialRevokeParams {
                            command_id,
                            connection_id: id,
                            office_id,
                        },
                    )
                },
            )
        }
        _ => unreachable!(),
    }
}

pub(super) async fn run_office<C: org_proto::Call>(
    api: &SessionApi,
    pair: CallerAuth,
    org_id: &str,
    params: &C::Params,
    is_read: bool,
) -> ApiReply {
    let mut office_id = match resolve_hq_office(api, pair, org_id).await {
        Ok(id) => id,
        Err(err) => return map_host_failure(err),
    };
    let auth = api.auth(&pair);
    let mut reply = api
        .offices
        .call_typed::<C>(&auth, &office_id, params, is_read)
        .await;
    if is_not_authorized(&reply) {
        office_id = match revalidate_and_resolve_hq(api, pair, org_id).await {
            Ok(id) => id,
            Err(err) => return map_host_failure(err),
        };
        reply = api
            .offices
            .call_typed::<C>(&auth, &office_id, params, is_read)
            .await;
    }
    match reply {
        Ok(res) => result(res),
        Err(err) => map_office_failure(err),
    }
}

pub(super) fn map_host_failure(error: Failure) -> ApiReply {
    match error {
        Failure::Refused(_) => unavailable(),
        other => failure(other),
    }
}

pub(super) fn is_not_authorized<T>(reply: &Result<T, OfficeFailure>) -> bool {
    matches!(
        reply,
        Err(OfficeFailure::Refused(e)) if e.code == org_proto::ErrorCode::NotAuthorized
    )
}

pub(super) fn map_office_failure(error: OfficeFailure) -> ApiReply {
    super::super::office_error::map_office_failure(
        error,
        super::super::office_error::OfficeErrorOptions::sanitized_not_found(),
    )
}

pub(in crate::api) async fn execute(api: &SessionApi, call: SessionCall) -> ApiReply {
    match call {
        SessionCall::Start(..)
        | SessionCall::Stop(..)
        | SessionCall::Interrupt(..)
        | SessionCall::Steer(..)
        | SessionCall::Inspect(..)
        | SessionCall::ListSessions(..)
        | SessionCall::Transcript(..)
        | SessionCall::Grants(..)
        | SessionCall::Approval(..)
        | SessionCall::ClearStall(..) => execute_agent(api, call).await,
        _ => execute_provider(api, call).await,
    }
}

pub(super) async fn execute_agent(api: &SessionApi, call: SessionCall) -> ApiReply {
    match call {
        SessionCall::Start(c, o, p) => {
            run_office::<MemberSessionStart>(api, c, &o, &p, false).await
        }
        SessionCall::Stop(c, o, p) => run_office::<MemberSessionStop>(api, c, &o, &p, false).await,
        SessionCall::Interrupt(c, o, p) => {
            run_office::<MemberSessionInterrupt>(api, c, &o, &p, false).await
        }
        SessionCall::Steer(c, o, p) => {
            run_office::<MemberSessionSteer>(api, c, &o, &p, false).await
        }
        SessionCall::Inspect(c, o, employee_id) => {
            let params = MemberSessionInspectParams {
                employee_id: Some(employee_id),
            };
            run_office::<MemberSessionInspect>(api, c, &o, &params, true).await
        }
        SessionCall::ListSessions(c, o, p) => {
            run_office::<MemberSessionList>(api, c, &o, &p, true).await
        }
        SessionCall::Transcript(c, o, p) => {
            run_office::<MemberSessionTranscript>(api, c, &o, &p, true).await
        }
        SessionCall::Grants(c, o, employee_id) => {
            let params = MemberSessionGrantsParams {
                employee_id: Some(employee_id),
            };
            run_office::<MemberSessionGrants>(api, c, &o, &params, true).await
        }
        SessionCall::Approval(c, o, p) => {
            run_office::<MemberSessionApprovalDecide>(api, c, &o, &p, false).await
        }
        SessionCall::ClearStall(c, o, p) => {
            run_office::<MemberSessionClearStall>(api, c, &o, &p, false).await
        }
        _ => unreachable!(),
    }
}

pub(super) async fn execute_provider(api: &SessionApi, call: SessionCall) -> ApiReply {
    match call {
        SessionCall::EnrollStart(c, o, p) => {
            run_office::<ProviderEnrollmentStart>(api, c, &o, &p, false).await
        }
        SessionCall::EnrollStatus(c, o, p) => {
            run_office::<ProviderEnrollmentStatus>(api, c, &o, &p, true).await
        }
        SessionCall::EnrollSubmit(c, o, p) => {
            run_office::<ProviderEnrollmentSubmit>(api, c, &o, &p, false).await
        }
        SessionCall::EnrollCancel(c, o, p) => {
            run_office::<ProviderEnrollmentCancel>(api, c, &o, &p, false).await
        }
        SessionCall::CredentialStatus(c, o, p) => {
            run_office::<ProviderCredentialStatus>(api, c, &o, &p, true).await
        }
        SessionCall::CredentialRevoke(c, o, p) => {
            run_office::<ProviderCredentialRevoke>(api, c, &o, &p, false).await
        }
        _ => unreachable!(),
    }
}
