//! External (BYOA) agent sign-in on the office socket and its operator calls (`TASK-137`).
//!
//! - `auth.login_request|login_poll|challenge|exchange|logout`: answered only on the office
//!   socket and only before a connection binds. The socket's accept gate admits same-UID peers
//!   only (`peer_allowed`); each connection has a call budget, the office an office-wide budget
//!   per kind of call ([`super::auth_limits`]); the port's books are bounded.
//! - `auth.whoami`: a bound connection's member, mode (`managed`|`external`) and expiries.
//! - `member.external_approve|bind|sessions|pending|renew|revoke`: operator calls, only through a
//!   verified grant (a person or the owner, on a host channel). An agent on the office socket,
//!   managed or external, can never approve, bind, list, renew or revoke a lease.
//! - An externally bound connection may only make the organization's collaboration calls
//!   ([`external_may_call`]): never host administration, provider credentials or raw data.

use std::path::{Component, Path};
use std::time::Instant;

use org_proto::external_auth::{
    AuthChallenge, AuthChallengeResult, AuthExchange, AuthExchangeResult, AuthLoginPoll,
    AuthLoginPollResult, AuthLoginRequest, AuthLoginRequestParams, AuthLoginRequestResult,
    AuthLogout, AuthLogoutResult, AuthWhoami, AuthWhoamiResult, ChallengePurpose,
    ExternalSessionView, MemberExternalApprove, MemberExternalApproveParams, MemberExternalBind,
    MemberExternalBindParams, MemberExternalBindResult, MemberExternalPending,
    MemberExternalPendingResult, MemberExternalRenew, MemberExternalRenewParams,
    MemberExternalRevoke, MemberExternalRevokeResult, MemberExternalSessions,
    MemberExternalSessionsResult, SignedChallengeParams,
};
use org_proto::msg::{json_string_len, MAX_HANDLE_BYTES};
use org_proto::{ApiError, Call, ErrorCode, MemberKind, Request, Response};

use super::auth::Binding;
use super::binding::{lookup, Lookup};
use super::org::revoke_bound_where;
use super::shared::Shared;
use super::wire::internal;

/// What the office socket asks of external (BYOA) agent auth. Implemented by the office's
/// session manager; every check on the bound hot path ([`Self::verify`], [`Self::is_active`])
/// is RAM-only.
pub trait ExternalAuthPort: Send + Sync {
    fn login_request(
        &self,
        member_id: &str,
        params: &AuthLoginRequestParams,
    ) -> Result<AuthLoginRequestResult, ApiError>;
    fn login_poll(&self, request_id: &str) -> Result<AuthLoginPollResult, ApiError>;
    fn challenge(
        &self,
        member_id: &str,
        session_id: &str,
        purpose: ChallengePurpose,
    ) -> Result<AuthChallengeResult, ApiError>;
    fn exchange(
        &self,
        member_id: &str,
        params: &SignedChallengeParams,
    ) -> Result<AuthExchangeResult, ApiError>;
    fn logout(
        &self,
        member_id: &str,
        params: &SignedChallengeParams,
    ) -> Result<AuthLogoutResult, ApiError>;
    fn whoami(&self, member_id: &str, external_session: Option<&str>) -> AuthWhoamiResult;
    fn approve(
        &self,
        actor: &str,
        params: &MemberExternalApproveParams,
    ) -> Result<ExternalSessionView, ApiError>;
    fn bind(
        &self,
        actor: &str,
        employee_id: &str,
        params: &MemberExternalBindParams,
    ) -> Result<ExternalSessionView, ApiError>;
    fn sessions(
        &self,
        actor: &str,
        employee_id: &str,
        limit: Option<u32>,
    ) -> Result<MemberExternalSessionsResult, ApiError>;
    fn pending(
        &self,
        actor: &str,
        employee_id: Option<&str>,
    ) -> Result<MemberExternalPendingResult, ApiError>;
    fn renew(
        &self,
        actor: &str,
        employee_id: &str,
        params: &MemberExternalRenewParams,
    ) -> Result<ExternalSessionView, ApiError>;
    fn revoke(
        &self,
        actor: &str,
        employee_id: &str,
        session_id: Option<&str>,
    ) -> Result<MemberExternalRevokeResult, ApiError>;
    /// The lease session `token` is the live fast token of, for `member_id`.
    fn verify(&self, member_id: &str, token: Option<&str>) -> Option<String>;
    /// Whether an externally bound connection of lease `session_id` may keep acting.
    fn is_active(&self, member_id: &str, session_id: &str) -> bool;
}

