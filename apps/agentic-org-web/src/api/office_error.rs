//! Single shared HTTP classification for office RPC failures across `/api/v1` route families
//! (`TASK-343`, `doc-71` §5).
//!
//! Every permanent `org_proto::ErrorCode` maps to a non-retryable HTTP status (never `503`).
//! Only transient transport/availability failures (`Unavailable`, `NotReady`, `StorageError`,
//! `Timeout`, `CopilotUnavailable`, `CopilotFailed`, or an unrecognized future code) map to `503`.

use hyper::header::{HeaderValue, RETRY_AFTER};
use hyper::StatusCode;
use org_proto::web::{Milliseconds, ReadResponse, WebError, WebErrorCode};
use org_proto::ErrorCode;
use serde_json::Value;

use super::{failure, not_found, unavailable};
use crate::office::OfficeFailure;
use crate::service::ApiReply;

/// Route-specific adjustments that do not change the permanent vs. retryable HTTP class.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct OfficeErrorOptions {
    /// Hide whether a resource is missing or forbidden by returning a generic 404 body.
    pub(super) sanitize_not_found: bool,
    /// Preserve `ApiError.field` on 400/409 JSON bodies when not already populated (`TASK-421`).
    pub(super) preserve_field: bool,
    /// Map `ErrorCode::Unsupported` to `415 Unsupported Media Type` (attachment uploads/mimes)
    /// instead of `501 Not Implemented`.
    pub(super) unsupported_as_media_type: bool,
    /// Preserve structured copilot/unavailable error codes and messages on `503` responses.
    pub(super) preserve_copilot_503: bool,
    /// Override the `403` message for `ErrorCode::NotAuthorized` when a route uses static copy.
    pub(super) forbidden_message: Option<&'static str>,
    /// Override the `410` message for `ErrorCode::Expired` when a route uses static copy.
    pub(super) expired_message: Option<&'static str>,
}

impl OfficeErrorOptions {
    pub(super) const fn sanitized_not_found() -> Self {
        Self {
            sanitize_not_found: true,
            preserve_field: false,
            unsupported_as_media_type: false,
            preserve_copilot_503: false,
            forbidden_message: None,
            expired_message: None,
        }
    }
}

/// Maps one [`OfficeFailure`] to its HTTP reply using the single shared classification table.
pub(super) fn map_office_failure(error: OfficeFailure, opts: OfficeErrorOptions) -> ApiReply {
    map_office_failure_with_redaction(error, opts, |_| {})
}

