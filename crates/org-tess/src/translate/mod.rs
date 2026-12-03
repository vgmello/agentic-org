//! Pure translation of an applied suggestion's input into one typed office RPC, and of the
//! office reply into the canonical receipt shape. Shared by `apply` and `preflight`.

mod checklist;
mod docs;
mod msg;
mod org;
mod work;

use org_proto::{ApiError, ErrorCode};
use serde_json::{Map, Value};

/// Prepared wire RPC call and response normalizer for one applied suggestion.
pub(crate) struct PreparedRpc {
    pub method: &'static str,
    pub params: Value,
    pub shape: OutputShape,
}

/// Normalizes a raw office RPC result into the canonical receipt shape expected by callers.
pub(crate) enum OutputShape {
    Passthrough,
    OrgAccepted {
        target_id: Option<String>,
    },
    TaskRow,
    TaskComment,
    Checklist {
        fallback_ids: Vec<String>,
        removed: bool,
    },
    MsgSend,
    MsgAsk,
    MsgWithdraw,
    MsgDone,
    MsgDefer,
    MsgUnsnooze,
    ChannelCreate,
    ChannelMembership,
    ChannelMarkRead,
}

pub(crate) fn prepare_apply_rpc(
    next_id: &mut impl FnMut() -> String,
    resource: &str,
    verb: &str,
    input: &Map<String, Value>,
    expected_revision: Option<u64>,
) -> Option<Result<PreparedRpc, ApiError>> {
    org::try_prepare(next_id, resource, verb, input, expected_revision)
        .or_else(|| work::try_prepare(next_id, resource, verb, input, expected_revision))
        .or_else(|| checklist::try_prepare(next_id, resource, verb, input, expected_revision))
        .or_else(|| docs::try_prepare(next_id, resource, verb, input, expected_revision))
        .or_else(|| msg::try_prepare(next_id, resource, verb, input))
}

pub(crate) fn shape_output(
    method: &str,
    shape: OutputShape,
    raw: Value,
) -> Result<Value, ApiError> {
    match shape {
        OutputShape::Passthrough => Ok(raw),
        OutputShape::OrgAccepted { target_id } => {
            org::shape_org_accepted(method, target_id.as_deref(), raw)
        }
        OutputShape::TaskRow => work::shape_task_row(method, raw),
        OutputShape::TaskComment => work::shape_task_comment(method, raw),
        OutputShape::Checklist {
            fallback_ids,
            removed,
        } => checklist::shape_receipt(method, raw, &fallback_ids, removed),
        OutputShape::MsgSend => msg::shape_msg_send(raw),
        OutputShape::MsgAsk => msg::shape_msg_ask(raw),
        OutputShape::MsgWithdraw => msg::shape_msg_withdraw(raw),
        OutputShape::MsgDone => msg::shape_msg_done(raw),
        OutputShape::MsgDefer => msg::shape_msg_defer(raw),
        OutputShape::MsgUnsnooze => msg::shape_msg_unsnooze(raw),
        OutputShape::ChannelCreate => msg::shape_channel_create(raw),
        OutputShape::ChannelMembership => msg::shape_channel_membership(method, raw),
        OutputShape::ChannelMarkRead => msg::shape_channel_mark_read(raw),
    }
}

// --- Shared pure input helpers for apply translators ---

pub(super) fn invalid(msg: impl Into<String>) -> ApiError {
    ApiError::new(ErrorCode::InvalidRequest, msg)
}

pub(super) fn unreadable(method: &str) -> ApiError {
    ApiError::new(
        ErrorCode::Unavailable,
        format!("office returned an unreadable `{method}` reply"),
    )
}

pub(super) fn opt_str<'a>(input: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    input.get(key).and_then(Value::as_str)
}

pub(super) fn opt_string(input: &Map<String, Value>, key: &str) -> Option<String> {
    opt_str(input, key).map(str::to_owned)
}

pub(super) fn require_str<'a>(
    input: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str, ApiError> {
    opt_str(input, key).ok_or_else(|| invalid(format!("missing required `{key}`")))
}

pub(super) fn opt_bool(input: &Map<String, Value>, key: &str) -> Option<bool> {
    input.get(key).and_then(Value::as_bool)
}

pub(super) fn is_set(input: &Map<String, Value>, key: &str) -> bool {
    opt_bool(input, key).unwrap_or(false)
}

pub(super) fn opt_u64(input: &Map<String, Value>, key: &str) -> Result<Option<u64>, ApiError> {
    match input.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .map(Some)
            .ok_or_else(|| invalid(format!("`{key}` must be a non-negative integer"))),
    }
}

pub(super) fn opt_str_list(input: &Map<String, Value>, key: &str) -> Option<Vec<String>> {
    input.get(key).and_then(Value::as_array).map(|items| {
        items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    })
}

pub(super) fn require_rev(expected_revision: Option<u64>) -> Result<u64, ApiError> {
    expected_revision.ok_or_else(|| invalid("this update requires `expected_revision`"))
}

pub(super) fn insert_opt(map: &mut Map<String, Value>, key: &str, val: Option<&str>) {
    if let Some(val) = val {
        map.insert(key.into(), Value::String(val.to_owned()));
    }
}