/// Most `auth.*` calls one office-socket connection may make; the next one closes it.
pub(super) const MAX_AUTH_CALLS_PER_CONNECTION: u32 = 64;

/// Calls an externally bound connection may make by exact name.
const EXTERNAL_CALLS: &[&str] = &[
    "agent.resume",
    "who",
    "status.set",
    "org.snapshot",
    "project.list",
    "project.inspect",
    "search.query",
    "skill.list",
    "skill.read",
    "process.show",
    "process.effective",
    "budget.agent_own",
    "subscribe",
];

/// Call families an externally bound connection may make: messages, chat, tasks, reviews (each
/// call is still bounded by the reviewer authorization of its handler) and their
/// files (`attachment.*`, each file decided by the office's policy; never a private one).
/// External connections are never grant-backed (`via_grant == false`), so task routing label
/// mutations (`model:*` / `effort:*`) remain refused inside `task_calls` (`TASK-136`).
const EXTERNAL_FAMILIES: &[&str] = &["msg.", "chat.", "dm.", "tasks.", "attachment.", "review."];

/// Whether an externally bound connection may call `method`: the organization's collaboration
/// primitives only.
pub(super) fn external_may_call(method: &str) -> bool {
    EXTERNAL_CALLS.contains(&method)
        || EXTERNAL_FAMILIES
            .iter()
            .any(|family| method.starts_with(family))
}

/// The refusal an externally bound connection gets for anything else.
pub(super) fn external_refusal(id: u64) -> Response {
    Response::error(
        id,
        ApiError::new(
            ErrorCode::NotAuthorized,
            "an external agent session may only use collaboration commands (messages, chat, tasks, reviews, attachments, directory, status)",
        ),
    )
}

/// One `auth.*` answer, and whether the connection must close after it.
pub(super) struct AuthAnswer {
    pub(super) response: Response,
    pub(super) close: bool,
}

fn error(id: u64, code: ErrorCode, message: &str) -> Response {
    Response::error(id, ApiError::new(code, message))
}

fn reply<C: Call>(id: u64, outcome: Result<C::Result, ApiError>) -> Response {
    match outcome {
        Ok(result) => Response::ok::<C>(id, &result).unwrap_or_else(|_| internal(id)),
        Err(refusal) => Response::error(id, refusal),
    }
}

fn params<C: Call>(request: &Request) -> Result<C::Params, Response> {
    request.params::<C>().map_err(|_| {
        error(
            request.id,
            ErrorCode::InvalidRequest,
            &format!("invalid `{}` parameters", C::METHOD),
        )
    })
}

/// `@handle`, handle or id, without whitespace or the `@`.
fn member_reference(text: &str) -> &str {
    let trimmed = org_office::directory::trim_address(text);
    trimmed.strip_prefix('@').unwrap_or(trimmed)
}

/// The id of the active agent of this office `member` names. Anything else is the same opaque
/// refusal a bind gets.
fn signin_agent(shared: &Shared, member: &str) -> Result<String, ApiError> {
    let refused = || {
        ApiError::new(
            ErrorCode::NotAuthorized,
            "this office cannot sign in this member",
        )
    };
    if json_string_len(member) > MAX_HANDLE_BYTES {
        return Err(refused());
    }
    match lookup(shared, member_reference(member)) {
        Lookup::Bindable(found) if found.kind == MemberKind::Agent => Ok(found.id),
        Lookup::Failed => Err(ApiError::new(
            ErrorCode::Unavailable,
            "the directory could not answer",
        )),
        _ => Err(refused()),
    }
}