/// Maps one [`OfficeFailure`] and lets the caller redact sensitive tokens from the outgoing
/// [`WebError`] before JSON serialization.
pub(super) fn map_office_failure_with_redaction(
    error: OfficeFailure,
    opts: OfficeErrorOptions,
    mut redact: impl FnMut(&mut WebError),
) -> ApiReply {
    let err = match error {
        OfficeFailure::BeforeDispatch(e) => return failure(e),
        OfficeFailure::Transport => return unavailable(),
        OfficeFailure::Refused(err) => err,
    };

    let code = err.code;
    let retry_after = err.retry_after_ms;
    let field = opts
        .preserve_field
        .then(|| err.field.clone())
        .flatten()
        .filter(|f| !f.is_empty());

    // `NotBound` is an internal office-connection refusal: browser callers never bind and never
    // see `not_bound`, yet it must still be a non-retryable 403 rather than a retryable 503.
    if code == ErrorCode::NotBound {
        let mut web = WebError::new(
            WebErrorCode::NotAuthorized,
            "The office connection is not bound.",
        );
        redact(&mut web);
        return json_error_reply(StatusCode::FORBIDDEN, web, None, None);
    }

    let status = match code {
        ErrorCode::InvalidRequest
        | ErrorCode::UnknownMethod
        | ErrorCode::InvalidName
        | ErrorCode::Cycle
        | ErrorCode::NotAMember
        | ErrorCode::ClockSkew
        | ErrorCode::UnknownRecipient => StatusCode::BAD_REQUEST,

        ErrorCode::NotAuthorized | ErrorCode::OwnerProtected | ErrorCode::PolicyViolation => {
            StatusCode::FORBIDDEN
        }

        ErrorCode::NotFound => {
            if opts.sanitize_not_found {
                return not_found();
            }
            StatusCode::NOT_FOUND
        }

        ErrorCode::Conflict
        | ErrorCode::AlreadyExists
        | ErrorCode::NotEmpty
        | ErrorCode::SnapshotRequired
        | ErrorCode::ChecklistIncomplete
        | ErrorCode::OperationReused
        | ErrorCode::Cancelled => StatusCode::CONFLICT,

        ErrorCode::Expired => StatusCode::GONE,
        ErrorCode::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
        ErrorCode::Unsupported => {
            if opts.unsupported_as_media_type {
                StatusCode::UNSUPPORTED_MEDIA_TYPE
            } else {
                StatusCode::NOT_IMPLEMENTED
            }
        }
        ErrorCode::UnsupportedVersion => StatusCode::UPGRADE_REQUIRED,
        ErrorCode::RateLimited | ErrorCode::CopilotBusy => StatusCode::TOO_MANY_REQUESTS,

        ErrorCode::Unavailable | ErrorCode::NotReady if retry_after.is_some() => {
            StatusCode::SERVICE_UNAVAILABLE
        }
        ErrorCode::CopilotUnavailable
        | ErrorCode::CopilotFailed
        | ErrorCode::Timeout
        | ErrorCode::Unavailable
            if opts.preserve_copilot_503 =>
        {
            StatusCode::SERVICE_UNAVAILABLE
        }

        ErrorCode::StorageError
        | ErrorCode::Unavailable
        | ErrorCode::NotReady
        | ErrorCode::Timeout
        | ErrorCode::CopilotUnavailable
        | ErrorCode::CopilotFailed
        | ErrorCode::Unknown => return unavailable(),

        _ => return unavailable(),
    };

    let mut web = WebError::from(err);
    if code == ErrorCode::NotAuthorized {
        if let Some(message) = opts.forbidden_message {
            web.message = message.to_owned();
        }
    }
    if code == ErrorCode::Expired {
        if let Some(message) = opts.expired_message {
            web.message = message.to_owned();
        }
    }
    if status == StatusCode::SERVICE_UNAVAILABLE && retry_after.is_some() {
        web.code = WebErrorCode::Unavailable;
        web.retry_after_ms = retry_after.and_then(|ms| Milliseconds::new(ms).ok());
    }
    redact(&mut web);

    let field_to_emit = matches!(status, StatusCode::BAD_REQUEST | StatusCode::CONFLICT)
        .then_some(field)
        .flatten();
    json_error_reply(status, web, field_to_emit, retry_after)
}

