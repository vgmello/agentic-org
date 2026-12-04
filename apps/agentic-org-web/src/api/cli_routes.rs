//! Narrow authenticated transport for the human CLI; no host or internal methods are exposed.

use super::{failure, invalid, result, CallerAuth, SessionApi};
use crate::office::OfficeFailure;
use crate::ports::{OfficeCallOptions, OFFICE_DEADLINE};
use crate::service::ApiReply;
use hyper::StatusCode;
use org_proto::web::{ReadResponse, WebErrorCode};
use org_proto::Call;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CliCommand {
    org_id: String,
    office_id: String,
    method: String,
    params: Value,
}

/// Restrict every method to a compile-time protocol type, including validation of its parameters.
fn checked<C: Call>(params: Value, dry_run: bool) -> Result<(&'static str, Value), ApiReply> {
    if dry_run {
        let mut validation = params.clone();
        let object = validation.as_object_mut().ok_or_else(invalid)?;
        if object.remove("dry_run") != Some(Value::Bool(true)) || object.contains_key("command_id")
        {
            return Err(invalid());
        }
        object.insert(
            "command_id".into(),
            Value::String("00000000000000000000000000".into()),
        );
        serde_json::from_value::<C::Params>(validation).map_err(|_| invalid())?;
        return Ok((C::METHOD, params));
    }
    let typed: C::Params = serde_json::from_value(params).map_err(|_| invalid())?;
    Ok((
        C::METHOD,
        serde_json::to_value(typed).map_err(|_| invalid())?,
    ))
}

fn checked_command(command: CliCommand) -> Result<(&'static str, Value), ApiReply> {
    use org_proto::{
        chat::*,
        directory::Who,
        hiring::{
            TeamLimitRequestCreate, TeamLimitRequestDecide, TeamLimitRequestList, TeamSetMaxMembers,
        },
        msg::*,
        org::*,
        reviews::*,
        tasks::*,
    };
    let object = command.params.as_object().ok_or_else(invalid)?;
    if ["principal", "auth", "grant", "caller"]
        .iter()
        .any(|field| object.contains_key(*field))
    {
        return Err(invalid());
    }
    let dry_run = object.get("dry_run") == Some(&Value::Bool(true));
    macro_rules! methods {
        (ordinary: $($ordinary:ty),*; team: $($team:ty),*) => {
            match command.method.as_str() {
                $(<$ordinary>::METHOD => checked::<$ordinary>(command.params, false),)*
                $(<$team>::METHOD => checked::<$team>(command.params, dry_run),)*
                _ => Err(invalid()),
            }
        }
    }
    methods!(ordinary: ChatSend, ChatInbox, ChatMessages, MsgRead, MsgDone, MsgGet, MsgInbox, Who, OrgSnapshotCall,
        TasksCreate, TasksList, TasksInspect, TasksUpdate, TasksTransition, TasksAssign, TasksComment,
        TasksWatch, TasksUnwatch, TasksHistory, TasksDependencies, TasksAddDependency, TasksRemoveDependency, TasksLabels,
        ReviewRequest, ReviewList, ReviewInspect, ReviewDiff, ReviewRoute, ReviewFinding, ReviewVerdictCall, ReviewResubmit, ReviewClose,
        TeamSetMaxMembers, TeamLimitRequestCreate, TeamLimitRequestList, TeamLimitRequestDecide;
        team: TeamCreate, TeamRename, TeamMove, TeamSetLead, TeamDelete)
}

pub(super) async fn execute(api: &SessionApi, caller: CallerAuth, command: CliCommand) -> ApiReply {
    let session = match api.validate_async(caller).await {
        Ok(session) => session,
        Err(error) => return failure(error),
    };
    let Some(link) = session
        .orgs
        .iter()
        .find(|org| org.org_id == command.org_id && org.office_ids.contains(&command.office_id))
    else {
        return ApiReply::error(
            StatusCode::FORBIDDEN,
            WebErrorCode::NotAuthorized,
            "Office is not authorized for this session.",
        );
    };
    let office_id = command.office_id.clone();
    let (method, params) = match checked_command(command) {
        Ok(command) => command,
        Err(reply) => return reply,
    };
    match api
        .offices
        .call_raw(
            &api.auth(&caller),
            &office_id,
            method,
            params,
            OfficeCallOptions::multiplexed(false, OFFICE_DEADLINE),
        )
        .await
    {
        Ok(value) => {
            // msg.get can be used only for the authenticated recipient's own watch body.
            if method == org_proto::msg::MsgGet::METHOD {
                let Ok(message) = serde_json::from_value::<org_proto::msg::MsgGetResult>(value)
                else {
                    return super::unavailable();
                };
                if message.message.header.to_member_id != link.employee_id {
                    return ApiReply::error(
                        StatusCode::FORBIDDEN,
                        WebErrorCode::NotAuthorized,
                        "Message is not addressed to this session.",
                    );
                }
                return result(message);
            }
            result(value)
        }
        Err(OfficeFailure::BeforeDispatch(crate::ports::Failure::Denied)) => {
            match api.revalidate_session_async(caller).await {
                Ok(_) => ApiReply::error(
                    StatusCode::FORBIDDEN,
                    WebErrorCode::NotAuthorized,
                    "Office command is not authorized for this session.",
                ),
                Err(error) => failure(error),
            }
        }
        Err(OfficeFailure::BeforeDispatch(error)) => failure(error),
        Err(OfficeFailure::Transport) => super::unavailable(),
        Err(OfficeFailure::Refused(error)) => {
            // Preserve the native command refusal in the authenticated CLI response.
            let status = match error.code {
                org_proto::ErrorCode::NotAuthorized | org_proto::ErrorCode::OwnerProtected => {
                    StatusCode::FORBIDDEN
                }
                org_proto::ErrorCode::Conflict
                | org_proto::ErrorCode::AlreadyExists
                | org_proto::ErrorCode::OperationReused => StatusCode::CONFLICT,
                org_proto::ErrorCode::NotFound => StatusCode::NOT_FOUND,
                org_proto::ErrorCode::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
                org_proto::ErrorCode::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
                _ => StatusCode::BAD_REQUEST,
            };
            ApiReply::json(
                status,
                serde_json::to_value(ReadResponse::<Value>::Error(error.into()))
                    .expect("CLI refusal serializes"),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn command(method: &str, params: Value) -> CliCommand {
        CliCommand {
            org_id: "org".into(),
            office_id: "office".into(),
            method: method.into(),
            params,
        }
    }

    #[test]
    fn only_typed_user_commands_are_admitted() {
        assert_eq!(
            checked_command(command("who", json!({})))
                .unwrap_or_else(|_| panic!("directory should be admitted"))
                .0,
            "who"
        );
        for method in [
            "hello",
            "chat.events_poll",
            "member.external_token",
            "msg.bind",
            "session.local",
            "unknown.method",
        ] {
            assert!(
                checked_command(command(method, json!({}))).is_err(),
                "{method}"
            );
        }
        assert!(checked_command(command("who", json!({"principal": "owner"}))).is_err());
        assert!(checked_command(command("tasks.inspect", json!({}))).is_err());
        assert!(serde_json::from_value::<CliCommand>(json!({"org_id":"org", "office_id":"office", "method":"who", "params":{}, "grant":"fake"})).is_err());
    }
}