/// Answers an `auth.*` call on the office socket; `None` for any other method.
pub(super) fn answer_auth(
    request: &Request,
    shared: &Shared,
    binding: &Binding,
    calls: &mut u32,
) -> Option<AuthAnswer> {
    if !request.method.starts_with("auth.") {
        return None;
    }
    let id = request.id;
    let port = shared.ports.external_auth.as_deref();
    if let (Some(port), true) = (port, request.is::<AuthWhoami>()) {
        // A bound connection's question about itself: not a sign-in call, never budgeted.
        let response = match binding.member() {
            Some(member) => {
                reply::<AuthWhoami>(id, Ok(port.whoami(member, binding.external_session())))
            }
            None => error(id, ErrorCode::NotBound, "bind before asking who you are"),
        };
        return Some(AuthAnswer {
            response,
            close: false,
        });
    }
    *calls = calls.saturating_add(1);
    if *calls > MAX_AUTH_CALLS_PER_CONNECTION {
        return Some(AuthAnswer {
            response: error(
                id,
                ErrorCode::Unavailable,
                "too many sign-in calls on this connection; reconnect",
            ),
            close: true,
        });
    }
    let response = match port {
        None => error(
            id,
            ErrorCode::Unsupported,
            "this office does not serve external agents",
        ),
        Some(_) if binding.is_bound() => error(
            id,
            ErrorCode::InvalidRequest,
            "sign-in calls are made on a connection that is not bound",
        ),
        Some(port) => match shared.auth_limits.admit(&request.method, Instant::now()) {
            Ok(()) => answer_signin(request, shared, port),
            Err(refusal) => Response::error(id, refusal),
        },
    };
    Some(AuthAnswer {
        response,
        close: false,
    })
}

fn answer_signin(request: &Request, shared: &Shared, port: &dyn ExternalAuthPort) -> Response {
    let id = request.id;
    if request.is::<AuthLoginRequest>() {
        let p = match params::<AuthLoginRequest>(request) {
            Ok(p) => p,
            Err(refusal) => return refusal,
        };
        let outcome = signin_agent(shared, &p.member).and_then(|m| port.login_request(&m, &p));
        reply::<AuthLoginRequest>(id, outcome)
    } else if request.is::<AuthLoginPoll>() {
        match params::<AuthLoginPoll>(request) {
            Ok(p) => reply::<AuthLoginPoll>(id, port.login_poll(&p.request_id)),
            Err(refusal) => refusal,
        }
    } else if request.is::<AuthChallenge>() {
        let p = match params::<AuthChallenge>(request) {
            Ok(p) => p,
            Err(refusal) => return refusal,
        };
        let outcome = signin_agent(shared, &p.member)
            .and_then(|m| port.challenge(&m, &p.session_id, p.purpose));
        reply::<AuthChallenge>(id, outcome)
    } else if request.is::<AuthExchange>() {
        let p = match params::<AuthExchange>(request) {
            Ok(p) => p,
            Err(refusal) => return refusal,
        };
        let outcome = signin_agent(shared, &p.member).and_then(|m| port.exchange(&m, &p));
        reply::<AuthExchange>(id, outcome)
    } else if request.is::<AuthLogout>() {
        let p = match params::<AuthLogout>(request) {
            Ok(p) => p,
            Err(refusal) => return refusal,
        };
        let outcome = signin_agent(shared, &p.member).and_then(|m| port.logout(&m, &p));
        if let Ok(done) = &outcome {
            // Every connection still bound with the ended lease closes now; a managed run the
            // logout's released wakes started already is left alone.
            close_external_session(shared, &done.member_id, &done.session_id);
        }
        reply::<AuthLogout>(id, outcome)
    } else {
        error(
            id,
            ErrorCode::UnknownMethod,
            &format!("this office does not know `{}`", request.method),
        )
    }
}