fn json_error_reply(
    status: StatusCode,
    web: WebError,
    field: Option<String>,
    retry_after: Option<u64>,
) -> ApiReply {
    let mut payload =
        serde_json::to_value(ReadResponse::<Value>::Error(web)).unwrap_or(Value::Null);
    if let (Some(field), Some(err_obj)) = (
        field,
        payload.get_mut("error").and_then(Value::as_object_mut),
    ) {
        if !err_obj.contains_key("field") {
            err_obj.insert("field".into(), Value::String(field));
        }
    }
    let reply = ApiReply::json(status, payload);
    match retry_after {
        Some(ms) if matches!(status.as_u16(), 429 | 503) => {
            // Whole seconds, rounded up, at least one.
            let seconds = ms.div_ceil(1000).max(1);
            reply.with_header(RETRY_AFTER, HeaderValue::from(seconds))
        }
        _ => reply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use org_proto::ApiError;

    #[test]
    fn every_permanent_office_error_code_maps_to_non_retryable_status() {
        let permanent_cases = [
            (ErrorCode::InvalidRequest, StatusCode::BAD_REQUEST),
            (ErrorCode::UnknownMethod, StatusCode::BAD_REQUEST),
            (ErrorCode::InvalidName, StatusCode::BAD_REQUEST),
            (ErrorCode::Cycle, StatusCode::BAD_REQUEST),
            (ErrorCode::NotAMember, StatusCode::BAD_REQUEST),
            (ErrorCode::ClockSkew, StatusCode::BAD_REQUEST),
            (ErrorCode::UnknownRecipient, StatusCode::BAD_REQUEST),
            (ErrorCode::NotAuthorized, StatusCode::FORBIDDEN),
            (ErrorCode::OwnerProtected, StatusCode::FORBIDDEN),
            (ErrorCode::PolicyViolation, StatusCode::FORBIDDEN),
            (ErrorCode::NotBound, StatusCode::FORBIDDEN),
            (ErrorCode::NotFound, StatusCode::NOT_FOUND),
            (ErrorCode::Conflict, StatusCode::CONFLICT),
            (ErrorCode::AlreadyExists, StatusCode::CONFLICT),
            (ErrorCode::NotEmpty, StatusCode::CONFLICT),
            (ErrorCode::SnapshotRequired, StatusCode::CONFLICT),
            (ErrorCode::ChecklistIncomplete, StatusCode::CONFLICT),
            (ErrorCode::OperationReused, StatusCode::CONFLICT),
            (ErrorCode::Cancelled, StatusCode::CONFLICT),
            (ErrorCode::Expired, StatusCode::GONE),
            (ErrorCode::TooLarge, StatusCode::PAYLOAD_TOO_LARGE),
            (ErrorCode::Unsupported, StatusCode::NOT_IMPLEMENTED),
            (ErrorCode::UnsupportedVersion, StatusCode::UPGRADE_REQUIRED),
            (ErrorCode::RateLimited, StatusCode::TOO_MANY_REQUESTS),
            (ErrorCode::CopilotBusy, StatusCode::TOO_MANY_REQUESTS),
        ];

        for (code, expected) in permanent_cases {
            for opts in [
                OfficeErrorOptions::default(),
                OfficeErrorOptions::sanitized_not_found(),
                OfficeErrorOptions {
                    preserve_field: true,
                    ..OfficeErrorOptions::sanitized_not_found()
                },
                OfficeErrorOptions {
                    unsupported_as_media_type: true,
                    ..OfficeErrorOptions::default()
                },
            ] {
                let expected_for_opts =
                    if code == ErrorCode::Unsupported && opts.unsupported_as_media_type {
                        StatusCode::UNSUPPORTED_MEDIA_TYPE
                    } else {
                        expected
                    };
                let reply = map_office_failure(
                    OfficeFailure::Refused(ApiError::new(code, "permanent refusal")),
                    opts,
                );
                assert_ne!(
                    reply.status(),
                    StatusCode::SERVICE_UNAVAILABLE,
                    "{code:?} must never map to retryable 503 (opts={opts:?})"
                );
                assert_eq!(reply.status(), expected_for_opts, "{code:?} opts={opts:?}");
            }
        }

        // Only transient/unknown failures remain 503.
        for transient in [
            ErrorCode::StorageError,
            ErrorCode::Unavailable,
            ErrorCode::NotReady,
            ErrorCode::Timeout,
            ErrorCode::CopilotUnavailable,
            ErrorCode::CopilotFailed,
            ErrorCode::Unknown,
        ] {
            let reply = map_office_failure(
                OfficeFailure::Refused(ApiError::new(transient, "transient")),
                OfficeErrorOptions::default(),
            );
            assert_eq!(
                reply.status(),
                StatusCode::SERVICE_UNAVAILABLE,
                "{transient:?}"
            );
        }

        // Satellite private-files refusal reaches the browser as 403 policy_violation with reason.
        let satellite_reason =
            "private files are kept only at HQ and are unavailable on a satellite office";
        let sat_reply = map_office_failure(
            OfficeFailure::Refused(ApiError::new(ErrorCode::PolicyViolation, satellite_reason)),
            OfficeErrorOptions {
                unsupported_as_media_type: true,
                ..OfficeErrorOptions::default()
            },
        );
        assert_eq!(sat_reply.status(), StatusCode::FORBIDDEN);
        let body: Value = serde_json::from_slice(sat_reply.body_bytes()).expect("valid json");
        assert_eq!(body["error"]["code"], "policy_violation");
        assert_eq!(body["error"]["message"], satellite_reason);

        // `NotBound` never leaks raw `not_bound` to browsers and is non-retryable 403.
        let not_bound = map_office_failure(
            OfficeFailure::Refused(ApiError::new(ErrorCode::NotBound, "internal bind error")),
            OfficeErrorOptions::default(),
        );
        assert_eq!(not_bound.status(), StatusCode::FORBIDDEN);
        let nb_body: Value = serde_json::from_slice(not_bound.body_bytes()).expect("valid json");
        assert_eq!(nb_body["error"]["code"], "not_authorized");
        assert_eq!(
            nb_body["error"]["message"],
            "The office connection is not bound."
        );
    }
}
