//! Browser HTTP routes for opening an existing organization from Git files (`TASK-39` / R1):
//! - `POST /api/v1/organizations/open/preview`
//! - `POST /api/v1/organizations/open`

use std::time::Duration;

use hyper::StatusCode;
use org_host_control::organization::{
    OpenExisting, OpenExistingParams, OpenPreview, OpenPreviewParams,
};
use org_proto::selected_bootstrap::CreatorV1;
use org_proto::web::{organizations, WebError, WebErrorCode};
use serde::Deserialize;

use super::account_routes::handle_denied_async;
use super::{bad_input, failure, invalid, result, Call, CallerAuth, SessionApi};
use crate::host::Failure;
use crate::service::{ApiReply, PreparedCall};

/// Host-side `supervisor::inspect_import` enforces a 60 s wall-clock bound around Git clone +
/// SQLite projection validation; give the control-plane RPC matching headroom (`TASK-345`).
const OPEN_PREVIEW_RPC_TIMEOUT: Duration = Duration::from_secs(75);
/// `organization.open` validates the repository (`INSPECT_TIMEOUT = 60 s`) and starts the new HQ
/// office synchronously; bound the control-plane RPC accordingly (`TASK-345`).
const OPEN_EXISTING_RPC_TIMEOUT: Duration = Duration::from_secs(120);
/// Outer HTTP handler margin covering `validate_async` + optional `handle_denied_async`.
const OPEN_HANDLER_SLACK: Duration = Duration::from_secs(10);

pub enum OpenRoute {
    Preview(CallerAuth),
    Open(CallerAuth),
}

pub enum OpenCall {
    Preview(CallerAuth, String, String),
    Open(CallerAuth, OpenRequestBody),
}

impl OpenCall {
    pub(super) fn timeout(&self) -> Duration {
        let rpc = match self {
            Self::Preview(_, _, _) => OPEN_PREVIEW_RPC_TIMEOUT,
            Self::Open(_, _) => OPEN_EXISTING_RPC_TIMEOUT,
        };
        rpc + OPEN_HANDLER_SLACK
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewRequestBody {
    repository_remote_url: String,
    state_branch: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenRequestBody {
    pub operation_id: String,
    pub repository_remote_url: String,
    pub state_branch: String,
    pub owner_member_id: String,
    #[serde(default)]
    pub new_owner_person: Option<CreatorV1>,
}

pub(super) fn prepare(route: OpenRoute, bytes: &[u8]) -> Result<PreparedCall<Call>, ApiReply> {
    match route {
        OpenRoute::Preview(caller) => {
            let body: PreviewRequestBody = serde_json::from_slice(bytes).map_err(|_| invalid())?;
            Ok(PreparedCall::read(
                Call::OpenOrg(OpenCall::Preview(
                    caller,
                    body.repository_remote_url,
                    body.state_branch,
                )),
                bytes.len(),
            ))
        }
        OpenRoute::Open(caller) => {
            let body: OpenRequestBody = serde_json::from_slice(bytes).map_err(|_| invalid())?;
            let id = organizations::host_operation_id(&body.operation_id).map_err(bad_input)?;
            Ok(PreparedCall::mutation(
                Call::OpenOrg(OpenCall::Open(caller, body)),
                id,
                bytes.len(),
            ))
        }
    }
}

pub(super) async fn execute(api: &SessionApi, call: OpenCall) -> ApiReply {
    match call {
        OpenCall::Preview(caller, repository_remote_url, state_branch) => {
            if let Err(error) = api.validate_async(caller).await {
                return failure(error);
            }
            match api
                .host
                .request_async_with_timeout::<OpenPreview>(
                    &OpenPreviewParams {
                        auth: api.auth(&caller),
                        repository_remote_url,
                        state_branch,
                    },
                    OPEN_PREVIEW_RPC_TIMEOUT,
                )
                .await
            {
                Ok(res) => result(res),
                Err(Failure::Denied) => map_denied(api, caller).await,
                Err(error) => map_open_failure(error),
            }
        }
        OpenCall::Open(caller, body) => {
            if let Err(error) = api.validate_async(caller).await {
                return failure(error);
            }
            match api
                .host
                .request_async_with_timeout::<OpenExisting>(
                    &OpenExistingParams {
                        auth: api.auth(&caller),
                        operation_id: body.operation_id,
                        repository_remote_url: body.repository_remote_url,
                        state_branch: body.state_branch,
                        owner_member_id: body.owner_member_id,
                        new_owner_person: body.new_owner_person,
                    },
                    OPEN_EXISTING_RPC_TIMEOUT,
                )
                .await
            {
                Ok(res) => result(res),
                Err(Failure::Denied) => map_denied(api, caller).await,
                Err(error) => map_open_failure(error),
            }
        }
    }
}

async fn map_denied(api: &SessionApi, caller: CallerAuth) -> ApiReply {
    handle_denied_async(
        api,
        caller,
        "Only an instance administrator can open an existing organization.",
    )
    .await
}

fn map_open_failure(error: Failure) -> ApiReply {
    match error {
        Failure::Refused(err) => {
            let web = WebError::from((*err).clone());
            let (status, message, field, rule) = match web.code {
                WebErrorCode::InvalidRequest => {
                    (StatusCode::BAD_REQUEST, err.message, err.field, err.rule)
                }
                WebErrorCode::AlreadyExists
                | WebErrorCode::Conflict
                | WebErrorCode::OperationReused => {
                    (StatusCode::CONFLICT, err.message, err.field, err.rule)
                }
                WebErrorCode::NotAuthorized => (
                    StatusCode::FORBIDDEN,
                    "Only an instance administrator can open an existing organization.".into(),
                    None,
                    None,
                ),
                WebErrorCode::NotFound => (StatusCode::NOT_FOUND, err.message, None, None),
                WebErrorCode::RateLimited => (
                    StatusCode::TOO_MANY_REQUESTS,
                    "Too many requests; try again later.".into(),
                    None,
                    None,
                ),
                WebErrorCode::Unavailable | WebErrorCode::StorageError | WebErrorCode::NotReady => {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        "The organization could not be opened right now. Try again.".into(),
                        None,
                        None,
                    )
                }
                _ => (
                    StatusCode::BAD_REQUEST,
                    "Invalid open-organization request.".into(),
                    None,
                    None,
                ),
            };
            let mut body = serde_json::Map::new();
            body.insert(
                "code".into(),
                serde_json::to_value(&web.code).expect("code serializes"),
            );
            body.insert("message".into(), serde_json::Value::String(message));
            if let (Some(field), Some(rule)) = (field, rule) {
                body.insert("field".into(), serde_json::Value::String(field));
                body.insert("rule".into(), serde_json::Value::String(rule));
            }
            ApiReply::json(status, serde_json::json!({ "error": body }))
        }
        other => failure(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_routes_deadlines_exceed_inspector_timeout_with_handler_slack() {
        assert!(OPEN_PREVIEW_RPC_TIMEOUT > Duration::from_secs(60));
        assert!(OPEN_EXISTING_RPC_TIMEOUT >= OPEN_PREVIEW_RPC_TIMEOUT);
        let preview = OpenCall::Preview(CallerAuth::LocalAuthless, "u".into(), "b".into());
        assert_eq!(
            preview.timeout(),
            OPEN_PREVIEW_RPC_TIMEOUT + OPEN_HANDLER_SLACK
        );
    }
}