/// The id an operator call names: `@handle`, handle or id of any member the directory knows (a
/// paused or offboarded agent included, so its lease can still be listed or revoked).
fn operator_target(shared: &Shared, reference: &str) -> Result<String, ApiError> {
    let reference = member_reference(reference);
    match shared.ports.directory.resolve_member(reference) {
        Ok(Some((member, _))) => Ok(member.id),
        Ok(None) if org_proto::is_uuid_v7(reference) => Ok(reference.to_owned()),
        Ok(None) => Err(ApiError::new(ErrorCode::NotFound, "no such agent")),
        Err(_) => Err(ApiError::new(
            ErrorCode::StorageError,
            "the directory could not answer",
        )),
    }
}

/// Answers `member.external_approve|bind|sessions|pending|renew|revoke`; `None` for any other
/// method.
pub(super) fn answer_operator(
    request: &Request,
    shared: &Shared,
    binding: &Binding,
) -> Option<Response> {
    let op = OperatorOp::from_request(request)?;
    let id = request.id;
    let (actor, port) = match authorize_operator_call(id, shared, binding) {
        Ok(ok) => ok,
        Err(refusal) => return Some(refusal),
    };
    Some(match op {
        OperatorOp::Approve => operator_approve(request, shared, actor, port),
        OperatorOp::Bind => operator_bind(request, shared, actor, port),
        OperatorOp::Sessions => operator_sessions(request, shared, actor, port),
        OperatorOp::Pending => operator_pending(request, shared, actor, port),
        OperatorOp::Renew => operator_renew(request, shared, actor, port),
        OperatorOp::Revoke => operator_revoke(request, shared, actor, port),
    })
}

enum OperatorOp {
    Approve,
    Bind,
    Sessions,
    Pending,
    Renew,
    Revoke,
}

impl OperatorOp {
    fn from_request(request: &Request) -> Option<Self> {
        if request.is::<MemberExternalApprove>() {
            Some(Self::Approve)
        } else if request.is::<MemberExternalBind>() {
            Some(Self::Bind)
        } else if request.is::<MemberExternalSessions>() {
            Some(Self::Sessions)
        } else if request.is::<MemberExternalPending>() {
            Some(Self::Pending)
        } else if request.is::<MemberExternalRenew>() {
            Some(Self::Renew)
        } else if request.is::<MemberExternalRevoke>() {
            Some(Self::Revoke)
        } else {
            None
        }
    }
}

fn authorize_operator_call<'a>(
    id: u64,
    shared: &'a Shared,
    binding: &'a Binding,
) -> Result<(&'a str, &'a dyn ExternalAuthPort), Response> {
    if !binding.via_grant() {
        return Err(error(
            id,
            ErrorCode::NotAuthorized,
            "only a signed-in person may approve, bind, list, renew or revoke external agent sessions",
        ));
    }
    let actor = binding.member().ok_or_else(|| internal(id))?;
    let port = shared.ports.external_auth.as_deref().ok_or_else(|| {
        error(
            id,
            ErrorCode::Unsupported,
            "this office does not serve external agents",
        )
    })?;
    Ok((actor, port))
}

fn operator_approve(
    request: &Request,
    shared: &Shared,
    actor: &str,
    port: &dyn ExternalAuthPort,
) -> Response {
    match params::<MemberExternalApprove>(request) {
        Ok(p) => {
            let outcome = port.approve(actor, &p);
            if let Ok(view) = &outcome {
                close_after_approval(shared, view);
            }
            reply::<MemberExternalApprove>(request.id, outcome)
        }
        Err(refusal) => refusal,
    }
}

fn office_socket_for_bind(shared: &Shared) -> Option<String> {
    let endpoint = shared
        .hello
        .office
        .as_ref()
        .and_then(|o| o.office.endpoint.as_deref())?;
    if endpoint.is_empty() || endpoint.contains('\0') {
        return None;
    }
    let path = Path::new(endpoint);
    let plain = path.is_absolute()
        && path
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
    plain.then(|| endpoint.to_owned())
}

fn operator_bind(
    request: &Request,
    shared: &Shared,
    actor: &str,
    port: &dyn ExternalAuthPort,
) -> Response {
    match params::<MemberExternalBind>(request) {
        Ok(p) => {
            let outcome = operator_target(shared, &p.employee_id)
                .and_then(|target| port.bind(actor, &target, &p))
                .map(|view| {
                    close_after_approval(shared, &view);
                    MemberExternalBindResult {
                        office_id: shared.office_id.clone(),
                        office_socket: office_socket_for_bind(shared),
                        session: view,
                    }
                });
            reply::<MemberExternalBind>(request.id, outcome)
        }
        Err(refusal) => refusal,
    }
}

fn operator_sessions(
    request: &Request,
    shared: &Shared,
    actor: &str,
    port: &dyn ExternalAuthPort,
) -> Response {
    match params::<MemberExternalSessions>(request) {
        Ok(p) => {
            let outcome = operator_target(shared, &p.employee_id)
                .and_then(|target| port.sessions(actor, &target, p.limit));
            reply::<MemberExternalSessions>(request.id, outcome)
        }
        Err(refusal) => refusal,
    }
}

fn operator_pending(
    request: &Request,
    shared: &Shared,
    actor: &str,
    port: &dyn ExternalAuthPort,
) -> Response {
    match params::<MemberExternalPending>(request) {
        Ok(p) => {
            let target = match p.employee_id.as_deref() {
                Some(reference) => match operator_target(shared, reference) {
                    Ok(id) => Some(id),
                    Err(err) => return Response::error(request.id, err),
                },
                None => None,
            };
            reply::<MemberExternalPending>(request.id, port.pending(actor, target.as_deref()))
        }
        Err(refusal) => refusal,
    }
}

fn operator_renew(
    request: &Request,
    shared: &Shared,
    actor: &str,
    port: &dyn ExternalAuthPort,
) -> Response {
    match params::<MemberExternalRenew>(request) {
        Ok(p) => {
            let outcome = operator_target(shared, &p.employee_id)
                .and_then(|target| port.renew(actor, &target, &p));
            reply::<MemberExternalRenew>(request.id, outcome)
        }
        Err(refusal) => refusal,
    }
}

fn operator_revoke(
    request: &Request,
    shared: &Shared,
    actor: &str,
    port: &dyn ExternalAuthPort,
) -> Response {
    match params::<MemberExternalRevoke>(request) {
        Ok(p) => {
            let outcome = operator_target(shared, &p.employee_id)
                .and_then(|target| port.revoke(actor, &target, p.session_id.as_deref()));
            if let Ok(done) = &outcome {
                if let Some(session) = done.session_id.as_deref().filter(|_| done.revoked) {
                    close_external_session(shared, &done.employee_id, session);
                }
            }
            reply::<MemberExternalRevoke>(request.id, outcome)
        }
        Err(refusal) => refusal,
    }
}

/// After an approval: the connections of the lease it superseded and of the managed run it
/// parked close now. A connection already bound with the new lease (a fast-polling
/// `agent-os login` that exchanged and bound before this runs) keeps going.
pub(crate) fn close_after_approval(shared: &Shared, view: &ExternalSessionView) {
    revoke_bound_where(shared, &view.employee_id, |session| {
        session != Some(view.session_id.as_str())
    });
}

/// Closes the connections bound with external lease `session_id` of `member_id`, only those.
fn close_external_session(shared: &Shared, member_id: &str, session_id: &str) {
    revoke_bound_where(shared, member_id, |session| session == Some(session_id));
}

#[cfg(test)]
mod review_family_tests {
    use super::external_may_call;

    #[test]
    fn external_sessions_may_use_review_calls() {
        for method in [
            "review.list",
            "review.inspect",
            "review.verdict",
            "review.finding",
        ] {
            assert!(external_may_call(method), "{method}");
        }
        assert!(!external_may_call("reviews"));
    }
}
